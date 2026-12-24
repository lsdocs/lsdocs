//! The lsdocs build pipeline. Plugins are run by `lsdocs_runtime`.
//!
//! [`build`] runs one build:
//!
//! 1. **Discover** files under the source directory.
//! 2. **Start** every configured plugin with `lsdocs_runtime`: builtins
//!    in-process, others as child processes over stdio or a pipe. Each one
//!    is initialized, with the list of discovered files in
//!    [`ProjectInfo::files`], and its capabilities recorded.
//! 3. **Parse** each file with the first parser (in config order) that
//!    handles its extension and whose `files` globs match. Files no parser
//!    takes are copied to the output as static assets.
//! 4. **Normalize** the parsed documents (see the `normalize` module):
//!    generated ids for sections and headings, and link targets.
//! 5. **Run the hooks** of the stages before render (`generate`, `draft`,
//!    `edit`, `layout`) as the build graph orders them (see the `schedule`
//!    module). Each stage is a barrier: no hook of a stage starts on any
//!    document until every hook of the earlier stages has finished on
//!    every document, so every `draft` hook sees the pages `generate`
//!    made. Within a stage each document walks the document hooks on its
//!    own, in priority order (lower first, then config order), a hook
//!    skipping documents without a node kind it reads; project
//!    hooks and exports wait only for what they depend on, and documents
//!    project hooks generate join the walk after them. Link targets are set
//!    again after a hook that writes links. Then references no plugin
//!    resolved are replaced by their text, with a warning.
//! 6. **Render** each document with the first renderer, in its first format.
//! 7. **Index, then audit**: the `index` hooks read the `pages` export
//!    (every rendered page) and return files no single page makes; the
//!    renderer's are taken first, then the other plugins' in config order.
//!    The `audit` hooks run after every `index` hook, to check what goes
//!    out.
//! 8. **Write** rendered files and assets to the output directory, and
//!    delete what the last build wrote and this one did not (see the
//!    `manifest` module).
//! 9. **Stop** every plugin.
//!
//! Problems with the project's content are returned as diagnostics in the
//! [`BuildReport`]; problems that stop the build are a [`HostError`].
//!
//! Documents are processed in parallel on the runtime's worker threads,
//! each plugin handling at most its `max_concurrency` requests at once (by
//! default, one per CPU). Results are gathered in graph order, then source
//! order, so the output and the order of diagnostics do not depend on
//! timing.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsdocs_config::Config;
use lsdocs_protocol::doctree::Document;
use lsdocs_protocol::{
    Diagnostic, Entry, FILES, FileBase, FileContent, FileEntry, PAGES, ParseParams, ParseResult,
    ProgramInfo, RenderParams, RenderedPage, Severity, Syntax,
};

mod cache;
mod entries;
pub mod fix;
mod manifest;
mod normalize;
mod places;
mod schedule;
mod stash;

pub use cache::DIR as CACHE_DIR;
pub use normalize::slug;

pub use lsdocs_protocol::shape;
pub use lsdocs_runtime::Builtins;
pub use lsdocs_runtime::command;
pub use lsdocs_runtime::config_dir;
use lsdocs_runtime::{PluginClient, PluginError, Plugins, discover, initialize_params};
pub use lsdocs_runtime::{collections, graph};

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
    /// Starting, talking to or stopping a plugin failed.
    Plugin(PluginError),
    /// There are documents to render but no plugin can render.
    NoRenderer,
    /// The host itself failed (a bug): the hook graph could not be run to
    /// the end, say.
    Internal(String),
}

impl HostError {
    fn io(path: impl Into<PathBuf>, error: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            error,
        }
    }
}

impl From<PluginError> for HostError {
    fn from(error: PluginError) -> Self {
        Self::Plugin(error)
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::Config(msg) => write!(f, "config: {msg}"),
            HostError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            HostError::Plugin(error) => error.fmt(f),
            HostError::NoRenderer => f.write_str("no configured plugin can render documents"),
            HostError::Internal(msg) => write!(f, "internal error: {msg}"),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HostError::Io { error, .. } => Some(error),
            HostError::Plugin(error) => error.source(),
            _ => None,
        }
    }
}

/// How to build.
#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// Reuse results from earlier builds, kept in [`CACHE_DIR`] at the
    /// project root: the host's, and what plugins keep in their stashes.
    /// On by default.
    pub cache: bool,
    /// Render and write the output. When false, the build stops after the
    /// hooks that run before render: nothing is written to (or deleted from)
    /// the output directory, no renderer is needed, and cache entries the
    /// build did not use are kept. On by default.
    pub output: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            cache: true,
            output: true,
        }
    }
}

/// Editor text that replaces source files' content on disk (the language
/// server's unsaved documents): by source path, relative to the source
/// directory with `/` separators. Cheap to clone; clones share the set.
/// Results derived from overlay text are cached in memory only.
#[derive(Debug, Clone, Default)]
pub struct Overlays(Arc<std::sync::RwLock<HashMap<String, String>>>);

impl Overlays {
    /// Uses `text` for `source` instead of the file.
    pub fn set(&self, source: &str, text: String) {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(source.to_owned(), text);
    }

    /// Reads `source` from disk again.
    pub fn remove(&self, source: &str) {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(source);
    }

    /// The overlay text of `source`, if any.
    pub fn get(&self, source: &str) -> Option<String> {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(source)
            .cloned()
    }

    /// The sources with an overlay.
    fn sources(&self) -> std::collections::HashSet<String> {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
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
    /// For a build without output ([`BuildOptions::output`] false): every
    /// document as it stands after the hooks that run before render (links
    /// resolved, ...), for the language server. Empty for builds with output.
    pub trees: Vec<lsdocs_protocol::doctree::Document>,
    /// Files results depend on besides the sources (included files, the
    /// code of generated API pages), for `lsdocs serve` to watch.
    pub dependencies: std::collections::BTreeSet<PathBuf>,
    /// Source text of each parsed document, for locating diagnostics.
    sources: HashMap<String, String>,
    /// The source directory, for locating those in its other files.
    source_dir: PathBuf,
    /// The indices of the diagnostics [`is_brought_in`](Self::is_brought_in)
    /// is about.
    brought_in: std::collections::HashSet<usize>,
    /// How many of the first `diagnostics` came from the parse stage.
    parsed: usize,
}

impl BuildReport {
    /// Whether any diagnostic is an error (lint findings never count).
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| !d.lint && d.severity == Severity::Error)
    }

    /// Whether any diagnostic is a warning (lint findings never count).
    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| !d.lint && d.severity == Severity::Warning)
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
        let location = match (&d.source, self.position(d)) {
            (Some(source), Some((line, col))) => format!("{source}:{line}:{col}: "),
            (Some(source), None) => format!("{source}: "),
            _ => String::new(),
        };
        format!("{severity}{code}: {location}{}", d.message)
    }

    /// The diagnostics a parser reported while parsing a document in the
    /// parse stage (and "file is not valid UTF-8"), cached results
    /// included; they are also the first of [`diagnostics`](Self::diagnostics).
    pub fn parser_diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics[..self.parsed.min(self.diagnostics.len())]
    }

    /// Whether `diagnostics[index]` is about a node a plugin brought into a
    /// document from another file (a broken link in a doc comment), which
    /// is the file it is in.
    pub fn is_brought_in(&self, index: usize) -> bool {
        self.brought_in.contains(&index)
    }

    /// The one-based line and column (in characters) where `d`'s span
    /// starts: in a parsed document, or in another file (a doc comment's
    /// source file), read from disk.
    pub fn position(&self, d: &Diagnostic) -> Option<(usize, usize)> {
        let (source, span) = (d.source.as_ref()?, d.span?);
        let text = match self.sources.get(source) {
            Some(text) => std::borrow::Cow::Borrowed(text.as_str()),
            // An absolute `source` replaces the directory.
            None => {
                std::borrow::Cow::Owned(std::fs::read_to_string(self.source_dir.join(source)).ok()?)
            }
        };
        Some(line_col(&text, span.start as usize))
    }

    /// The text a document was parsed from, by its source path.
    pub fn source_text(&self, source: &str) -> Option<&str> {
        self.sources.get(source).map(String::as_str)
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

/// The plugin that parses `source`: the first whose `parse` capability
/// takes its extension and whose `files` patterns take it.
fn parser_for<'p>(plugins: &'p [Arc<PluginClient>], source: &str) -> Option<&'p Arc<PluginClient>> {
    let ext = source.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    plugins.iter().find(|p| {
        p.capabilities()
            .parse
            .as_ref()
            .is_some_and(|cap| cap.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
            && p.wants_file(source)
    })
}

/// Parses `text` as `source` with `parser`, through the cache: stored on
/// disk when `persist`, else in memory only (overlay text).
async fn parse_text(
    parser: &PluginClient,
    cache: &Option<Arc<cache::Cache>>,
    syntax: &Syntax,
    syntax_key: &[u8],
    source: &str,
    text: &str,
    persist: bool,
) -> Result<ParseResult, HostError> {
    let key = cache.as_ref().and_then(|c| {
        c.key(
            parser,
            "parse",
            &[source.as_bytes(), text.as_bytes(), syntax_key],
        )
    });
    if let (Some(cache), Some(key)) = (cache, &key)
        && let Some(result) = cache.get::<ParseResult>(key)
    {
        tracing::trace!("parse: {source} (cached)");
        return Ok(result);
    }
    tracing::trace!("parse: {source}");
    let result = parser
        .parse(ParseParams {
            source: source.to_owned(),
            text: text.to_owned(),
            syntax: syntax.clone(),
            ..ParseParams::default()
        })
        .await?;
    if let (Some(cache), Some(key)) = (cache, &key) {
        if persist {
            cache.put(key, &result, &result.dependencies);
        } else {
            cache.remember(source, key, &result, &result.dependencies);
        }
    }
    Ok(result)
}

