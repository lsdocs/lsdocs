//! Plugin registry, supervision and the build pipeline.
//!
//! [`build`] runs one site build:
//!
//! 1. **Discover** files under the source directory.
//! 2. **Start** every configured plugin: builtins in-process, others as child
//!    processes over stdio or a pipe. Each one is initialized, with the list
//!    of discovered files in [`ProjectInfo::files`], and its capabilities
//!    recorded.
//! 3. **Parse** each file with the first parser (in config order) that
//!    handles its extension and whose `files` globs match. Files no parser
//!    takes are copied to the output as static assets.
//! 4. **Normalize** the parsed documents (see the `normalize` module):
//!    generated ids for sections and headings, and link targets.
//! 5. **Transform**, one transformer at a time in config order: the collect
//!    pass over every document (if the transformer collects), then the apply
//!    pass. A transformer only sees documents containing a node kind it
//!    selects.
//! 6. **Render** each document with the first renderer, in its first format.
//! 7. **Write** rendered files and assets to the output directory, and
//!    delete what the last build wrote and this one did not (see the
//!    `manifest` module).
//! 8. **Stop** every plugin.
//!
//! Problems with the site's content are returned as diagnostics in the
//! [`BuildReport`]; problems that stop the build are a [`HostError`].
//!
//! Within each phase, documents are processed in parallel on the runtime's
//! worker threads, each plugin handling at most its `max_concurrency`
//! requests at once (by default, one per CPU). Results are gathered in
//! source order, so the output and the order of diagnostics do not depend
//! on timing.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsdocs_config::Config;
use lsdocs_protocol::doctree::{Document, Value};
use lsdocs_protocol::{
    ConfigInfo, Diagnostic, InitializeParams, PROTOCOL_VERSION, ParseParams, ParseResult,
    ParseTransformEachParams, ProgramInfo, ProjectInfo, RenderParams, RenderTransformAllParams,
    RenderedPage, Severity, SiteInfo, Syntax,
};

mod cache;
mod manifest;
mod normalize;
mod plugin;

pub use cache::DIR as CACHE_DIR;
pub use normalize::slug;

pub use plugin::Builtins;
use plugin::{Events, PluginClient};

/// A failure that stops the build.
#[derive(Debug)]
pub enum HostError {
    /// The configuration cannot be used as written.
    Config(String),
    /// Reading or writing a file failed.
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// What went wrong.
        error: std::io::Error,
    },
    /// A plugin names a builtin that does not exist.
    UnknownBuiltin {
        /// Plugin name from the config.
        plugin: String,
        /// The builtin it asked for.
        builtin: String,
        /// Builtins that do exist.
        known: String,
    },
    /// A plugin process could not be started or waited on.
    Launch {
        /// Plugin name from the config.
        plugin: String,
        /// What went wrong.
        error: std::io::Error,
    },
    /// A plugin started but did not complete the handshake.
    Handshake {
        /// Plugin name from the config.
        plugin: String,
        /// What went wrong.
        message: String,
    },
    /// A plugin speaks a different protocol version.
    ProtocolMismatch {
        /// Plugin name from the config.
        plugin: String,
        /// The plugin's version.
        theirs: String,
        /// The host's version.
        ours: String,
    },
    /// A plugin request failed.
    Plugin {
        /// Plugin name from the config.
        plugin: String,
        /// The phase, e.g. `"parse"`.
        phase: String,
        /// The source file being processed.
        source_file: String,
        /// What went wrong.
        message: String,
    },
    /// There are documents to render but no plugin can render.
    NoRenderer,
}

