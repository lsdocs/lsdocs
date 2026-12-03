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
//! Problems with the project's content are returned as diagnostics in the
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
    Diagnostic, ParseParams, ParseResult, ParseTransformEachParams, ProgramInfo, RenderParams,
    RenderTransformAllParams, RenderedPage, Severity, Syntax,
};

mod cache;
mod manifest;
mod normalize;

pub use cache::DIR as CACHE_DIR;
pub use normalize::slug;

pub use lsdocs_runtime::Builtins;
pub use lsdocs_runtime::config_dir;
use lsdocs_runtime::{PluginError, Plugins, discover, initialize_params};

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
    /// Reuse parse and render results from earlier builds, kept in
    /// [`CACHE_DIR`] at the project root. On by default.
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

    /// Whether any diagnostic is a warning.
    pub fn has_warnings(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Warning)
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
        let init = initialize_params(&config, root, files, host_info());
        let plugins = {
            let _phase = Phase::start("start", format_args!("{} plugin(s)", config.plugins.len()));
            Plugins::start(&config, init, root, builtins).await?
        };
        let cache = options
            .cache
            .then(|| Arc::new(cache::Cache::new(cache::dir(root), plugins.init())));
        Ok(Self {
            root: root.to_path_buf(),
            plugins,
            cache,
            earlier: manifest::read(root, &root.join(&config.output_dir)),
            outputs: HashMap::new(),
            dependencies: std::collections::BTreeSet::new(),
            config,
        })
    }

    /// Builds the project, restarting the plugins first if the set of source
    /// files changed since they started, and otherwise restarting any whose
    /// process exited.
    pub async fn build(&mut self) -> Result<BuildReport, HostError> {
        let files = discover(&self.root.join(&self.config.source_dir))?;
        if files != self.plugins.init().project.files {
            tracing::info!("source files added or removed; restarting plugins");
            let init = initialize_params(&self.config, &self.root, files, host_info());
            let _phase = Phase::start(
                "start",
                format_args!("{} plugin(s)", self.config.plugins.len()),
            );
            self.plugins.restart(init).await?;
        } else {
            // A plugin that exited (during the last build, say) is started
            // again; one still dead fails this build.
            self.plugins.revive().await?;
        }
        if let Some(cache) = &self.cache {
            cache.begin_build();
        }
        let mut report = run_pipeline(
            &self.config,
            &self.root,
            &self.plugins.init().project.files,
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
        let notified = self.plugins.take_diagnostics();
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
        self.plugins.config_files()
    }

    /// The configuration the session builds.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Stops every plugin.
    pub async fn stop(self) {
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

async fn run_pipeline(
    config: &Config,
    root: &Path,
    files: &[String],
    set: &Plugins,
    cache: Option<Arc<cache::Cache>>,
    previous: &mut HashMap<String, blake3::Hash>,
    earlier: &[String],
) -> Result<BuildReport, HostError> {
    let plugins = set.clients();
    let mut report = BuildReport::default();
    let source_dir = root.join(&config.source_dir);
    let output_dir = root.join(&config.output_dir);

    // Discover and parse. Files no parser takes are assets.
    let mut to_parse = Vec::new();
    let mut assets = Vec::new();
    for source in files.iter().cloned() {
        let ext = source.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        let parser = plugins.iter().find(|p| {
            p.capabilities()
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
        .filter(|p| p.capabilities().transform.is_some())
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
        tracing::debug!("transform: plugin `{}`", plugin.name());
        let collects = plugin
            .capabilities()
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
                            return Ok::<_, HostError>((source, result));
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
            // Generated documents join the project, after a check that their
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
                            plugin.name(), document.source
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
                        return Ok::<_, HostError>((i, result));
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

    // References no plugin resolved show their text, with a warning (on
    // cached results too: this runs on the documents as they are now).
    for document in &mut documents {
        let missing = normalize::pending_references(document);
        let source = document.source.clone();
        add_diagnostics(&mut report, &source, missing);
    }

    // Render, documents in parallel.
    let mut outputs: Vec<(String, Vec<u8>)> = Vec::new();
    let phase = Phase::start("render", format_args!("{} document(s)", documents.len()));
    if !documents.is_empty() {
        let (renderer, render) = plugins
            .iter()
            .find_map(|p| {
                let render = p.capabilities().render.as_ref()?;
                (!render.formats.is_empty()).then_some((p, render))
            })
            .ok_or(HostError::NoRenderer)?;
        let format = render.formats[0].clone();
        // Every plugin that asked for `render/transform/all`: the renderer
        // first (its files win a clash), then the others in config order.
        let asks_all = |p: &&Arc<lsdocs_runtime::PluginClient>| {
            p.capabilities().render.as_ref().is_some_and(|r| r.all)
        };
        let all_plugins: Vec<_> = std::iter::once(renderer)
            .filter(asks_all)
            .chain(
                plugins
                    .iter()
                    .filter(|p| !Arc::ptr_eq(p, renderer))
                    .filter(asks_all),
            )
            .collect();
        let wants_all = !all_plugins.is_empty();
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
                    let metadata = if wants_all {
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
                        return Ok::<_, HostError>((source, metadata, result));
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
                data: if wants_all { result.data } else { Value::Null },
            });
            report.documents += 1;
        }
        for plugin in all_plugins {
            let result = plugin
                .render_all(RenderTransformAllParams {
                    format: format.clone(),
                    pages: pages.clone(),
                })
                .await?;
            report.diagnostics.extend(result.diagnostics);
            for file in result.files {
                // Taken by a page, an asset, or an earlier plugin's file.
                let taken =
                    outputs.iter().any(|(p, _)| *p == file.path) || assets.contains(&file.path);
                if !is_safe_output_path(&file.path) || taken {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "plugin `{}` returned an output file with an invalid or taken path `{}`",
                            plugin.name(),
                            file.path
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

/// Notes the files a result depends on (relative to the project `root`).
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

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
            plugins: vec![lsdocs_config::Plugin {
                name: "quiet".into(),
                launch: lsdocs_config::Launch::Builtin {
                    name: "quiet".into(),
                },
                files: Vec::new(),
            }],
        };
        let options = BuildOptions { cache: false };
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
            OutputFile, ParseParams, ParseResult, RenderParams, RenderResult,
            RenderTransformAllParams, RenderTransformAllResult,
        };
        use lsdocs_plugin_sdk::{Context, OutputFiles, Parser, Plugin, PluginResult, Renderer};

        pub struct Txt;

        impl Parser for Txt {
            fn extensions(&self) -> Vec<String> {
                vec!["txt".into()]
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

        /// [`Txt`], also writing `sitemap.xml` ("renderer") after
        /// rendering.
        pub struct TxtSitemap;

        impl Renderer for TxtSitemap {
            const RENDERS_ALL: bool = true;
            fn formats(&self) -> Vec<String> {
                vec!["txt".into()]
            }
            async fn render(
                &self,
                params: RenderParams,
                ctx: &Context,
            ) -> PluginResult<RenderResult> {
                Renderer::render(&Txt, params, ctx).await
            }
            async fn render_all(
                &self,
                _: RenderTransformAllParams,
                _: &Context,
            ) -> PluginResult<RenderTransformAllResult> {
                Ok(RenderTransformAllResult {
                    files: vec![OutputFile {
                        path: "sitemap.xml".into(),
                        output: b"renderer".to_vec(),
                    }],
                    ..RenderTransformAllResult::default()
                })
            }
        }

        pub fn txt_sitemap() -> Plugin {
            Plugin::new("txt-sitemap", "0")
                .parser(Txt)
                .renderer(TxtSitemap)
        }

        /// Writes `path` with the number of pages as its content, plus
        /// `tag`.
        pub struct Files(pub &'static str, pub &'static str);

        impl OutputFiles for Files {
            async fn files(
                &self,
                params: RenderTransformAllParams,
                _: &Context,
            ) -> PluginResult<RenderTransformAllResult> {
                Ok(RenderTransformAllResult {
                    files: vec![OutputFile {
                        path: self.0.into(),
                        output: format!("{} {}", params.pages.len(), self.1).into_bytes(),
                    }],
                    ..RenderTransformAllResult::default()
                })
            }
        }

        pub fn txt() -> Plugin {
            Plugin::new("txt", "0").parser(Txt).renderer(Txt)
        }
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
            plugins: names
                .iter()
                .map(|name| lsdocs_config::Plugin {
                    name: (*name).into(),
                    launch: lsdocs_config::Launch::Builtin {
                        name: (*name).into(),
                    },
                    files: Vec::new(),
                })
                .collect(),
        };
        let report = build(&config, &root, &builtins, &BuildOptions { cache: false })
            .await
            .unwrap();
        (root, report)
    }

    #[tokio::test]
    async fn output_files_from_a_plugin_that_does_not_render() {
        let builtins = Builtins::new().with("txt", files::txt).with("inv", || {
            lsdocs_plugin_sdk::Plugin::new("inv", "0")
                .output_files(files::Files("objects.inv", "inv"))
        });
        let (root, report) = build_txt("output-files", builtins, &["txt", "inv"]).await;
        let written = std::fs::read_to_string(root.join("out/objects.inv")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(written, "1 inv");
    }

    #[tokio::test]
    async fn two_plugins_writing_one_output_file_is_an_error() {
        let builtins = Builtins::new()
            .with("txt", files::txt)
            .with("one", || {
                lsdocs_plugin_sdk::Plugin::new("one", "0")
                    .output_files(files::Files("sitemap.xml", "one"))
            })
            .with("two", || {
                lsdocs_plugin_sdk::Plugin::new("two", "0")
                    .output_files(files::Files("sitemap.xml", "two"))
            });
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
        assert!(errors[0].message.contains("`two`"), "{}", errors[0].message);
        assert!(
            errors[0].message.contains("sitemap.xml"),
            "{}",
            errors[0].message
        );
    }

    #[tokio::test]
    async fn the_renderer_writes_its_files_first() {
        // Listed after an output-files plugin returning the same path, the
        // renderer still goes first (as the protocol says); the other
        // plugin's file is the one refused.
        let builtins = Builtins::new()
            .with("one", || {
                lsdocs_plugin_sdk::Plugin::new("one", "0")
                    .output_files(files::Files("sitemap.xml", "one"))
            })
            .with("txt", files::txt_sitemap);
        let (root, report) = build_txt("renderer-first", builtins, &["one", "txt"]).await;
        let written = std::fs::read_to_string(root.join("out/sitemap.xml")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(written, "renderer");
        let errors: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert_eq!(errors.len(), 1, "{:?}", report.diagnostics);
        assert!(errors[0].message.contains("`one`"), "{}", errors[0].message);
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