/// Parses one document at a time, beside builds: the language server's
/// as-you-type parse. Taken from a session with [`Session::parser`], it
/// parses with the session's running plugins, those a build started again
/// included, until the session stops. Results are cached in memory only.
#[derive(Clone)]
pub struct DocumentParser {
    parsers: SharedParsers,
    cache: Option<Arc<cache::Cache>>,
}

/// A session's [`Parsers`], shared with its [`DocumentParser`]s.
type SharedParsers = Arc<std::sync::RwLock<Arc<Parsers>>>;

/// What a [`DocumentParser`] parses with: the running plugins and their
/// declared syntax. Empty while the plugins restart and once the session
/// stopped, so that the session holds the only lasting handle to each
/// plugin and can shut it down.
#[derive(Default)]
struct Parsers {
    plugins: Vec<Arc<PluginClient>>,
    syntax: Arc<Syntax>,
    syntax_key: Arc<Vec<u8>>,
}

impl Parsers {
    fn of(plugins: &Plugins) -> Self {
        let syntax = plugins.syntax();
        Self {
            plugins: plugins.clients().to_vec(),
            syntax_key: Arc::new(serde_json::to_vec(&syntax).unwrap_or_default()),
            syntax: Arc::new(syntax),
        }
    }
}

impl fmt::Debug for DocumentParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentParser")
            .field("plugins", &self.current().plugins.len())
            .finish_non_exhaustive()
    }
}

impl DocumentParser {
    fn current(&self) -> Arc<Parsers> {
        match self.parsers.read() {
            Ok(p) => p.clone(),
            Err(e) => e.into_inner().clone(),
        }
    }

    /// Whether a plugin parses `source`.
    pub fn handles(&self, source: &str) -> bool {
        parser_for(&self.current().plugins, source).is_some()
    }