impl HostError {
    fn io(path: impl Into<PathBuf>, error: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            error,
        }
    }

    pub(crate) fn launch(plugin: &str, error: std::io::Error) -> Self {
        Self::Launch {
            plugin: plugin.into(),
            error,
        }
    }

    pub(crate) fn handshake(plugin: &str, message: impl Into<String>) -> Self {
        Self::Handshake {
            plugin: plugin.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Config(msg) => write!(f, "config: {msg}"),
            HostError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            HostError::UnknownBuiltin {
                plugin,
                builtin,
                known,
            } => write!(
                f,
                "plugin `{plugin}`: no builtin named `{builtin}` (available: {known})"
            ),
            HostError::Launch { plugin, error } => {
                write!(f, "plugin `{plugin}`: failed to launch: {error}")
            }
            HostError::Handshake { plugin, message } => write!(f, "plugin `{plugin}`: {message}"),
            HostError::ProtocolMismatch {
                plugin,
                theirs,
                ours,
            } => write!(
                f,
                "plugin `{plugin}` speaks protocol version {theirs}, but this lsdocs speaks {ours}"
            ),
            HostError::Plugin {
                plugin,
                phase,
                source_file,
                message,
            } => write!(
                f,
                "plugin `{plugin}` failed to {phase} {source_file}: {message}"
            ),
            HostError::NoRenderer => f.write_str("no configured plugin can render documents"),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HostError::Io { error, .. } | HostError::Launch { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// How to build.
#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// Reuse parse and render results from earlier builds, kept in
    /// [`CACHE_DIR`] at the site root. On by default.
    pub cache: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self { cache: true }
    }
}

/// What a build did.
#[derive(Debug, Default)]
pub struct BuildReport {
    /// Documents parsed and rendered.
    pub documents: usize,
    /// Parse and render results reused from the cache.
    pub cached: usize,
    /// Files copied unchanged.
    pub assets: usize,
    /// Files in the output directory after the build, relative to it with
    /// `/` separators.
    pub written: Vec<String>,
    /// Of those, files whose content changed (and so were written), plus
    /// files deleted because the build no longer produces them.
    pub changed: Vec<String>,
    /// Problems reported by plugins, in the order they arrived.
    pub diagnostics: Vec<Diagnostic>,
    /// Files results depend on besides the sources (included files, the
    /// code of generated API pages), for `lsdocs serve` to watch.
    pub dependencies: std::collections::BTreeSet<PathBuf>,
    /// Source text of each parsed document, for locating diagnostics.
    sources: HashMap<String, String>,
}

impl BuildReport {
    /// Whether any diagnostic is an error.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// Formats a diagnostic as `severity[code]: file:line:col: message`.
    pub fn format_diagnostic(&self, d: &Diagnostic) -> String {
        let severity = match d.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        };
        let code = d
            .code
            .as_deref()
            .map(|c| format!("[{c}]"))
            .unwrap_or_default();
        let location = match (&d.source, d.span) {
            (Some(source), Some(span)) => match self.sources.get(source) {
                Some(text) => {
                    let (line, col) = line_col(text, span.start as usize);
                    format!("{source}:{line}:{col}: ")
                }
                None => format!("{source}: "),
            },
            (Some(source), None) => format!("{source}: "),
            _ => String::new(),
        };
        format!("{severity}{code}: {location}{}", d.message)
    }
}

/// Times a phase of the pipeline: logs its start at info level, for
/// progress at the default verbosity, and its duration at debug level when
/// dropped.
struct Phase {
    name: &'static str,
    started: std::time::Instant,
}

impl Phase {
    fn start(name: &'static str, what: fmt::Arguments<'_>) -> Self {
        tracing::info!("{name}: {what}");
        Self {
            name,
            started: std::time::Instant::now(),
        }
    }
}

impl Drop for Phase {
    fn drop(&mut self) {
        tracing::debug!(
            "{}: done in {} ms",
            self.name,
            self.started.elapsed().as_millis()
        );
    }
}

/// What parsing one file produced.
enum Parsed {
    /// The file is not UTF-8 text.
    NotUtf8(String),
    /// Source path, source text and the parser's result.
    Document(String, String, lsdocs_protocol::ParseResult),
}

