//! One project per `lsdocs.toml`: its session runs on a task of its own,
//! which starts it and runs its builds; the server keeps the rest.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use lsdocs_config::{Config, Overrides};
use lsdocs_host::{BuildOptions, BuildReport, Builtins, DocumentParser, Overlays, Session};
use lsdocs_protocol::doctree::Document;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::diagnostics::Stored;
use crate::uri::normalize;

/// What the server asks of a project's task.
pub(crate) enum Command {
    /// Start a session (replacing the running one once it started).
    Start(Box<Config>),
    /// Build the project.
    Build,
}

/// What a project's task reports back.
pub(crate) enum Report {
    /// A session started.
    Started(Live),
    /// A session failed to start; the last one keeps running.
    Failed(String),
    /// A build finished.
    Built(Result<Box<BuildReport>, String>),
}

/// A running session's handles the server uses directly.
pub(crate) struct Live {
    pub parser: DocumentParser,
    /// The declared syntax, as the session started.
    pub syntax: std::sync::Arc<lsdocs_protocol::Syntax>,
    pub overlays: Overlays,
    /// The source directory (absolute, normalized).
    pub source_dir: PathBuf,
    /// The files and directories a change to which restarts the session.
    pub config_files: BTreeSet<PathBuf>,
}

/// A project the server found.
pub(crate) struct Project {
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub live: Option<Live>,
    pub task: Option<UnboundedSender<Command>>,
    /// The task itself, to wait for at exit.
    pub handle: Option<tokio::task::JoinHandle<()>>,
    /// Diagnostics by file (normalized path).
    pub stored: HashMap<PathBuf, Stored>,
    /// Why the config failed to load or its plugins to start, since the
    /// last session started: reported on `lsdocs.toml`.
    pub config_error: Option<String>,
    /// The documents after the last build's hooks.
    pub trees: Vec<Document>,
    pub building: bool,
    /// The last build failed (its error was shown; the next ones are
    /// only logged until one succeeds).
    pub build_failed: bool,
    /// A build was asked for during one.
    pub queued: bool,
    /// Debounce generation of builds.
    pub build_gen: u64,
    /// The files the client watches for us, as last registered.
    pub registered: Option<BTreeSet<PathBuf>>,
    /// The watched files' state, when the server polls them.
    pub watched: BTreeMap<PathBuf, Option<(SystemTime, u64)>>,
}

impl Project {
    pub fn new(config_path: PathBuf) -> Self {
        let root = config_path
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        Self {
            root,
            config_path,
            live: None,
            task: None,
            handle: None,
            stored: HashMap::new(),
            config_error: None,
            trees: Vec::new(),
            building: false,
            build_failed: false,
            queued: false,
            build_gen: 0,
            watched: BTreeMap::new(),
            registered: None,
        }
    }

    /// Reads the project's config, as `lsdocs build` does.
    pub fn load_config(&self) -> Result<Config, String> {
        let text = std::fs::read_to_string(&self.config_path).map_err(|e| e.to_string())?;
        let mut config = Config::from_toml(&text).map_err(|e| e.to_string())?;
        config.apply(Overrides::from_env(std::env::vars()));
        Ok(config)
    }

    /// The files to watch: the config file and the session's config files.
    pub fn watch_list(&self) -> BTreeSet<PathBuf> {
        let mut files = self
            .live
            .as_ref()
            .map(|l| l.config_files.clone())
            .unwrap_or_default();
        files.insert(self.config_path.clone());
        files
    }

    /// The source path (relative to the source directory, `/` separated)
    /// of `path`, if it is under it.
    pub fn source_of(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.live.as_ref()?.source_dir).ok()?;
        let parts: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    /// The file a host diagnostic's `source` names: under the source
    /// directory, absolute, or (none) the config file.
    pub fn file_of(&self, source: Option<&str>) -> PathBuf {
        match (source, &self.live) {
            (Some(s), _) if Path::new(s).is_absolute() => normalize(Path::new(s)),
            (Some(s), Some(live)) => normalize(&live.source_dir.join(s)),
            _ => self.config_path.clone(),
        }
    }
}

/// The state of each of `files` (a directory: of every file under it).
pub(crate) fn snapshot(files: &BTreeSet<PathBuf>) -> BTreeMap<PathBuf, Option<(SystemTime, u64)>> {
    let mut out = BTreeMap::new();
    let mut stack: Vec<PathBuf> = files.iter().cloned().collect();
    while let Some(path) = stack.pop() {
        match std::fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => {
                if let Ok(entries) = std::fs::read_dir(&path) {
                    stack.extend(entries.flatten().map(|e| e.path()));
                }
            }
            Ok(meta) => {
                let stamp = meta.modified().ok().map(|m| (m, meta.len()));
                out.insert(path, stamp);
            }
            Err(_) => {
                out.insert(path, None);
            }
        }
    }
    out
}

const OPTIONS: BuildOptions = BuildOptions {
    cache: true,
    output: false,
    formats: Vec::new(),
};

/// Starts project `id`'s task: it reports to `report` and runs commands in
/// order until its sender is dropped, then stops its session.
pub(crate) fn spawn(
    id: usize,
    root: PathBuf,
    builtins: Builtins,
    report: UnboundedSender<(usize, Report)>,
) -> (UnboundedSender<Command>, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = unbounded_channel();
    let handle = tokio::spawn(async move {
        let mut session: Option<Session> = None;
        while let Some(command) = rx.recv().await {
            let answer = match command {
                Command::Start(config) => {
                    let source_dir = normalize(&root.join(&config.source_dir));
                    match Session::start(*config, &root, &builtins, &OPTIONS).await {
                        Ok(started) => {
                            let live = Live {
                                parser: started.parser(),
                                syntax: started.syntax(),
                                overlays: started.overlays(),
                                source_dir,
                                config_files: started
                                    .config_files()
                                    .iter()
                                    .map(|p| normalize(p))
                                    .collect(),
                            };
                            if let Some(old) = session.replace(started) {
                                old.stop().await;
                            }
                            Report::Started(live)
                        }
                        Err(e) => Report::Failed(e.to_string()),
                    }
                }
                Command::Build => match session.as_mut() {
                    Some(s) => {
                        Report::Built(s.build().await.map(Box::new).map_err(|e| e.to_string()))
                    }
                    None => Report::Built(Err("no session".into())),
                },
            };
            if report.send((id, answer)).is_err() {
                break;
            }
        }
        if let Some(s) = session {
            s.stop().await;
        }
    });
    (tx, handle)
}