    /// Parses `text` as `source` (relative to the source directory, `/`
    /// separators): `None` when no plugin parses it. The diagnostics are
    /// the parse stage's, as a build reports them for that document.
    pub async fn parse(&self, source: &str, text: &str) -> Result<Option<ParseResult>, HostError> {
        let parsers = self.current();
        let Some(parser) = parser_for(&parsers.plugins, source) else {
            return Ok(None);
        };
        let mut result = parse_text(
            parser,
            &self.cache,
            &parsers.syntax,
            &parsers.syntax_key,
            source,
            text,
            false,
        )
        .await?;
        for d in &mut result.diagnostics {
            places::locate(d, &result.document.sources);
            places::unmark(d);
            d.source.get_or_insert_with(|| source.to_owned());
        }
        Ok(Some(result))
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
    let width = lsdocs_runtime::default_concurrency() * 2;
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

/// Builds the project configured by `config`, whose paths are relative to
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

/// A project's plugins kept running between builds, as `lsdocs serve` does.
///
/// Each [`Session::build`] rediscovers the source files. Plugins are told
/// the file list when they start, so when files are added or removed they
/// are restarted first. The build cache is kept in memory too, and output
/// files are only written when their content changed; files an earlier
/// build of the session wrote but this one did not are deleted.
pub struct Session {
    config: Config,
    root: PathBuf,
    plugins: Plugins,
    /// Where they keep their stashes.
    stash: stash::StashRoot,
    cache: Option<Arc<cache::Cache>>,
    /// Digests of the files the last build left in the output directory.
    outputs: HashMap<String, blake3::Hash>,
    /// From the output manifest: the files an earlier session's last build
    /// wrote, until a build of this session has pruned against them, and
    /// the files of builds with other output prefixes, never deleted.
    earlier: manifest::Earlier,
    /// Whether builds render and write the output ([`BuildOptions::output`]).
    output: bool,
    /// The files the last build's results depended on.
    dependencies: std::collections::BTreeSet<PathBuf>,
    /// Editor text over source files.
    overlays: Overlays,
    /// What the session's [`DocumentParser`]s parse with.
    parsers: SharedParsers,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("root", &self.root)
            .field("plugins", &self.plugins.clients().len())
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
        let stash = if options.cache {
            stash::StashRoot::kept(root)
        } else {
            stash::StashRoot::own().map_err(|e| HostError::io(std::env::temp_dir(), e))?
        };
        let init = init_params(&config, root, files, &stash);
        let plugins = {
            let _phase = Phase::start("start", format_args!("{} plugin(s)", config.plugins.len()));
            Plugins::start(&config, init, root, builtins).await?
        };
        let cache = options
            .cache
            .then(|| Arc::new(cache::Cache::new(cache::dir(root), plugins.init())));
        let earlier = manifest::read(
            root,
            &root.join(&config.output_dir),
            &plugins.output_prefix().joined().unwrap_or_default(),
        );
        Ok(Self {
            root: root.to_path_buf(),
            parsers: Arc::new(std::sync::RwLock::new(Arc::new(Parsers::of(&plugins)))),
            plugins,
            stash,
            cache,
            earlier,
            outputs: HashMap::new(),
            output: options.output,
            dependencies: std::collections::BTreeSet::new(),
            overlays: Overlays::default(),
            config,
        })
    }

    /// Builds the project, restarting the plugins first if the set of source
    /// files changed since they started, and otherwise restarting any whose
    /// process exited.
    pub async fn build(&mut self) -> Result<BuildReport, HostError> {
        let files = discover(&self.root.join(&self.config.source_dir))?;
        // Parsers let go of the plugins while they start again: a plugin
        // is shut down only once nothing else holds it.
        self.share_parsers(false);
        let started = if files != self.plugins.init().project.files {
            tracing::info!("source files added or removed; restarting plugins");
            let init = init_params(&self.config, &self.root, files, &self.stash);
            let _phase = Phase::start(
                "start",
                format_args!("{} plugin(s)", self.config.plugins.len()),
            );
            self.plugins.restart(init).await
        } else {
            // A plugin that exited (during the last build, say) is started
            // again; one still dead fails this build.
            self.plugins.revive().await.map(drop)
        };
        self.share_parsers(true);
        started?;
        if let Some(cache) = &self.cache {
            cache.begin_build();
            cache.set_volatile(self.overlays.sources());
        }
        let mut report = run_pipeline(
            &self.config,
            &self.root,
            &self.plugins.init().project.files,
            &self.plugins,
            self.cache.clone(),
            self.output.then_some((&mut self.outputs, &self.earlier)),
            &self.overlays,
        )
        .await;
        if report.is_ok() && self.output {
            self.earlier.files.clear();
            manifest::write(
                &self.root,
                &self.root.join(&self.config.output_dir),
                &self.plugins.output_prefix().joined().unwrap_or_default(),
                self.outputs.keys(),
            );
        }
        if let Ok(report) = &mut report
            && let Some(cache) = &self.cache
        {
            report.cached = cache.hits();
            if self.output {
                cache.prune();
            } else {
                // Nothing on disk to prune, but memory fills up as the text
                // changes (editor text is kept in memory only).
                cache.prune_memory();
            }
        }
        // Diagnostics plugins sent as notifications, during this build.
        let mut notified = self.plugins.take_diagnostics();
        for d in &mut notified {
            places::locate(d, &[]);
        }
        let mut report = report?;
        report.diagnostics.extend(notified);
        places::settle(&mut report);
        self.dependencies.clone_from(&report.dependencies);
        Ok(report)
    }

    /// Every directive and role the session's parsers build in and its
    /// plugins define (descriptions included; a definition replaces a
    /// builtin of the same name): a snapshot, for completion and hover.
    pub fn syntax(&self) -> Arc<Syntax> {
        let mut syntax = self.plugins.syntax();
        for client in self.plugins.clients() {
            let Some(parse) = &client.capabilities().parse else {
                continue;
            };
            for d in &parse.builtins.directives {
                if syntax.directive(&d.name).is_none() {
                    syntax.directives.push(d.clone());
                }
            }
            for r in &parse.builtins.roles {
                if !syntax.roles.iter().any(|known| known.name == r.name) {
                    syntax.roles.push(r.clone());
                }
            }
        }
        Arc::new(syntax)
    }

    /// A parser for one document at a time that runs beside builds (see
    /// [`DocumentParser`]).
    pub fn parser(&self) -> DocumentParser {
        DocumentParser {
            parsers: self.parsers.clone(),
            cache: self.cache.clone(),
        }
    }

    /// Sets what this session's [`DocumentParser`]s parse with: the
    /// running plugins or (`false`) none.
    fn share_parsers(&self, running: bool) {
        let parsers = Arc::new(if running {
            Parsers::of(&self.plugins)
        } else {
            Parsers::default()
        });
        match self.parsers.write() {
            Ok(mut p) => *p = parsers,
            Err(e) => *e.into_inner() = parsers,
        }
    }

    /// The editor text that replaces source files in this session's builds
    /// (shared: changes apply to the next build).
    pub fn overlays(&self) -> Overlays {
        self.overlays.clone()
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
        self.plugins.config_files()
    }

    /// The hook graph the plugins' declarations gave.
    pub fn graph(&self) -> &lsdocs_runtime::graph::BuildGraph {
        self.plugins.graph()
    }

    /// Who reads and writes each collection, with their shapes.
    pub fn collections(&self) -> &lsdocs_runtime::collections::CollectionPlan {
        self.plugins.collections()
    }

    /// The configuration the session builds.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Stops every plugin.
    pub async fn stop(self) {
        self.share_parsers(false);
        self.plugins.stop().await;
    }
}

/// This program, as plugins are told in `initialize`.
fn host_info() -> ProgramInfo {
    ProgramInfo {
        name: "lsdocs".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// The `initialize` params of a command session (see [`command`]): the
/// project's, with no file list.
pub fn command_init(config: &Config, root: &Path) -> lsdocs_protocol::InitializeParams {
    init_params(config, root, Vec::new(), &stash::StashRoot::kept(root))
}

/// The `initialize` params for the project, with the stash root (each
/// plugin gets a directory in it).
fn init_params(
    config: &Config,
    root: &Path,
    files: Vec<String>,
    stash: &stash::StashRoot,
) -> lsdocs_protocol::InitializeParams {
    let mut init = initialize_params(config, root, files, host_info());
    init.stash = stash.path().to_string_lossy().into_owned();
    init
}

async fn run_pipeline(
    config: &Config,
    root: &Path,
    files: &[String],
    set: &Plugins,
    cache: Option<Arc<cache::Cache>>,
    // The digests of the files the last build wrote, and the earlier
    // manifest; `None` builds without output (see [`BuildOptions::output`]).
    output: Option<(&mut HashMap<String, blake3::Hash>, &manifest::Earlier)>,
    overlays: &Overlays,
) -> Result<BuildReport, HostError> {
    let plugins = set.clients();
    let source_dir = root.join(&config.source_dir);
    let mut report = BuildReport {
        source_dir: source_dir.clone(),
        ..BuildReport::default()
    };
    let output_dir = root.join(&config.output_dir);

    // Discover and parse. Files no parser takes are assets.
    let mut to_parse = Vec::new();
    let mut assets = Vec::new();
    for source in files.iter().cloned() {
        match parser_for(plugins, &source) {
            Some(parser) => to_parse.push((source, Arc::clone(parser))),
            None => assets.push(source),
        }
    }
    // Every plugin's directives and roles, for the parsers.
    let syntax = set.syntax();
    let syntax_key = serde_json::to_vec(&syntax).unwrap_or_default();
    let syntax = Arc::new(syntax);
    let phase = Phase::start(
        "parse",
        format_args!("{} document(s), {} asset(s)", to_parse.len(), assets.len()),
    );
    let parsed = in_parallel(to_parse, {
        let source_dir = source_dir.clone();
        let cache = cache.clone();
        let overlays = overlays.clone();
        move |(source, parser)| {
            let path = source_dir.join(&source);
            let cache = cache.clone();
            let syntax = Arc::clone(&syntax);
            let syntax_key = syntax_key.clone();
            let overlay = overlays.get(&source);
            async move {
                let from_overlay = overlay.is_some();
                let text = match overlay.map_or_else(|| std::fs::read_to_string(&path), Ok) {
                    Ok(text) => text,
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                        return Ok(Parsed::NotUtf8(source));
                    }
                    Err(e) => return Err(HostError::io(path, e)),
                };
                let result = parse_text(
                    &parser,
                    &cache,
                    &syntax,
                    &syntax_key,
                    &source,
                    &text,
                    !from_overlay,
                )
                .await?;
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
                let mut document = result.document;
                add_diagnostics(&mut report, &source, &document.sources, result.diagnostics);
                add_dependencies(&mut report, root, &result.dependencies);
                document.source = source.clone();
                report.sources.insert(source, text);
                documents.push(document);
            }
        }
    }

    report.parsed = report.diagnostics.len();

    // Normalize: generated ids and link targets, the same for every parser.
    let problems = normalize::normalize(&mut documents);
    report.diagnostics.extend(problems);
    drop(phase);

    // The hooks before render, as the build graph allows: each document
    // walks the document hooks on its own; project hooks and exports wait
    // only for what they depend on.
    let phase = Phase::start(
        "transform",
        format_args!(
            "{} document(s), {} hook(s)",
            documents.len(),
            set.graph().order.len()
        ),
    );
    let exported = schedule::run_pre_render(set, &mut documents, &cache, &mut report, root).await?;
    drop(phase);

    // References no plugin resolved show their text, with a warning (on
    // cached results too: this runs on the documents as they are now).
    for document in &mut documents {
        let mut missing = normalize::pending_references(document);
        missing.extend(normalize::unhandled_syntax(document));
        add_diagnostics(&mut report, &document.source, &document.sources, missing);
    }

    // A build without output (`lsdocs lint`) stops here: before render.
    let Some((previous, earlier)) = output else {
        report.documents = documents.len();
        report.trees = documents;
        return Ok(report);
    };

    // Where the build is written: every path below is final (relative to
    // the output directory), so under the whole output prefix unless a
    // `files` entry is `outside`.
    let prefix = set.output_prefix();
    let joined = prefix.joined();
    let under = |rel: &str| match &joined {
        Some(joined) => format!("{joined}/{rel}"),
        None => rel.to_owned(),
    };

    // Render, documents in parallel.
    let mut outputs: Vec<(String, Vec<u8>)> = Vec::new();
    let phase = Phase::start("render", format_args!("{} document(s)", documents.len()));
    let plan = set.collections();
    // Metadata is only kept if a hook reads `pages`.
    let wants_pages = plan.is_read(PAGES);
    let mut pages = Vec::new();
    // What renders wrote, by collection, in document order.
    let mut rendered: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    // Who takes each output path, for clashes.
    let mut owners: HashMap<String, String> = HashMap::new();
    if !documents.is_empty() {
        let (index, renderer, render) = plugins
            .iter()
            .enumerate()
            .find_map(|(i, p)| {
                let render = p.capabilities().render.as_ref()?;
                (!render.formats.is_empty()).then_some((i, p, render))
            })
            .ok_or(HostError::NoRenderer)?;
        let format = render.formats[0].clone();
        // A render's cache key covers the collections the renderer reads.
        let mut extra = format.clone().into_bytes();
        for item in &render.reads {
            if let lsdocs_protocol::Data::Collection(c) = item
                && let Some(digest) = exported.sent.get(&c.name)
            {
                extra.extend_from_slice(digest);
            }
        }
        let results = in_parallel(documents, {
            let renderer = Arc::clone(renderer);
            let format = format.clone();
            let cache = cache.clone();
            let extra = Arc::new(extra);
            move |document: Document| {
                let renderer = Arc::clone(&renderer);
                let format = format.clone();
                let cache = cache.clone();
                let extra = Arc::clone(&extra);
                async move {
                    let source = document.source.clone();
                    let sources = document.sources.clone();
                    let metadata = if wants_pages {
                        document.metadata.clone()
                    } else {
                        Default::default()
                    };
                    let key = cache::document_key(&cache, &renderer, "render", &document, &extra);
                    if let Some(result) = cache::get(&cache, &key) {
                        tracing::trace!("render: {source} (cached)");
                        return Ok::<_, HostError>((source, sources, metadata, result));
                    }
                    tracing::trace!("render: {source}");
                    let result = renderer.render(RenderParams { document, format }).await?;
                    cache::put(&cache, &key, &result, &[]);
                    Ok((source, sources, metadata, result))
                }
            }
        })
        .await;
        let label = format!("{}/render", renderer.name());
        for result in results {
            let (source, sources, metadata, mut result) = result?;
            add_diagnostics(&mut report, &source, &sources, result.diagnostics);
            let writer = entries::Writer {
                who: lsdocs_runtime::collections::HookOrRender::Render(index),
                label: &label,
                from: renderer.plugin_name(),
                stash: renderer.stash(),
                source: Some(&source),
            };
            let mut problems = Vec::new();
            let written = std::mem::take(&mut result.entries);
            for (name, entry) in entries::stamp(plan, &writer, written, &mut problems) {
                rendered.entry(name).or_default().push(entry);
            }
            report.diagnostics.extend(problems);
            let stem = match source.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem,
                _ => &source,
            };
            let path = format!("{stem}.{}", result.extension);
            let writer = format!("{} (the page of `{source}`)", renderer.name());
            if let Some(earlier) = owners.get(&under(&path)) {
                report
                    .diagnostics
                    .push(clash(&under(&path), earlier, &writer));
                continue;
            }
            owners.insert(under(&path), writer);
            outputs.push((under(&path), result.output));
            if wants_pages {
                pages.push(RenderedPage {
                    source,
                    path,
                    metadata,
                });
            }
            report.documents += 1;
        }
    }
    drop(phase);

    // The index and audit hooks: given `pages` and the collections
    // renderers wrote, after the entries hooks wrote to them before render.
    let phase = Phase::start("post-render", format_args!("{} page(s)", pages.len()));
    let mut held = exported.held.clone();
    for (name, entries) in rendered {
        held.entry(name).or_default().extend(entries);
    }
    let mut files = held.remove(FILES).unwrap_or_default();
    if wants_pages {
        let mut entries = Vec::with_capacity(pages.len());
        for page in &pages {
            let value = serde_json::to_value(page)
                .map_err(|e| HostError::Internal(format!("cannot encode the pages: {e}")))?;
            entries.push(Entry {
                from: "lsdocs".into(),
                source: Some(page.source.clone()),
                value,
            });
        }
        held.insert(PAGES.into(), entries);
    }
    let mut after =
        schedule::run_post_render(set, held, &exported, &cache, &mut report, root).await?;
    files.extend(after.remove(FILES).unwrap_or_default());
    drop(phase);

    // `files`: every entry, after the pages and copied files. A path taken
    // twice is an error.
    for rel in &assets {
        let writer = format!("the copied file `{rel}`");
        if let Some(earlier) = owners.get(&under(rel)) {
            report
                .diagnostics
                .push(clash(&under(rel), earlier, &writer));
        }
        owners.insert(under(rel), writer);
    }
    for entry in files {
        let file: FileEntry = match serde_json::from_value(entry.value) {
            Ok(file) => file,
            Err(e) => {
                return Err(HostError::Internal(format!(
                    "a `files` entry from `{}` passed its shape check but is not a file: {e}",
                    entry.from
                )));
            }
        };
        let writer = format!("`{}`", entry.from);
        let path = match file.base {
            None => under(&file.path),
            Some(FileBase::Outside) => match outside_base(set, prefix, &entry.from) {
                Some(base) if base.is_empty() => file.path.clone(),
                Some(base) => format!("{base}/{}", file.path),
                None => {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "{writer} wrote `{}` outside its output prefix, but declares none",
                            file.path
                        ),
                        code: Some("outside-without-prefix".into()),
                        ..Diagnostic::default()
                    });
                    continue;
                }
            },
        };
        if let Some(earlier) = owners.get(&path) {
            report.diagnostics.push(clash(&path, earlier, &writer));
            continue;
        }
        let bytes = match file.content {
            FileContent::Bytes(bytes) => bytes,
            FileContent::Stash(path) => match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "cannot read `{path}`, which {writer} wrote for `{}`: {e}",
                            file.path
                        ),
                        code: Some("file-unreadable".into()),
                        ..Diagnostic::default()
                    });
                    continue;
                }
            },
        };
        owners.insert(path.clone(), writer);
        outputs.push((path, bytes));
    }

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
        let rel = under(&rel);
        if write_if_changed(&output_dir, &rel, &bytes, previous, &mut current)? {
            report.changed.push(rel.clone());
        }
        report.written.push(rel);
        report.assets += 1;
    }
    let mut stale: Vec<&String> = previous
        .keys()
        .chain(&earlier.files)
        .filter(|rel| !current.contains_key(*rel) && !earlier.others.contains(*rel))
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