/// Runs `f` on every item, several at once on the runtime's worker threads,
/// and returns the results in the order of `items`. Each plugin limits its
/// own concurrency; this only bounds how many tasks are queued at a time.
async fn in_parallel<T, R, F, Fut>(items: Vec<T>, f: F) -> Vec<R>
where
    T: Send + 'static,
    R: Send + 'static,
    F: Fn(T) -> Fut,
    Fut: Future<Output = R> + Send + 'static,
{
    use futures_util::stream::{self, StreamExt};
    let width = plugin::default_concurrency() * 2;
    stream::iter(items)
        .map(|item| {
            let task = tokio::spawn(f(item));
            async move {
                match task.await {
                    Ok(result) => result,
                    Err(e) => std::panic::resume_unwind(e.into_panic()),
                }
            }
        })
        .buffered(width)
        .collect()
        .await
}

/// One-based line and column (in characters) of a byte offset.
fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, col)
}

/// Builds the site configured by `config`, whose paths are relative to
/// `root` (the directory holding `lsdocs.toml`), once: starts the plugins,
/// builds, and stops them.
pub async fn build(
    config: &Config,
    root: &Path,
    builtins: &Builtins,
    options: &BuildOptions,
) -> Result<BuildReport, HostError> {
    let mut session = Session::start(config.clone(), root, builtins, options).await?;
    let report = session.build().await;
    session.stop().await;
    report
}

/// A site's plugins kept running between builds, as `lsdocs serve` does.
///
/// Each [`Session::build`] rediscovers the source files. Plugins are told
/// the file list when they start, so when files are added or removed they
/// are restarted first. The build cache is kept in memory too, and output
/// files are only written when their content changed; files an earlier
/// build of the session wrote but this one did not are deleted.
pub struct Session {
    config: Config,
    root: PathBuf,
    builtins: Builtins,
    events: Events,
    init: InitializeParams,
    plugins: Vec<Arc<PluginClient>>,
    cache: Option<Arc<cache::Cache>>,
    /// Digests of the files the last build left in the output directory.
    outputs: HashMap<String, blake3::Hash>,
    /// The files an earlier session's last build wrote (from the output
    /// manifest), until a build of this session has pruned against them.
    earlier: Vec<String>,
    /// The files the last build's results depended on.
    dependencies: std::collections::BTreeSet<PathBuf>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("root", &self.root)
            .field("plugins", &self.plugins.len())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Discovers the source files and starts every configured plugin.
    pub async fn start(
        config: Config,
        root: &Path,
        builtins: &Builtins,
        options: &BuildOptions,
    ) -> Result<Self, HostError> {
        let files = discover(&root.join(&config.source_dir))?;
        let init = initialize_params(&config, root, files);
        let events = Events::default();
        let plugins = start_plugins(&config, &init, root, builtins, &events).await?;
        let cache = options
            .cache
            .then(|| Arc::new(cache::Cache::new(cache::dir(root), &init)));
        Ok(Self {
            root: root.to_path_buf(),
            builtins: builtins.clone(),
            events,
            init,
            plugins,
            cache,
            earlier: manifest::read(root, &root.join(&config.output_dir)),
            outputs: HashMap::new(),
            dependencies: std::collections::BTreeSet::new(),
            config,
        })
    }

    /// Builds the site, restarting the plugins first if the set of source
    /// files changed since they started.
    pub async fn build(&mut self) -> Result<BuildReport, HostError> {
        let files = discover(&self.root.join(&self.config.source_dir))?;
        if files != self.init.project.files {
            tracing::info!("source files added or removed; restarting plugins");
            stop_plugins(std::mem::take(&mut self.plugins)).await;
            self.init = initialize_params(&self.config, &self.root, files);
            self.plugins = start_plugins(
                &self.config,
                &self.init,
                &self.root,
                &self.builtins,
                &self.events,
            )
            .await?;
        }
        if let Some(cache) = &self.cache {
            cache.begin_build();
        }
        let mut report = run_pipeline(
            &self.config,
            &self.root,
            &self.init.project.files,
            &self.plugins,
            self.cache.clone(),
            &mut self.outputs,
            &self.earlier,
        )
        .await;
        if report.is_ok() {
            self.earlier.clear();
            manifest::write(
                &self.root,
                &self.root.join(&self.config.output_dir),
                self.outputs.keys(),
            );
        }
        if let Ok(report) = &mut report
            && let Some(cache) = &self.cache
        {
            report.cached = cache.hits();
            cache.prune();
        }
        // Diagnostics plugins sent as notifications, during this build.
        let notified = self.events.take_diagnostics();
        let mut report = report?;
        report.diagnostics.extend(notified);
        self.dependencies.clone_from(&report.dependencies);
        Ok(report)
    }

    /// The files the last build's results depended on besides the sources
    /// (see [`BuildReport::dependencies`]), to watch for changes.
    pub fn dependencies(&self) -> &std::collections::BTreeSet<PathBuf> {
        &self.dependencies
    }

    /// The files (and directories) the plugins read their settings from
    /// (see `InitializeResult::config_files`), such as a theme directory's
    /// files: a change to one is a change of settings, which needs the
    /// plugins restarted, as `lsdocs serve` does.
    pub fn config_files(&self) -> std::collections::BTreeSet<PathBuf> {
        self.plugins
            .iter()
            .flat_map(|p| p.config_files.iter().cloned())
            .collect()
    }

    /// The configuration the session builds.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Stops every plugin.
    pub async fn stop(self) {
        stop_plugins(self.plugins).await;
    }
}

/// The `initialize` params for a project with these source files.
fn initialize_params(config: &Config, root: &Path, files: Vec<String>) -> InitializeParams {
    InitializeParams {
        protocol_version: PROTOCOL_VERSION.into(),
        host: ProgramInfo {
            name: "lsdocs".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        project: ProjectInfo {
            root: std::path::absolute(root)
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            source_dir: std::path::absolute(root.join(&config.source_dir))
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            files,
        },
        site: SiteInfo {
            title: config.title.clone(),
            base_url: config.base_url.clone(),
        },
        config: ConfigInfo {
            dir: std::path::absolute(config_dir(root))
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            name: String::new(),
        },
    }
}

/// Where plugins' settings are: `.config/` in the project directory.
pub fn config_dir(root: &Path) -> std::path::PathBuf {
    root.join(".config")
}

/// Starts every configured plugin; if one fails, stops those started.
async fn start_plugins(
    config: &Config,
    init: &InitializeParams,
    root: &Path,
    builtins: &Builtins,
    events: &Events,
) -> Result<Vec<Arc<PluginClient>>, HostError> {
    let mut plugins = Vec::with_capacity(config.plugins.len());
    let _phase = Phase::start("start", format_args!("{} plugin(s)", config.plugins.len()));
    for entry in &config.plugins {
        match PluginClient::start(entry, init, root, builtins, events).await {
            Ok(plugin) => plugins.push(Arc::new(plugin)),
            Err(e) => {
                stop_plugins(plugins).await;
                return Err(e);
            }
        }
    }
    events.set_plugins(&plugins);
    Ok(plugins)
}

/// Stops plugins. Every task using one has finished by now, so each `Arc`
/// is the last one.
async fn stop_plugins(plugins: Vec<Arc<PluginClient>>) {
    for plugin in plugins {
        let Ok(plugin) = Arc::try_unwrap(plugin) else {
            tracing::warn!("a plugin is still in use at shutdown");
            continue;
        };
        if let Err(e) = plugin.shutdown().await {
            tracing::warn!("{e}");
        }
    }
}

async fn run_pipeline(
    config: &Config,
    root: &Path,
    files: &[String],
    plugins: &[Arc<PluginClient>],
    cache: Option<Arc<cache::Cache>>,
    previous: &mut HashMap<String, blake3::Hash>,
    earlier: &[String],
) -> Result<BuildReport, HostError> {
    let mut report = BuildReport::default();
    let source_dir = root.join(&config.source_dir);
    let output_dir = root.join(&config.output_dir);

    // Discover and parse. Files no parser takes are assets.
    let mut to_parse = Vec::new();
    let mut assets = Vec::new();
    for source in files.iter().cloned() {
        let ext = source.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        let parser = plugins.iter().find(|p| {
            p.capabilities
                .parse
                .as_ref()
                .is_some_and(|cap| cap.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
                && p.wants_file(&source)
        });
        match parser {
            Some(parser) => to_parse.push((source, Arc::clone(parser))),
            None => assets.push(source),
        }
    }
    // Every plugin's directives and roles, for the parsers.
    let mut syntax = Syntax::default();
    for plugin in plugins {
        syntax.merge(&plugin.capabilities.syntax);
    }
    let syntax_key = serde_json::to_vec(&syntax).unwrap_or_default();
    let syntax = Arc::new(syntax);
    let phase = Phase::start(
        "parse",
        format_args!("{} document(s), {} asset(s)", to_parse.len(), assets.len()),
    );
    let parsed = in_parallel(to_parse, {
        let source_dir = source_dir.clone();
        let cache = cache.clone();
        move |(source, parser)| {
            let path = source_dir.join(&source);
            let cache = cache.clone();
            let syntax = Arc::clone(&syntax);
            let syntax_key = syntax_key.clone();
            async move {
                let text = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                        return Ok(Parsed::NotUtf8(source));
                    }
                    Err(e) => return Err(HostError::io(path, e)),
                };
                let key = cache.as_ref().and_then(|c| {
                    c.key(
                        &parser,
                        "parse",
                        &[source.as_bytes(), text.as_bytes(), &syntax_key],
                    )
                });
                if let (Some(cache), Some(key)) = (&cache, &key)
                    && let Some(result) = cache.get::<ParseResult>(key)
                {
                    tracing::trace!("parse: {source} (cached)");
                    return Ok(Parsed::Document(source, text, result));
                }
                tracing::trace!("parse: {source}");
                let result = parser
                    .parse(ParseParams {
                        source: source.clone(),
                        text: text.clone(),
                        syntax: Syntax::clone(&syntax),
                        ..ParseParams::default()
                    })
                    .await?;
                if let (Some(cache), Some(key)) = (&cache, &key) {
                    cache.put(key, &result, &result.dependencies);
                }
                Ok(Parsed::Document(source, text, result))
            }
        }
    })
    .await;
    let mut documents = Vec::new();
    for parsed in parsed {
        match parsed? {
            Parsed::NotUtf8(source) => report.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                message: "file is not valid UTF-8".into(),
                source: Some(source),
                ..Diagnostic::default()
            }),
            Parsed::Document(source, text, result) => {
                add_diagnostics(&mut report, &source, result.diagnostics);
                add_dependencies(&mut report, root, &result.dependencies);
                let mut document = result.document;
                document.source = source.clone();
                report.sources.insert(source, text);
                documents.push(document);
            }
        }
    }

    // Normalize: generated ids and link targets, the same for every parser.
    let problems = normalize::normalize(&mut documents);
    report.diagnostics.extend(problems);
    drop(phase);

    // Transform, one transformer at a time; within a pass, documents in
    // parallel.
    let transformers: Vec<_> = plugins
        .iter()
        .filter(|p| p.capabilities.transform.is_some())
        .collect();
    let phase = Phase::start(
        "transform",
        format_args!(
            "{} document(s) with {} plugin(s)",
            documents.len(),
            transformers.len()
        ),
    );
    for plugin in transformers {
        tracing::debug!("transform: plugin `{}`", plugin.name);
        let collects = plugin
            .capabilities
            .transform
            .as_ref()
            .is_some_and(|t| t.each);
        let mut selected: Vec<usize> = (0..documents.len())
            .filter(|&i| plugin.wants_document(&documents[i]))
            .collect();
        // Apply results depend on everything collected, so their cache keys
        // include a digest of it.
        let mut collected_digest = Vec::new();
        if collects {
            let inputs = selected.iter().map(|&i| documents[i].clone()).collect();
            let results = in_parallel(inputs, {
                let plugin = Arc::clone(plugin);
                let cache = cache.clone();
                move |document: Document| {
                    let plugin = Arc::clone(&plugin);
                    let cache = cache.clone();
                    async move {
                        let source = document.source.clone();
                        let key = cache::document_key(&cache, &plugin, "collect", &document, &[]);
                        if let Some(result) = cache::get(&cache, &key) {
                            return Ok((source, result));
                        }
                        let result = plugin.read(ParseTransformEachParams { document }).await?;
                        cache::put(&cache, &key, &result, &result.dependencies);
                        Ok((source, result))
                    }
                }
            })
            .await;
            let mut data = serde_json::Map::new();
            for result in results {
                let (source, result) = result?;
                add_diagnostics(&mut report, &source, result.diagnostics);
                add_dependencies(&mut report, root, &result.dependencies);
                data.insert(source, result.data);
            }
            let collected = Value::Object(data);
            if cache.is_some() {
                collected_digest = cache::digest(&collected);
            }
            let generated = plugin.set_collected(collected).await?;
            // Applies may use what the plugin generated (an index of API
            // items, say), so their keys cover it too.
            if cache.is_some() && !generated.documents.is_empty() {
                collected_digest = cache::digest(&(&collected_digest, &generated.documents));
            }
            report.diagnostics.extend(generated.diagnostics);
            add_dependencies(&mut report, root, &generated.dependencies);
            // Generated documents join the site, after a check that their
            // paths are free.
            let mut sources: std::collections::BTreeSet<String> =
                documents.iter().map(|d| d.source.clone()).collect();
            let mut new = Vec::new();
            for document in generated.documents {
                if !is_safe_output_path(&document.source)
                    || !sources.insert(document.source.clone())
                {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "plugin `{}` generated a document at `{}`, which is taken or not a valid path",
                            plugin.name, document.source
                        ),
                        ..Diagnostic::default()
                    });
                    continue;
                }
                // Marked, so themes can tell it has no source file (no
                // edit link, say).
                let mut document = document;
                document
                    .metadata
                    .insert("generated".into(), serde_json::Value::Bool(true));
                new.push(document);
            }
            report
                .diagnostics
                .extend(normalize::normalize_among(&mut new, &sources));
            for document in new {
                selected.push(documents.len());
                documents.push(document);
            }
        }
        let collected_digest = Arc::new(collected_digest);
        let inputs: Vec<(usize, Document)> = selected
            .iter()
            .map(|&i| {
                let placeholder = Document::new(documents[i].source.clone());
                (i, std::mem::replace(&mut documents[i], placeholder))
            })
            .collect();
        let results = in_parallel(inputs, {
            let plugin = Arc::clone(plugin);
            let cache = cache.clone();
            move |(i, document): (usize, Document)| {
                let plugin = Arc::clone(&plugin);
                let cache = cache.clone();
                let digest = Arc::clone(&collected_digest);
                async move {
                    let key = cache::document_key(&cache, &plugin, "apply", &document, &digest);
                    if let Some(result) = cache::get(&cache, &key) {
                        return Ok((i, result));
                    }
                    let result = plugin.apply(document).await?;
                    cache::put(&cache, &key, &result, &result.dependencies);
                    Ok((i, result))
                }
            }
        })
        .await;
        // Links the transformer added (a button's, say) get targets, as
        // parsed ones did.
        let sources: std::collections::BTreeSet<String> =
            documents.iter().map(|d| d.source.clone()).collect();
        for result in results {
            let (i, result) = result?;
            let source = std::mem::take(&mut documents[i].source);
            add_diagnostics(&mut report, &source, result.diagnostics);
            add_dependencies(&mut report, root, &result.dependencies);
            documents[i] = result.document;
            documents[i].source = source;
            normalize::link_targets(&mut documents[i], &sources);
        }
    }

    drop(phase);

    // Render, documents in parallel.
    let mut outputs: Vec<(String, Vec<u8>)> = Vec::new();
    let phase = Phase::start("render", format_args!("{} document(s)", documents.len()));
    if !documents.is_empty() {
        let (renderer, render) = plugins
            .iter()
            .find_map(|p| {
                let render = p.capabilities.render.as_ref()?;
                (!render.formats.is_empty()).then_some((p, render))
            })
            .ok_or(HostError::NoRenderer)?;
        let format = render.formats[0].clone();
        let site = render.all;
        let results = in_parallel(documents, {
            let renderer = Arc::clone(renderer);
            let format = format.clone();
            let cache = cache.clone();
            move |document: Document| {
                let renderer = Arc::clone(&renderer);
                let format = format.clone();
                let cache = cache.clone();
                async move {
                    let source = document.source.clone();
                    let metadata = if site {
                        document.metadata.clone()
                    } else {
                        Default::default()
                    };
                    let key = cache::document_key(
                        &cache,
                        &renderer,
                        "render",
                        &document,
                        format.as_bytes(),
                    );
                    if let Some(result) = cache::get(&cache, &key) {
                        tracing::trace!("render: {source} (cached)");
                        return Ok((source, metadata, result));
                    }
                    tracing::trace!("render: {source}");
                    let result = renderer.render(RenderParams { document, format }).await?;
                    cache::put(&cache, &key, &result, &[]);
                    Ok((source, metadata, result))
                }
            }
        })
        .await;
        let mut pages = Vec::new();
        for result in results {
            let (source, metadata, result) = result?;
            add_diagnostics(&mut report, &source, result.diagnostics);
            let stem = match source.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem,
                _ => &source,
            };
            let path = format!("{stem}.{}", result.extension);
            outputs.push((path.clone(), result.output));
            pages.push(RenderedPage {
                source,
                path,
                metadata,
                // Kept only for `render/transform/all`, like the metadata.
                data: if site { result.data } else { Value::Null },
            });
            report.documents += 1;
        }
        if site {
            let result = renderer
                .render_all(RenderTransformAllParams {
                    format: format.clone(),
                    pages,
                })
                .await?;
            report.diagnostics.extend(result.diagnostics);
            for file in result.files {
                let taken =
                    outputs.iter().any(|(p, _)| *p == file.path) || assets.contains(&file.path);
                if !is_safe_output_path(&file.path) || taken {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "plugin `{}` returned a site file with an invalid or taken path `{}`",
                            renderer.name, file.path
                        ),
                        ..Diagnostic::default()
                    });
                    continue;
                }
                outputs.push((file.path, file.output));
            }
        }
    }

    drop(phase);

    // Write what changed, then delete what the last build (of this session,
    // or the one the output manifest records) wrote but this one did not.
    let phase = Phase::start(
        "write",
        format_args!("{} file(s)", outputs.len() + assets.len()),
    );
    let mut current = HashMap::new();
    for (rel, bytes) in outputs {
        if write_if_changed(&output_dir, &rel, &bytes, previous, &mut current)? {
            report.changed.push(rel.clone());
        }
        report.written.push(rel);
    }
    for rel in assets {
        let from = source_dir.join(&rel);
        let bytes = std::fs::read(&from).map_err(|e| HostError::io(&from, e))?;
        if write_if_changed(&output_dir, &rel, &bytes, previous, &mut current)? {
            report.changed.push(rel.clone());
        }
        report.written.push(rel);
        report.assets += 1;
    }
    let mut stale: Vec<&String> = previous
        .keys()
        .chain(earlier)
        .filter(|rel| !current.contains_key(*rel))
        .collect();
    stale.sort();
    stale.dedup();
    for rel in stale {
        let path = output_dir.join(rel);
        match std::fs::remove_file(&path) {
            Ok(()) => report.changed.push(rel.clone()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(HostError::io(path, e)),
        }
    }
    *previous = current;
    drop(phase);
    Ok(report)
}