/// The folder (relative to the output directory) that `outside` files of
/// the plugin named `from` go in: the one its output prefix sits in.
/// `None` if it declared no prefix. With several instances of the plugin,
/// the first that declared one.
fn outside_base(
    set: &Plugins,
    prefix: &lsdocs_runtime::prefix::OutputPrefix,
    from: &str,
) -> Option<String> {
    set.clients()
        .iter()
        .enumerate()
        .filter(|(_, c)| c.plugin_name() == from)
        .find_map(|(i, _)| prefix.outside_base(i))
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

/// Notes the files a result depends on (relative to the project `root`).
fn add_dependencies(report: &mut BuildReport, root: &Path, dependencies: &[String]) {
    for dependency in dependencies {
        let path = root.join(dependency);
        report
            .dependencies
            .insert(std::path::absolute(&path).unwrap_or(path));
    }
}

/// Adds the problems of a result about the document `source`, whose nodes
/// come from it and the files `sources`.
fn add_diagnostics(
    report: &mut BuildReport,
    source: &str,
    sources: &[String],
    diagnostics: Vec<Diagnostic>,
) {
    report
        .diagnostics
        .extend(diagnostics.into_iter().map(|mut d| {
            places::locate(&mut d, sources);
            d.source.get_or_insert_with(|| source.to_owned());
            d
        }));
}

/// The error of two writers of one output path.
fn clash(path: &str, earlier: &str, later: &str) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        message: format!("`{path}` is written by both {earlier} and {later}"),
        code: Some("output-path-clash".into()),
        ..Diagnostic::default()
    }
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    #[test]
    fn lint_findings_do_not_fail_the_build() {
        let lint = |severity| Diagnostic {
            severity,
            message: "m".into(),
            lint: true,
            ..Diagnostic::default()
        };
        let report = BuildReport {
            diagnostics: vec![lint(Severity::Warning), lint(Severity::Error)],
            ..BuildReport::default()
        };
        assert!(!report.has_errors());
        assert!(!report.has_warnings());
    }

    use super::*;

    #[tokio::test]
    async fn file_set_change_skips_revive() {
        // A source file added between builds restarts every plugin once, with
        // the new file list; nothing is left for `revive` to do afterwards.
        let root =
            std::env::temp_dir().join(format!("lsdocs-host-{}-file-set", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.bin"), "a").unwrap();
        let builtins =
            Builtins::new().with("quiet", || lsdocs_plugin_sdk::Plugin::new("quiet", "0"));
        let config = Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "site".into(),
            versioning: None,
            plugins: vec![lsdocs_config::Plugin {
                name: "quiet".into(),
                launch: lsdocs_config::Launch::Builtin {
                    name: "quiet".into(),
                },
                files: Vec::new(),
                overrides: Vec::new(),
            }],
        };
        let options = BuildOptions {
            cache: false,
            ..BuildOptions::default()
        };
        let mut session = Session::start(config, &root, &builtins, &options)
            .await
            .unwrap();
        session.build().await.unwrap();
        std::fs::write(root.join("docs/b.bin"), "b").unwrap();
        session.build().await.unwrap();
        assert_eq!(session.plugins.init().project.files, ["a.bin", "b.bin"]);
        assert_eq!(
            session.plugins.revive().await.unwrap(),
            Vec::<String>::new()
        );
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A parser and renderer for `.txt` files, and output-files plugins.
    mod files {
        use lsdocs_plugin_sdk::protocol::{
            Builtins, Data, FileContent, FileEntry, ParseParams, ParseResult, RenderParams,
            RenderResult, RenderedPage, Stage,
        };
        use lsdocs_plugin_sdk::{
            Collection, Context, Hook, Parser, Plugin, PluginResult, ProjectOutput, Renderer,
            RunProject,
        };

        pub struct Txt;

        impl Parser for Txt {
            fn extensions(&self) -> Vec<String> {
                vec!["txt".into()]
            }
            fn builtins(&self) -> Builtins {
                Builtins::default()
            }
            async fn parse(&self, params: ParseParams, _: &Context) -> PluginResult<ParseResult> {
                Ok(ParseResult {
                    document: lsdocs_plugin_sdk::doctree::Document::new(params.source),
                    ..ParseResult::default()
                })
            }
        }

        impl Renderer for Txt {
            fn formats(&self) -> Vec<String> {
                vec!["txt".into()]
            }
            async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
                Ok(RenderResult {
                    output: b"page".to_vec(),
                    extension: "txt".into(),
                    ..RenderResult::default()
                })
            }
        }

        /// The collection a layout hook writes and [`AssetsTxt`] reads.
        pub const ASSETS: Collection<String> = Collection::new("html-assets");

        /// [`Txt`], rendering the `html-assets` entries as each page.
        pub struct AssetsTxt;

        impl Renderer for AssetsTxt {
            fn formats(&self) -> Vec<String> {
                vec!["txt".into()]
            }
            fn reads(&self) -> Vec<Data> {
                vec![ASSETS.data()]
            }
            async fn render(&self, _: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
                let assets = ctx.entries(&ASSETS)?;
                let list: Vec<&str> = assets.iter().map(|e| e.value.as_str()).collect();
                Ok(RenderResult {
                    output: list.join(",").into_bytes(),
                    extension: "txt".into(),
                    ..RenderResult::default()
                })
            }
        }

        /// Writes `style.css` to `html-assets` before render.
        pub struct Css;

        impl RunProject for Css {
            async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
                out.add(&ASSETS, "style.css".to_owned())
            }
        }

        pub fn txt_assets() -> Plugin {
            Plugin::new("txt", "0").parser(Txt).renderer(AssetsTxt)
        }

        pub fn css() -> Plugin {
            Plugin::new("css", "0").hook(Hook::project("css", Stage::Layout).writes(&ASSETS), Css)
        }

        /// Writes `early.txt` from a layout hook.
        pub struct Early;

        impl RunProject for Early {
            async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
                out.add(
                    &FILES,
                    FileEntry::new("early.txt", FileContent::Bytes(b"early".to_vec())),
                )
            }
        }

        pub fn early() -> Plugin {
            Plugin::new("early", "0")
                .hook(Hook::project("early", Stage::Layout).writes(&FILES), Early)
        }

        /// The pages rendered, which the `files` hook reads.
        const PAGES: Collection<RenderedPage> = Collection::new("pages");
        /// The files the host writes.
        const FILES: Collection<FileEntry> = Collection::new("files");

        /// Writes `path` with the number of pages as its content, plus
        /// `tag`.
        pub struct Files(pub &'static str, pub &'static str);

        impl RunProject for Files {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let pages = ctx.entries(&PAGES)?;
                out.add(
                    &FILES,
                    FileEntry::new(
                        self.0,
                        FileContent::Bytes(format!("{} {}", pages.len(), self.1).into_bytes()),
                    ),
                )
            }
        }

        /// A plugin `name` writing [`Files`]`(path, tag)` after rendering,
        /// as the hook `files`.
        pub fn files(name: &str, path: &'static str, tag: &'static str) -> Plugin {
            Plugin::new(name, "0").hook(
                Hook::project("files", Stage::Index)
                    .reads(&PAGES)
                    .writes(&FILES),
                Files(path, tag),
            )
        }

        pub fn txt() -> Plugin {
            Plugin::new("txt", "0").parser(Txt).renderer(Txt)
        }

        /// [`Txt`]'s parser alone, with no renderer.
        pub fn txt_parser() -> Plugin {
            Plugin::new("txt", "0").parser(Txt)
        }

        /// A `.txt` parser reporting one warning per document.
        pub struct Warn;

        impl Parser for Warn {
            fn extensions(&self) -> Vec<String> {
                vec!["txt".into()]
            }
            fn builtins(&self) -> Builtins {
                Builtins::default()
            }
            async fn parse(&self, params: ParseParams, _: &Context) -> PluginResult<ParseResult> {
                Ok(ParseResult {
                    document: lsdocs_plugin_sdk::doctree::Document::new(params.source),
                    diagnostics: vec![lsdocs_plugin_sdk::protocol::Diagnostic {
                        severity: lsdocs_plugin_sdk::protocol::Severity::Warning,
                        message: "parsed".into(),
                        ..Default::default()
                    }],
                    ..ParseResult::default()
                })
            }
        }

        /// [`Warn`] with [`Txt`]'s renderer.
        pub fn warn() -> Plugin {
            Plugin::new("txt", "0").parser(Warn).renderer(Txt)
        }

        /// Writes `inside` under the output prefix and `outside` next to
        /// it, after rendering.
        pub struct Versioned(pub Option<&'static str>, pub Option<&'static str>);

        impl RunProject for Versioned {
            async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
                if let Some(path) = self.0 {
                    out.add(
                        &FILES,
                        FileEntry::new(path, FileContent::Bytes(b"in".to_vec())),
                    )?;
                }
                if let Some(path) = self.1 {
                    out.add(
                        &FILES,
                        FileEntry::outside(path, FileContent::Bytes(b"out".to_vec())),
                    )?;
                }
                Ok(())
            }
        }

        /// A plugin `name` writing [`Versioned`]`(inside, outside)`, with
        /// the project's version as its output prefix when `prefix`.
        pub fn versioned(
            name: &str,
            inside: Option<&'static str>,
            outside: Option<&'static str>,
            prefix: bool,
        ) -> Plugin {
            let plugin = Plugin::new(name, "0").hook(
                Hook::project("files", Stage::Index).writes(&FILES),
                Versioned(inside, outside),
            );
            if prefix {
                plugin.output_prefix(|s| Ok(s.params.project.version.clone()))
            } else {
                plugin
            }
        }
    }

    /// Builds `root`'s `docs/` (made with `a.txt` if missing) as version
    /// `version`, with the given builtins in config order; keeps `out/`.
    async fn build_version(
        root: &Path,
        version: &str,
        builtins: &Builtins,
        names: &[&str],
    ) -> BuildReport {
        std::fs::create_dir_all(root.join("docs")).unwrap();
        if !root.join("docs/a.txt").exists() {
            std::fs::write(root.join("docs/a.txt"), "a").unwrap();
        }
        let config = Config {
            name: None,
            version: Some(version.into()),
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "out".into(),
            versioning: None,
            plugins: names
                .iter()
                .map(|name| lsdocs_config::Plugin {
                    name: (*name).into(),
                    launch: lsdocs_config::Launch::Builtin {
                        name: (*name).into(),
                    },
                    files: Vec::new(),
                    overrides: Vec::new(),
                })
                .collect(),
        };
        build(
            &config,
            root,
            builtins,
            &BuildOptions {
                cache: false,
                ..BuildOptions::default()
            },
        )
        .await
        .unwrap()
    }

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("lsdocs-host-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[tokio::test]
    async fn prefix_moves_every_output() {
        let root = temp_root("prefix-moves");
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("v", || files::versioned("v", Some("extra.txt"), None, true));
        let report = build_version(&root, "2.1", &builtins, &["txt", "v"]).await;
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert!(root.join("out/2.1/a.txt").is_file());
        assert!(root.join("out/2.1/extra.txt").is_file());
        assert!(!root.join("out/a.txt").exists());
        assert!(
            report.written.iter().all(|w| w.starts_with("2.1/")),
            "{:?}",
            report.written
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn outside_entries_go_next_to_the_prefix() {
        let root = temp_root("outside");
        let builtins = Builtins::new().with("txt", files::txt).with("v", || {
            files::versioned("v", None, Some("versions.json"), true)
        });
        let report = build_version(&root, "2.1", &builtins, &["txt", "v"]).await;
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(
            std::fs::read_to_string(root.join("out/versions.json")).unwrap(),
            "out"
        );
        assert!(!root.join("out/2.1/versions.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn outside_without_prefix_is_an_error_diagnostic() {
        let root = temp_root("outside-no-prefix");
        let builtins = Builtins::new().with("txt", files::txt).with("v", || {
            files::versioned("v", None, Some("versions.json"), false)
        });
        let report = build_version(&root, "2.1", &builtins, &["txt", "v"]).await;
        assert!(!root.join("out/versions.json").exists());
        let codes: Vec<_> = report
            .diagnostics
            .iter()
            .map(|d| d.code.as_deref())
            .collect();
        assert_eq!(
            codes,
            [Some("outside-without-prefix")],
            "{:?}",
            report.diagnostics
        );
        assert_eq!(report.diagnostics[0].severity, Severity::Error);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn building_another_prefix_keeps_the_first() {
        let root = temp_root("keeps-first");
        let with_extra = Builtins::new()
            .with("txt", files::txt)
            .with("v", || files::versioned("v", Some("extra.txt"), None, true));
        let without = Builtins::new()
            .with("txt", files::txt)
            .with("v", || files::versioned("v", None, None, true));
        build_version(&root, "2.1", &with_extra, &["txt", "v"]).await;
        build_version(&root, "2.0", &with_extra, &["txt", "v"]).await;
        assert!(root.join("out/2.1/extra.txt").is_file());
        assert!(root.join("out/2.0/extra.txt").is_file());
        build_version(&root, "2.1", &without, &["txt", "v"]).await;
        assert!(!root.join("out/2.1/extra.txt").exists());
        assert!(root.join("out/2.1/a.txt").is_file());
        assert!(root.join("out/2.0/extra.txt").is_file());
        assert!(root.join("out/2.0/a.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn outside_clash_is_reported() {
        let root = temp_root("outside-clash");
        let builtins = Builtins::new().with("txt", files::txt).with("v", || {
            files::versioned("v", Some("extra.txt"), Some("2.1/extra.txt"), true)
        });
        let report = build_version(&root, "2.1", &builtins, &["txt", "v"]).await;
        let codes: Vec<_> = report
            .diagnostics
            .iter()
            .map(|d| d.code.as_deref())
            .collect();
        assert_eq!(
            codes,
            [Some("output-path-clash")],
            "{:?}",
            report.diagnostics
        );
        assert!(
            report.diagnostics[0].message.contains("`2.1/extra.txt`"),
            "{}",
            report.diagnostics[0].message
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Builds `docs/a.txt` with the given builtins, in config order.
    async fn build_txt(
        tag: &str,
        builtins: Builtins,
        names: &[&str],
    ) -> (std::path::PathBuf, BuildReport) {
        let root = std::env::temp_dir().join(format!("lsdocs-host-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.txt"), "a").unwrap();
        let config = Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "out".into(),
            versioning: None,
            plugins: names
                .iter()
                .map(|name| lsdocs_config::Plugin {
                    name: (*name).into(),
                    launch: lsdocs_config::Launch::Builtin {
                        name: (*name).into(),
                    },
                    files: Vec::new(),
                    overrides: Vec::new(),
                })
                .collect(),
        };
        let report = build(
            &config,
            &root,
            &builtins,
            &BuildOptions {
                cache: false,
                ..BuildOptions::default()
            },
        )
        .await
        .unwrap();
        (root, report)
    }

    #[tokio::test]
    async fn output_files_from_a_plugin_that_does_not_render() {
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("inv", || files::files("inv", "objects.inv", "inv"));
        let (root, report) = build_txt("output-files", builtins, &["txt", "inv"]).await;
        let written = std::fs::read_to_string(root.join("out/objects.inv")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(written, "1 inv");
    }

    #[tokio::test]
    async fn files_path_clash_names_both_writers() {
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("one", || files::files("one", "sitemap.xml", "one"))
            .with("two", || files::files("two", "sitemap.xml", "two"));
        let (root, report) = build_txt("output-clash", builtins, &["txt", "one", "two"]).await;
        let written = std::fs::read_to_string(root.join("out/sitemap.xml")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(written, "1 one");
        let errors: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(errors.len(), 1, "{:?}", report.diagnostics);
        assert_eq!(
            errors[0].message,
            "`sitemap.xml` is written by both `one` and `two`"
        );
        assert_eq!(errors[0].code.as_deref(), Some("output-path-clash"));
    }

    #[tokio::test]
    async fn a_files_entry_on_a_page_path_is_a_clash() {
        // The renderer's pages are placed first: a `files` entry on a
        // page's path is the one refused.
        let builtins = Builtins::new()
            .with("one", || files::files("one", "a.txt", "one"))
            .with("txt", files::txt);
        let (root, report) = build_txt("renderer-first", builtins, &["one", "txt"]).await;
        let written = std::fs::read_to_string(root.join("out/a.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(written, "page");
        let errors: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(errors.len(), 1, "{:?}", report.diagnostics);
        assert!(errors[0].message.contains("`one`"), "{}", errors[0].message);
        assert!(errors[0].message.contains("page"), "{}", errors[0].message);
    }

    #[tokio::test]
    async fn files_from_a_decorate_hook_are_written() {
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("early", files::early);
        let (root, report) = build_txt("early-files", builtins, &["txt", "early"]).await;
        let written = std::fs::read_to_string(root.join("out/early.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(written, "early");
    }

    #[tokio::test]
    async fn renderer_reads_a_collection() {
        let builtins = Builtins::new()
            .with("txt", files::txt_assets)
            .with("css", files::css);
        let (root, report) = build_txt("render-reads", builtins, &["txt", "css"]).await;
        let written = std::fs::read_to_string(root.join("out/a.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(written, "style.css");
    }

    /// A Python interpreter: `LSDOCS_PYTHON`, else `python3` or `python`.
    fn python() -> Option<String> {
        std::env::var("LSDOCS_PYTHON")
            .into_iter()
            .chain(["python3".to_owned(), "python".to_owned()])
            .find(|p| {
                std::process::Command::new(p)
                    .arg("--version")
                    .output()
                    .is_ok_and(|o| o.status.success())
            })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_old_stage_name_fails_start() {
        let Some(python) = python() else {
            eprintln!("skipped: no Python found");
            return;
        };
        let root =
            std::env::temp_dir().join(format!("lsdocs-host-{}-old-stage", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/hook_plugin.py");
        let config = Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "out".into(),
            versioning: None,
            plugins: vec![lsdocs_config::Plugin {
                name: "old".into(),
                launch: lsdocs_config::Launch::External {
                    command: lsdocs_config::Command {
                        program: python,
                        args: vec![
                            script.to_string_lossy().into_owned(),
                            "old".into(),
                            "old-stage".into(),
                        ],
                    },
                    transport: lsdocs_config::Transport::Stdio,
                },
                files: Vec::new(),
                overrides: Vec::new(),
            }],
        };
        let started = Session::start(
            config,
            &root,
            &Builtins::new(),
            &BuildOptions {
                cache: false,
                ..BuildOptions::default()
            },
        )
        .await;
        let _ = std::fs::remove_dir_all(&root);
        // Started is wrong too: the empty message fails the assertion.
        let error = started.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("structure"), "{error}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_failed_hook_leaves_remote_plugins_usable() {
        // `slow` (a child process) has requests in flight when `fail`
        // fails the build: they are dropped (and cancelled), and the late
        // answers it still sends must not be taken for the next build's.
        let Some(python) = python() else {
            eprintln!("skipped: no Python found");
            return;
        };
        let root = std::env::temp_dir().join(format!("lsdocs-host-{}-abort", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        for name in ["a", "b", "c"] {
            std::fs::write(root.join(format!("docs/{name}.txt")), name).unwrap();
        }
        let marker = root.join("fail-once");
        std::fs::write(&marker, "").unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/hook_plugin.py");
        let external = |name: &str, args: &[&str]| lsdocs_config::Plugin {
            name: name.into(),
            launch: lsdocs_config::Launch::External {
                command: lsdocs_config::Command {
                    program: python.clone(),
                    args: std::iter::once(script.to_string_lossy().into_owned())
                        .chain(args.iter().map(|a| (*a).to_owned()))
                        .collect(),
                },
                transport: lsdocs_config::Transport::Stdio,
            },
            files: Vec::new(),
            overrides: Vec::new(),
        };
        let config = Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "out".into(),
            versioning: None,
            plugins: vec![
                lsdocs_config::Plugin {
                    name: "txt".into(),
                    launch: lsdocs_config::Launch::Builtin { name: "txt".into() },
                    files: Vec::new(),
                    overrides: Vec::new(),
                },
                external("slow", &["slow", "slow"]),
                external("fail", &["fail", "fail", &marker.to_string_lossy()]),
            ],
        };
        let builtins = Builtins::new().with("txt", files::txt);
        let limit = std::time::Duration::from_secs(20);
        let mut session = Session::start(
            config,
            &root,
            &builtins,
            &BuildOptions {
                cache: false,
                ..BuildOptions::default()
            },
        )
        .await
        .unwrap();

        let first = tokio::time::timeout(limit, session.build()).await.unwrap();
        let error = first.unwrap_err().to_string();
        assert!(error.contains("boom"), "{error}");

        let report = tokio::time::timeout(limit, session.build())
            .await
            .unwrap()
            .unwrap();
        let mut seen = Vec::new();
        for d in &report.diagnostics {
            let (hook, source) = d.message.split_once(' ').unwrap();
            // An answer meant for another request would name another
            // document than the one it was taken for.
            assert_eq!(d.source.as_deref(), Some(source), "{d:?}");
            seen.push(format!("{hook} {source}"));
        }
        assert_eq!(
            seen,
            [
                "slow a.txt",
                "slow b.txt",
                "slow c.txt",
                "fail a.txt",
                "fail b.txt",
                "fail c.txt"
            ]
        );
        tokio::time::timeout(limit, session.stop()).await.unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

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

    /// A config building `docs/` into `out/` with the given builtins.
    fn config_of(names: &[&str]) -> Config {
        Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "out".into(),
            versioning: None,
            plugins: names
                .iter()
                .map(|name| lsdocs_config::Plugin {
                    name: (*name).into(),
                    launch: lsdocs_config::Launch::Builtin {
                        name: (*name).into(),
                    },
                    files: Vec::new(),
                    overrides: Vec::new(),
                })
                .collect(),
        }
    }

    /// `temp_root(tag)` with `docs/a.txt` and `docs/b.txt`.
    fn txt_project(tag: &str) -> std::path::PathBuf {
        let root = temp_root(tag);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.txt"), "a").unwrap();
        std::fs::write(root.join("docs/b.txt"), "b").unwrap();
        root
    }

    const NO_OUTPUT: BuildOptions = BuildOptions {
        cache: false,
        output: false,
    };

    #[tokio::test]
    async fn no_output_writes_nothing() {
        let root = txt_project("no-output");
        let builtins = Builtins::new().with("txt", files::txt);
        let report = build(&config_of(&["txt"]), &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        assert!(report.written.is_empty(), "{:?}", report.written);
        assert!(report.changed.is_empty(), "{:?}", report.changed);
        assert!(!root.join("out").exists());
        assert_eq!(report.documents, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn no_output_needs_no_renderer() {
        let root = txt_project("no-renderer");
        let builtins = Builtins::new().with("txt", files::txt_parser);
        let config = config_of(&["txt"]);
        build(&config, &root, &builtins, &NO_OUTPUT).await.unwrap();
        let full = BuildOptions {
            cache: false,
            ..BuildOptions::default()
        };
        let error = build(&config, &root, &builtins, &full).await.unwrap_err();
        assert!(matches!(error, HostError::NoRenderer), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parser_diagnostics_are_the_parse_stage_ones() {
        let root = txt_project("parser-diagnostics");
        std::fs::remove_file(root.join("docs/b.txt")).unwrap();
        std::fs::write(root.join("docs/bad.txt"), [0xff, 0xfe]).unwrap();
        let builtins = Builtins::new()
            .with("txt", || files::warn().cacheable())
            .with("v", || {
                files::versioned("v", None, Some("versions.json"), false)
            });
        let config = config_of(&["txt", "v"]);
        let mut session = Session::start(config, &root, &builtins, &BuildOptions::default())
            .await
            .unwrap();
        for _ in 0..2 {
            let report = session.build().await.unwrap();
            let messages: Vec<_> = report
                .parser_diagnostics()
                .iter()
                .map(|d| (d.source.as_deref(), d.message.as_str()))
                .collect();
            assert_eq!(
                messages,
                [
                    (Some("a.txt"), "parsed"),
                    (Some("bad.txt"), "file is not valid UTF-8")
                ]
            );
            assert_eq!(report.diagnostics.len(), 3, "{:?}", report.diagnostics);
        }
        assert!(session.cache.as_ref().unwrap().hits() > 0);
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn overlays_replace_disk_text() {
        let root = txt_project("overlays");
        let builtins = Builtins::new().with("txt", files::txt);
        let config = config_of(&["txt"]);
        let mut session = Session::start(config, &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        let overlays = session.overlays();
        overlays.set("a.txt", "edited".into());
        let report = session.build().await.unwrap();
        assert_eq!(report.source_text("a.txt"), Some("edited"));
        assert_eq!(report.source_text("b.txt"), Some("b"));
        overlays.remove("a.txt");
        let report = session.build().await.unwrap();
        assert_eq!(report.source_text("a.txt"), Some("a"));
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Results of overlay text stay in memory: one entry per keystroke on
    /// disk would pile up, and builds without output never prune.
    #[tokio::test]
    async fn overlay_results_stay_off_disk() {
        let root = txt_project("overlay-cache");
        let builtins = Builtins::new().with("txt", || files::txt().cacheable());
        let config = config_of(&["txt"]);
        let cached = BuildOptions {
            cache: true,
            output: false,
        };
        let mut session = Session::start(config, &root, &builtins, &cached)
            .await
            .unwrap();
        session.build().await.unwrap();
        let entries = || walk_count(&root.join(CACHE_DIR));
        let before = entries();
        assert!(before > 0);
        session.overlays().set("a.txt", "edited".into());
        session.build().await.unwrap();
        assert_eq!(entries(), before);
        // ... yet reused from memory.
        let report = session.build().await.unwrap();
        assert!(report.cached > 0);
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Without the build cache, what plugins kept in their stashes is not
    /// reused either, and stays for builds with it.
    #[tokio::test]
    async fn stash_without_the_cache_is_its_own() {
        let root = txt_project("stash-no-cache");
        let builtins = Builtins::new().with("txt", files::txt);
        let start = async |options: &BuildOptions| {
            Session::start(config_of(&["txt"]), &root, &builtins, options)
                .await
                .unwrap()
        };
        let stash = |s: &Session| s.plugins.clients()[0].stash().to_path_buf();

        let session = start(&BuildOptions::default()).await;
        let kept = stash(&session);
        assert!(kept.starts_with(std::path::absolute(root.join(CACHE_DIR)).unwrap()));
        std::fs::write(kept.join("kept"), "").unwrap();
        session.stop().await;

        let mut session = start(&NO_OUTPUT).await;
        let own = stash(&session);
        assert_eq!(walk_count(&own), 0);
        std::fs::write(own.join("made"), "").unwrap();
        // The plugins start again for a new file: still this session's.
        std::fs::write(root.join("docs/new.txt"), "New").unwrap();
        session.build().await.unwrap();
        assert_eq!(stash(&session), own);
        assert!(own.join("made").exists());
        session.stop().await;
        assert!(!own.exists());

        let session = start(&BuildOptions::default()).await;
        assert_eq!(stash(&session), kept);
        assert!(kept.join("kept").exists() && !kept.join("made").exists());
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn memory_cache_stays_bounded() {
        let root = txt_project("memory-cache");
        let builtins = Builtins::new().with("txt", || files::txt().cacheable());
        let cached = BuildOptions {
            cache: true,
            output: false,
        };
        let mut session = Session::start(config_of(&["txt"]), &root, &builtins, &cached)
            .await
            .unwrap();
        let memory = |s: &Session| s.cache.as_ref().map_or(0, |c| c.memory_len());
        session.overlays().set("a.txt", "build 0".into());
        session.build().await.unwrap();
        let one = memory(&session);
        // Typing: each parse of new text is remembered...
        let parser = session.parser();
        for i in 0..20 {
            parser.parse("a.txt", &format!("typed {i}")).await.unwrap();
        }
        assert!(memory(&session) <= one + 1, "{} entries", memory(&session));
        // ... and each build of new editor text.
        for i in 1..6 {
            session.overlays().set("a.txt", format!("build {i}"));
            session.build().await.unwrap();
        }
        assert_eq!(memory(&session), one);
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parser_matches_the_build() {
        let root = txt_project("document-parser");
        let builtins = Builtins::new().with("txt", files::warn);
        let config = config_of(&["txt"]);
        let mut session = Session::start(config, &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        let report = session.build().await.unwrap();
        let built: Vec<_> = report
            .parser_diagnostics()
            .iter()
            .filter(|d| d.source.as_deref() == Some("a.txt"))
            .cloned()
            .collect();
        assert!(!built.is_empty());
        let parser = session.parser();
        assert!(parser.handles("a.txt"));
        let result = parser.parse("a.txt", "a").await.unwrap().unwrap();
        assert_eq!(result.diagnostics, built);
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn parser_declines_unknown_files() {
        let root = txt_project("document-parser-unknown");
        let builtins = Builtins::new().with("txt", files::txt);
        let session = Session::start(config_of(&["txt"]), &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        let parser = session.parser();
        assert!(!parser.handles("x.unknown"));
        assert!(parser.parse("x.unknown", "").await.unwrap().is_none());
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `.txt` parser whose one diagnostic says how many files its
    /// `initialize` listed.
    struct Counting;

    impl lsdocs_plugin_sdk::Parser for Counting {
        fn extensions(&self) -> Vec<String> {
            vec!["txt".into()]
        }
        fn builtins(&self) -> lsdocs_plugin_sdk::protocol::Builtins {
            lsdocs_plugin_sdk::protocol::Builtins::default()
        }
        async fn parse(
            &self,
            params: lsdocs_plugin_sdk::protocol::ParseParams,
            ctx: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<lsdocs_plugin_sdk::protocol::ParseResult> {
            Ok(lsdocs_plugin_sdk::protocol::ParseResult {
                document: lsdocs_plugin_sdk::doctree::Document::new(params.source),
                diagnostics: vec![Diagnostic {
                    message: format!("files: {}", ctx.project().files.len()),
                    ..Diagnostic::default()
                }],
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn parser_follows_restarted_plugins() {
        let root = txt_project("document-parser-restart");
        let builtins = Builtins::new().with("txt", || {
            lsdocs_plugin_sdk::Plugin::new("txt", "0").parser(Counting)
        });
        let mut session = Session::start(config_of(&["txt"]), &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        let parser = session.parser();
        let message = |r: Option<ParseResult>| r.map(|r| r.diagnostics[0].message.clone());
        assert_eq!(
            message(parser.parse("a.txt", "1").await.unwrap()).as_deref(),
            Some("files: 2")
        );
        // A new file: the build restarts the plugins.
        std::fs::write(root.join("docs/c.txt"), "c").unwrap();
        session.build().await.unwrap();
        assert_eq!(
            message(parser.parse("a.txt", "2").await.unwrap()).as_deref(),
            Some("files: 3")
        );
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The build's project hook waits for this; the test releases it.
    static GATE: std::sync::LazyLock<(tokio::sync::Notify, tokio::sync::Notify)> =
        std::sync::LazyLock::new(Default::default);

    struct Gate;

    impl lsdocs_plugin_sdk::RunProject for Gate {
        async fn run(
            &self,
            _: &mut lsdocs_plugin_sdk::ProjectOutput,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<()> {
            GATE.0.notify_one();
            GATE.1.notified().await;
            Ok(())
        }
    }

    fn gate() -> lsdocs_plugin_sdk::Plugin {
        lsdocs_plugin_sdk::Plugin::new("gate", "0").hook(
            lsdocs_plugin_sdk::Hook::project("gate", lsdocs_plugin_sdk::protocol::Stage::Draft),
            Gate,
        )
    }

    #[tokio::test]
    async fn parser_runs_during_a_build() {
        let root = txt_project("document-parser-during");
        let builtins = Builtins::new().with("txt", files::warn).with("gate", gate);
        let mut session = Session::start(config_of(&["txt", "gate"]), &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        let parser = session.parser();
        let build = tokio::spawn(async move {
            let report = session.build().await;
            (session, report)
        });
        GATE.0.notified().await;
        // The build is held in its hook: a parse still answers.
        let parsed = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            parser.parse("a.txt", "x"),
        )
        .await;
        assert!(parsed.is_ok(), "parse waited for the build");
        let parsed = parsed.unwrap().unwrap();
        assert!(parsed.is_some());
        GATE.1.notify_one();
        let (session, report) = build.await.unwrap();
        report.unwrap();
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    struct Clear;

    impl lsdocs_plugin_sdk::RewriteDocument for Clear {
        async fn run(
            &self,
            doc: &mut lsdocs_plugin_sdk::doctree::Document,
            _: &mut lsdocs_plugin_sdk::DocumentOutput<lsdocs_plugin_sdk::Rewrite>,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<()> {
            doc.metadata.insert("hooked".into(), true.into());
            Ok(())
        }
    }

    fn clear() -> lsdocs_plugin_sdk::Plugin {
        lsdocs_plugin_sdk::Plugin::new("clear", "0").hook(
            lsdocs_plugin_sdk::Hook::document("clear", lsdocs_plugin_sdk::protocol::Stage::Draft)
                .writes_metadata(&["hooked"])
                .writes_all_nodes(),
            Clear,
        )
    }

    #[tokio::test]
    async fn trees_after_hooks() {
        let root = txt_project("trees");
        let builtins = Builtins::new().with("txt", files::txt).with("clear", clear);
        let mut session =
            Session::start(config_of(&["txt", "clear"]), &root, &builtins, &NO_OUTPUT)
                .await
                .unwrap();
        let parsed = session.parser().parse("a.txt", "a").await.unwrap().unwrap();
        assert!(!parsed.document.metadata.contains_key("hooked"));
        let report = session.build().await.unwrap();
        let sources: Vec<_> = report.trees.iter().map(|d| d.source.as_str()).collect();
        assert_eq!(sources, ["a.txt", "b.txt"]);
        assert!(
            report
                .trees
                .iter()
                .all(|d| d.metadata.get("hooked") == Some(&true.into())),
            "{:?}",
            report.trees
        );
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Appends two sections titled "New", one with the id `written`.
    struct AddSections;

    impl lsdocs_plugin_sdk::RewriteDocument for AddSections {
        async fn run(
            &self,
            doc: &mut lsdocs_plugin_sdk::doctree::Document,
            _: &mut lsdocs_plugin_sdk::DocumentOutput<lsdocs_plugin_sdk::Rewrite>,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<()> {
            use lsdocs_plugin_sdk::doctree::{Heading, Node, Section, text};
            for id in [None, Some("written".to_owned())] {
                doc.children.push(Node::Section(Section {
                    id,
                    children: vec![Node::Heading(Heading {
                        level: 1,
                        children: vec![text("New")],
                        ..Heading::default()
                    })],
                    ..Section::default()
                }));
            }
            Ok(())
        }
    }

    /// Two hooks adding sections: one writing every node kind, one
    /// sections by name.
    fn adds_sections() -> lsdocs_plugin_sdk::Plugin {
        use lsdocs_plugin_sdk::{Hook, Kind, protocol::Stage};
        lsdocs_plugin_sdk::Plugin::new("adds", "0")
            .hook(
                Hook::document("all", Stage::Draft).writes_all_nodes(),
                AddSections,
            )
            .hook(
                Hook::document("named", Stage::Edit).writes_nodes([Kind::Section]),
                AddSections,
            )
    }

    #[tokio::test]
    async fn sections_hooks_add_get_ids() {
        use lsdocs_plugin_sdk::doctree::Node;
        let root = txt_project("hook-ids");
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("adds", adds_sections);
        let mut session = Session::start(config_of(&["txt", "adds"]), &root, &builtins, &NO_OUTPUT)
            .await
            .unwrap();
        let report = session.build().await.unwrap();
        for tree in &report.trees {
            let ids: Vec<_> = tree
                .children
                .iter()
                .filter_map(|n| match n {
                    Node::Section(s) => s.id.as_deref(),
                    _ => None,
                })
                .collect();
            assert_eq!(ids, ["new", "written", "new-1", "written"]);
            // The second hook's `written` is a duplicate, reported once.
            let found: Vec<_> = report
                .diagnostics
                .iter()
                .filter(|d| d.source.as_deref() == Some(tree.source.as_str()))
                .map(|d| (d.code.as_deref(), d.message.as_str()))
                .collect();
            assert_eq!(
                found,
                [(
                    Some("duplicate-id"),
                    "id `written` is used more than once in this document"
                )]
            );
        }
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    fn declares() -> lsdocs_plugin_sdk::Plugin {
        use lsdocs_plugin_sdk::protocol::{Defines, Definition, DirectiveSyntax};
        lsdocs_plugin_sdk::Plugin::new("declares", "0").defines(|_| Defines {
            directives: vec![Definition {
                syntax: DirectiveSyntax {
                    name: "aside".into(),
                    description: Some("A side note.".into()),
                    ..DirectiveSyntax::default()
                },
                is_override: false,
            }],
            ..Defines::default()
        })
    }

    #[tokio::test]
    async fn syntax_snapshot_has_declarations() {
        let root = txt_project("syntax-snapshot");
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("declares", declares);
        let session = Session::start(
            config_of(&["txt", "declares"]),
            &root,
            &builtins,
            &NO_OUTPUT,
        )
        .await
        .unwrap();
        let syntax = session.syntax();
        let aside = syntax.directive("aside");
        assert!(aside.is_some(), "{syntax:?}");
        assert_eq!(aside.unwrap().description.as_deref(), Some("A side note."));
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A `.txt` parser building in a `note` directive.
    struct Noting;

    impl lsdocs_plugin_sdk::Parser for Noting {
        fn extensions(&self) -> Vec<String> {
            vec!["txt".into()]
        }
        fn builtins(&self) -> lsdocs_plugin_sdk::protocol::Builtins {
            lsdocs_plugin_sdk::protocol::Builtins {
                directives: vec![lsdocs_plugin_sdk::protocol::DirectiveSyntax {
                    name: "note".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }
        }
        async fn parse(
            &self,
            params: lsdocs_plugin_sdk::protocol::ParseParams,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<lsdocs_plugin_sdk::protocol::ParseResult> {
            Ok(lsdocs_plugin_sdk::protocol::ParseResult {
                document: lsdocs_plugin_sdk::doctree::Document::new(params.source),
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn syntax_snapshot_has_parser_builtins() {
        let root = txt_project("syntax-builtins");
        let builtins = Builtins::new()
            .with("txt", || {
                lsdocs_plugin_sdk::Plugin::new("txt", "0").parser(Noting)
            })
            .with("declares", declares);
        let session = Session::start(
            config_of(&["txt", "declares"]),
            &root,
            &builtins,
            &NO_OUTPUT,
        )
        .await
        .unwrap();
        let syntax = session.syntax();
        let names: Vec<_> = syntax.directives.iter().map(|d| d.name.as_str()).collect();
        assert!(
            names.contains(&"note") && names.contains(&"aside"),
            "{names:?}"
        );
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Keys marked volatile (a hook's result on an overlaid document, a
    /// project hook's while any overlay is set) stay in memory too.
    #[test]
    fn volatile_keys_stay_off_disk() {
        let root = temp_root("volatile-keys");
        let _ = std::fs::remove_dir_all(&root);
        let cache = cache::Cache::new(
            root.join(CACHE_DIR),
            &lsdocs_plugin_sdk::protocol::InitializeParams::default(),
        );
        cache.set_volatile(["a.txt".to_owned()].into());
        assert!(cache.is_volatile(Some("a.txt")));
        assert!(!cache.is_volatile(Some("b.txt")));
        assert!(cache.is_volatile(None));
        cache.mark_volatile("k1");
        cache.put("k1", &1u8, &[]);
        assert_eq!(walk_count(&root.join(CACHE_DIR)), 0);
        assert_eq!(cache.get::<u8>("k1"), Some(1));
        cache.put("k2", &2u8, &[]);
        assert_eq!(walk_count(&root.join(CACHE_DIR)), 1);
        // A new build forgets which keys were volatile.
        cache.begin_build();
        cache.put("k1", &1u8, &[]);
        assert_eq!(walk_count(&root.join(CACHE_DIR)), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn walk_count(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir).map_or(0, |entries| {
            entries
                .map(|e| e.unwrap())
                .map(|e| {
                    if e.file_type().unwrap().is_dir() {
                        walk_count(&e.path())
                    } else {
                        1
                    }
                })
                .sum()
        })
    }

    #[tokio::test]
    async fn lint_run_keeps_render_cache() {
        let root = txt_project("keeps-render-cache");
        let builtins = Builtins::new().with("txt", || files::txt().cacheable());
        let config = config_of(&["txt"]);
        let full = BuildOptions::default();
        let report = build(&config, &root, &builtins, &full).await.unwrap();
        assert_eq!(report.cached, 0);
        let report = build(&config, &root, &builtins, &full).await.unwrap();
        let cached = report.cached;
        assert_eq!(cached, 4, "two parses and two renders");
        let lint = BuildOptions {
            output: false,
            ..BuildOptions::default()
        };
        build(&config, &root, &builtins, &lint).await.unwrap();
        let report = build(&config, &root, &builtins, &full).await.unwrap();
        assert_eq!(report.cached, cached);
        let _ = std::fs::remove_dir_all(&root);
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
            ..Default::default()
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

    /// Adds what is in other files to every document: a reference and a
    /// second use of an id from [`brought_file`], and a problem
    /// in `notes.ini`; and reports problems whose places name no file.
    struct Brings;

    /// The absolute path of a file outside the source directory.
    fn brought_file() -> String {
        let file = std::env::temp_dir().join(format!("lsdocs-host-{}-code.h", std::process::id()));
        file.to_string_lossy().replace('\\', "/")
    }

    impl lsdocs_plugin_sdk::RewriteDocument for Brings {
        async fn run(
            &self,
            doc: &mut Document,
            out: &mut lsdocs_plugin_sdk::DocumentOutput<lsdocs_plugin_sdk::Rewrite>,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<()> {
            use lsdocs_plugin_sdk::doctree::{Anchor, Node, PendingReference, Span};
            let ini = doc.add_source("notes.ini");
            let file = doc.add_source(&brought_file());
            doc.children = vec![
                Node::PendingReference(PendingReference {
                    span: Some(Span::new(2, 4).in_source(file)),
                    domain: "x".into(),
                    role: "y".into(),
                    target: "gone".into(),
                    ..PendingReference::default()
                }),
                Node::Anchor(Anchor {
                    id: "twice".into(),
                    ..Anchor::default()
                }),
                Node::Anchor(Anchor {
                    span: Some(Span::new(5, 6).in_source(file)),
                    id: "twice".into(),
                }),
            ];
            let edit = |span| lsdocs_plugin_sdk::protocol::Fix {
                message: "fix".into(),
                edits: vec![lsdocs_plugin_sdk::protocol::TextEdit {
                    span,
                    text: String::new(),
                }],
                safe: true,
            };
            out.diagnostic(Diagnostic {
                message: "in notes".into(),
                span: Some(Span::new(2, 3).in_source(ini)),
                fixes: vec![edit(Span::new(2, 3)), edit(Span::new(2, 3).in_source(ini))],
                ..Diagnostic::default()
            });
            out.diagnostic(Diagnostic {
                message: format!("nowhere in {}", doc.source),
                span: Some(Span::new(2, 3).in_source(7)),
                fixes: vec![edit(Span::new(2, 3))],
                ..Diagnostic::default()
            });
            Ok(())
        }
    }

    impl lsdocs_plugin_sdk::RunProject for Brings {
        async fn run(
            &self,
            out: &mut lsdocs_plugin_sdk::ProjectOutput,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<()> {
            use lsdocs_plugin_sdk::doctree::Span;
            out.diagnostic(Diagnostic {
                message: "of the project".into(),
                source: Some("a.txt".into()),
                span: Some(Span::new(0, 1).in_source(0)),
                ..Diagnostic::default()
            });
            Ok(())
        }
    }

    /// Reports a problem in the first other file of every document, which
    /// it leaves as it is.
    impl lsdocs_plugin_sdk::InspectDocument for Brings {
        async fn run(
            &self,
            doc: &Document,
            out: &mut lsdocs_plugin_sdk::DocumentOutput,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<()> {
            assert_eq!(doc.sources[0], "notes.ini");
            out.diagnostic(Diagnostic {
                message: "seen in notes".into(),
                span: Some(lsdocs_plugin_sdk::doctree::Span::new(0, 1).in_source(0)),
                ..Diagnostic::default()
            });
            Ok(())
        }
    }

    /// Problems with what a plugin brought in from another file are in that
    /// file, and one that several documents show is reported once.
    #[tokio::test]
    async fn problems_are_in_the_files_nodes_come_from() {
        use lsdocs_plugin_sdk::{Hook, Plugin, protocol::Stage};
        let root = txt_project("brought");
        std::fs::write(root.join("docs/notes.ini"), "a\nb\n").unwrap();
        let file = brought_file();
        std::fs::write(&file, "x\nyz\nw\n").unwrap();
        let builtins = Builtins::new().with("txt", files::txt).with("v", || {
            Plugin::new("v", "0")
                .cacheable()
                .hook(
                    Hook::document("bring", Stage::Draft).writes_all_nodes(),
                    Brings,
                )
                .hook(
                    Hook::document("look", Stage::Layout)
                        .reads_nodes([lsdocs_plugin_sdk::Kind::Anchor]),
                    Brings,
                )
                .hook(Hook::project("all", Stage::Index), Brings)
        });
        let config = config_of(&["txt", "v"]);
        let mut session = Session::start(config, &root, &builtins, &BuildOptions::default())
            .await
            .unwrap();
        // The second build reuses the first one's results.
        for _ in 0..2 {
            let report = session.build().await.unwrap();
            let mut found: Vec<(String, bool)> = report
                .diagnostics
                .iter()
                .enumerate()
                .map(|(i, d)| (report.format_diagnostic(d), report.is_brought_in(i)))
                .collect();
            found.sort();
            let expected = [
                ("error: a.txt: nowhere in a.txt".to_owned(), false),
                ("error: a.txt: of the project".to_owned(), false),
                ("error: b.txt: nowhere in b.txt".to_owned(), false),
                ("error: notes.ini:1:1: seen in notes".to_owned(), true),
                ("error: notes.ini:2:1: in notes".to_owned(), true),
                // Of each page, which has the id twice.
                (
                    format!(
                        "warning[duplicate-id]: {file}:3:1: id `twice` is used more than once \
                         in `a.txt`"
                    ),
                    true,
                ),
                (
                    format!(
                        "warning[duplicate-id]: {file}:3:1: id `twice` is used more than once \
                         in `b.txt`"
                    ),
                    true,
                ),
                (
                    format!("warning[missing-reference]: {file}:2:1: no target for `x:y` `gone`"),
                    true,
                ),
            ];
            assert_eq!(found, expected);
            for d in &report.diagnostics {
                assert_eq!(d.span.and_then(|s| s.source), None, "{d:?}");
                let fixes = usize::from(d.message == "in notes");
                assert_eq!(d.fixes.len(), fixes, "{d:?}");
            }
        }
        session.stop().await;
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn diagnostics_in_other_files_are_located() {
        let dir = std::env::temp_dir().join(format!("lsdocs-host-locate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.py");
        std::fs::write(&file, "a\nbc  \n").unwrap();
        let source = file.to_string_lossy().into_owned();
        let d = Diagnostic {
            severity: Severity::Info,
            message: "trailing whitespace".into(),
            source: Some(source.clone()),
            span: Some(lsdocs_protocol::doctree::Span::new(4, 6)),
            lint: true,
            ..Default::default()
        };
        let shown = BuildReport::default().format_diagnostic(&d);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(shown, format!("info: {source}:2:3: trailing whitespace"));
    }
}