/// Writes `bytes` to `rel` under `output_dir` unless the file already has
/// that content, judged by `previous` (digests from the last build) or by
/// reading the file. Records the digest in `current`; returns whether the
/// file was written.
fn write_if_changed(
    output_dir: &Path,
    rel: &str,
    bytes: &[u8],
    previous: &HashMap<String, blake3::Hash>,
    current: &mut HashMap<String, blake3::Hash>,
) -> Result<bool, HostError> {
    let digest = blake3::hash(bytes);
    current.insert(rel.to_owned(), digest);
    let path = output_dir.join(rel);
    let unchanged = match previous.get(rel) {
        Some(known) => *known == digest && path.is_file(),
        None => std::fs::read(&path).is_ok_and(|existing| existing == bytes),
    };
    if unchanged {
        return Ok(false);
    }
    write_file(&path, bytes)?;
    Ok(true)
}

/// Notes the files a result depends on (relative to the site `root`).
fn add_dependencies(report: &mut BuildReport, root: &Path, dependencies: &[String]) {
    for dependency in dependencies {
        let path = root.join(dependency);
        report
            .dependencies
            .insert(std::path::absolute(&path).unwrap_or(path));
    }
}

fn add_diagnostics(report: &mut BuildReport, source: &str, diagnostics: Vec<Diagnostic>) {
    report
        .diagnostics
        .extend(diagnostics.into_iter().map(|mut d| {
            d.source.get_or_insert_with(|| source.to_owned());
            d
        }));
}

/// Whether a plugin-chosen output path stays inside the output directory:
/// relative, `/`-separated, with no empty, `.` or `..` segments.
pub(crate) fn is_safe_output_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), HostError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| HostError::io(parent, e))?;
    }
    std::fs::write(path, bytes).map_err(|e| HostError::io(path, e))
}

/// Files under `dir`, relative to it with `/` separators, sorted. Hidden
/// files and directories (starting with `.`) are skipped.
fn discover(dir: &Path) -> Result<Vec<String>, HostError> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), HostError> {
        let entries = std::fs::read_dir(dir).map_err(|e| HostError::io(dir, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| HostError::io(dir, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let file_type = entry
                .file_type()
                .map_err(|e| HostError::io(entry.path(), e))?;
            if file_type.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, "", &mut files)?;
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn in_parallel_keeps_input_order() {
        // Later items finish first; results still come back in input order.
        let items: Vec<u64> = (0..20).collect();
        let results = in_parallel(items, |i| async move {
            tokio::time::sleep(std::time::Duration::from_millis(20 - i)).await;
            i * 10
        })
        .await;
        assert_eq!(results, (0..20).map(|i| i * 10).collect::<Vec<_>>());
    }

    #[test]
    fn output_paths_stay_inside_the_output_dir() {
        for ok in ["sitemap.xml", "a/b.json"] {
            assert!(is_safe_output_path(ok), "{ok}");
        }
        for bad in [
            "",
            "/etc/x",
            "../x",
            "a/../../x",
            "a//b",
            "./x",
            "C:/x",
            "a\\b",
        ] {
            assert!(!is_safe_output_path(bad), "{bad}");
        }
    }

    #[test]
    fn line_col_counts_lines_and_characters() {
        let text = "ab\ncdé\nf";
        assert_eq!(line_col(text, 0), (1, 1));
        assert_eq!(line_col(text, 3), (2, 1));
        assert_eq!(line_col(text, 7), (2, 4)); // after "cdé" (é is 2 bytes)
        assert_eq!(line_col(text, 6), (2, 3)); // inside é: clamps to its start
        assert_eq!(line_col(text, 99), (3, 2));
    }

    #[test]
    fn diagnostics_are_formatted_with_locations() {
        let mut report = BuildReport::default();
        report.sources.insert("a.md".into(), "one\ntwo".into());
        let d = Diagnostic {
            severity: Severity::Warning,
            message: "bad link".into(),
            source: Some("a.md".into()),
            span: Some(lsdocs_protocol::doctree::Span::new(5, 6)),
            code: Some("broken-link".into()),
        };
        assert_eq!(
            report.format_diagnostic(&d),
            "warning[broken-link]: a.md:2:2: bad link"
        );
        let bare = Diagnostic {
            message: "plugin crashed".into(),
            ..Diagnostic::default()
        };
        assert_eq!(report.format_diagnostic(&bare), "error: plugin crashed");
    }
}
