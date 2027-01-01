//! Starting, talking to and stopping plugins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use globset::{Glob, GlobSet, GlobSetBuilder};
use lsdocs_config::{Command, Launch, Transport as TransportKind};
use lsdocs_plugin_sdk::{BoxFuture, Context, Event, EventSink, Plugin};
use lsdocs_protocol::doctree::Document;
use lsdocs_protocol::{
    Capabilities, CollectionParams, CommandParams, CommandResult, Data, Diagnostic, DrawParams,
    DrawResult, HookDecl, HookDocumentParams, HookDocumentResult, HookProjectParams,
    HookProjectResult, HostParseParams, HostRenderParams, InitializeParams, InitializedParams,
    LogLevel, PROTOCOL_VERSION, ParseParams, ParseResult, RenderFormat, RenderParams, RenderResult,
    Syntax, notification, request,
};
use lsdocs_rpc::transport::{Transport, pipe};
use lsdocs_rpc::{Options, Peer, Router};
use tokio::process::Child;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::PluginError;
use crate::draw::Drawers;

/// How long a plugin gets to start and answer `initialize`.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// How many requests a plugin gets at once if it sets no
/// `max_concurrency`: one per CPU.
pub fn default_concurrency() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}
/// How long a plugin gets to exit after `exit` before it is killed.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait for a plugin's exit status once its connection closed.
const EXIT_STATUS_WAIT: Duration = Duration::from_millis(500);

/// First-party plugins the host can run in-process, by name.
#[derive(Clone, Default)]
pub struct Builtins {
    plugins: HashMap<String, fn() -> Plugin>,
}

impl std::fmt::Debug for Builtins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<_> = self.plugins.keys().collect();
        names.sort();
        f.debug_tuple("Builtins").field(&names).finish()
    }
}

impl Builtins {
    /// No builtins.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a builtin under `name`.
    pub fn with(mut self, name: impl Into<String>, make: fn() -> Plugin) -> Self {
        self.plugins.insert(name.into(), make);
        self
    }

    /// Creates the builtin named `name`, if there is one.
    pub fn make(&self, name: &str) -> Option<Plugin> {
        self.plugins.get(name).map(|make| make())
    }

    /// Registered names, sorted.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = self.plugins.keys().map(String::as_str).collect();
        names.sort();
        names
    }
}

/// Collects what plugins report outside of results, and answers their
/// requests to the host.
#[derive(Clone, Default)]
pub(crate) struct Events {
    diagnostics: Arc<Mutex<Vec<Diagnostic>>>,
    /// The running plugins that parse, for `host/parse`.
    parsers: Arc<Mutex<Arc<HostParsers>>>,
    /// The running plugins that draw nodes, for `host/render`.
    drawers: Arc<Mutex<Arc<Drawers>>>,
}

/// The parsers `host/parse` can use, and the syntax they get. Weak, so the
/// plugins (which hold [`Events`]) don't keep themselves alive.
#[derive(Default)]
struct HostParsers {
    plugins: Vec<Weak<PluginClient>>,
    syntax: Syntax,
}

impl Events {
    fn handle(&self, plugin: &str, event: Event) {
        match event {
            Event::Log(log) => match log.level {
                LogLevel::Error => tracing::error!(plugin, "{}", log.message),
                LogLevel::Warn => tracing::warn!(plugin, "{}", log.message),
                LogLevel::Info => tracing::info!(plugin, "{}", log.message),
                LogLevel::Debug => tracing::debug!(plugin, "{}", log.message),
                LogLevel::Trace => tracing::trace!(plugin, "{}", log.message),
            },
            Event::Progress(p) => match p.percentage {
                Some(pct) => tracing::debug!(plugin, "{} ({pct}%)", p.message),
                None => tracing::debug!(plugin, "{}", p.message),
            },
            Event::Diagnostics(d) => self
                .diagnostics
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(d.diagnostics),
        }
    }

    /// Makes `drawers` what answers `host/render`.
    pub(crate) fn set_drawers(&self, drawers: Drawers) {
        *self.drawers.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(drawers);
    }

    /// Answers `host/render`.
    pub(crate) async fn host_render(&self, params: HostRenderParams) -> Result<DrawResult, String> {
        let drawers = Arc::clone(&self.drawers.lock().unwrap_or_else(PoisonError::into_inner));
        drawers.render(params).await
    }

    /// Makes `plugins` the ones `host/parse` uses, giving their parsers
    /// `syntax`: the resolved definitions of every plugin.
    pub(crate) fn set_plugins(&self, plugins: &[Arc<PluginClient>], syntax: Syntax) {
        let parsers = HostParsers {
            plugins: plugins
                .iter()
                .filter(|p| p.capabilities.parse.is_some())
                .map(Arc::downgrade)
                .collect(),
            syntax,
        };
        *self.parsers.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(parsers);
    }

    /// Answers `host/parse`: parses with the parser named by `parser`, or
    /// else the first one taking the extension (`files` globs are not
    /// consulted), passing on `fragment` and `origin`.
    pub(crate) async fn host_parse(&self, params: HostParseParams) -> Result<ParseResult, String> {
        let parsers = Arc::clone(&self.parsers.lock().unwrap_or_else(PoisonError::into_inner));
        let takes = |p: &PluginClient| {
            p.capabilities.parse.as_ref().is_some_and(|cap| {
                cap.extensions
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(&params.extension))
            })
        };
        let mut running = parsers.plugins.iter().filter_map(Weak::upgrade);
        let parser = match &params.parser {
            Some(name) => {
                let parser = running
                    .find(|p| p.name == *name)
                    .ok_or_else(|| format!("no parser plugin is named `{name}`"))?;
                if !takes(&parser) {
                    return Err(format!(
                        "the parser `{name}` does not take `.{}` files",
                        params.extension
                    ));
                }
                parser
            }
            None => running
                .find(|p| takes(p))
                .ok_or_else(|| format!("no parser takes `.{}` files", params.extension))?,
        };
        parser
            .parse(ParseParams {
                source: params.source,
                text: params.text,
                syntax: parsers.syntax.clone(),
                fragment: params.fragment,
                origin: params.origin,
            })
            .await
            .map_err(|e| e.to_string())
    }

    /// Takes the diagnostics reported so far.
    pub(crate) fn take_diagnostics(&self) -> Vec<Diagnostic> {
        std::mem::take(
            &mut self
                .diagnostics
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// What a plugin process started on the pipe transport gets as stdin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stdin {
    /// Nothing: a build's plugins do not read the user's input.
    Null,
    /// The user's: a command may read it.
    Inherit,
}

/// Events from an in-process plugin, delivered straight to [`Events`].
pub(crate) struct InProcessSink {
    pub(crate) plugin: String,
    pub(crate) events: Events,
}

impl EventSink for InProcessSink {
    fn send(&self, event: Event) -> BoxFuture<'_, ()> {
        self.events.handle(&self.plugin, event);
        Box::pin(async {})
    }

    fn parse(&self, params: HostParseParams) -> BoxFuture<'_, Result<ParseResult, String>> {
        Box::pin(self.events.host_parse(params))
    }

    fn render(&self, params: HostRenderParams) -> BoxFuture<'_, Result<DrawResult, String>> {
        Box::pin(self.events.host_render(params))
    }
}

enum Kind {
    InProcess {
        plugin: Box<Plugin>,
        ctx: Context,
    },
    Remote {
        peer: Peer,
        connection: JoinHandle<Result<(), lsdocs_rpc::Error>>,
        child: tokio::sync::Mutex<Box<Child>>,
        /// How the process exited, once a failed request has waited for
        /// it: `None` if it was still running after [`EXIT_STATUS_WAIT`].
        exit: tokio::sync::OnceCell<Option<std::process::ExitStatus>>,
    },
}

/// A started, initialized plugin.
pub struct PluginClient {
    /// The name from the project config.
    pub(crate) name: String,
    /// The name it reported (which may differ from the config's name).
    pub(crate) plugin_name: String,
    /// The version it reported.
    pub(crate) version: String,
    /// A digest of the files it read its settings from (see
    /// `InitializeResult::config_files`), for cache keys.
    pub(crate) config_digest: Vec<u8>,
    /// Those files (and directories), as paths: `lsdocs serve` restarts
    /// the plugins when one changes.
    pub(crate) config_files: Vec<PathBuf>,
    /// What it said it can do.
    pub(crate) capabilities: Capabilities,
    /// The `files` globs from the project config, if any.
    files: Option<GlobSet>,
    /// The plugin's stash directory.
    stash: PathBuf,
    /// The collections it writes that nobody reads, once `initialized` was
    /// sent.
    unread: std::sync::OnceLock<Vec<String>>,
    /// Limits phase requests in flight to the plugin's `max_concurrency`.
    permits: Semaphore,
    /// Limits `draw` requests, as many again: a plugin that renders waits
    /// for what it draws itself.
    draw_permits: Semaphore,
    kind: Kind,
}

/// The `initialize` params of the plugin `name`: its config name, and
/// its own stash directory, `<stash>/<name>` (created), when the host gives
/// a stash.
pub(crate) fn plugin_init(
    name: &str,
    init: &InitializeParams,
) -> Result<InitializeParams, PluginError> {
    let mut init = init.clone();
    init.config.name = name.to_owned();
    if !init.stash.is_empty() {
        let stash = Path::new(&init.stash).join(name);
        std::fs::create_dir_all(&stash).map_err(|e| PluginError::io(&stash, e))?;
        init.stash = stash.to_string_lossy().into_owned();
    }
    Ok(init)
}

impl PluginClient {
    /// Starts and initializes the plugin described by `entry`.
    pub(crate) async fn start(
        entry: &lsdocs_config::Plugin,
        init: &InitializeParams,
        root: &Path,
        builtins: &Builtins,
        events: &Events,
    ) -> Result<Self, PluginError> {
        Self::start_with(entry, init, root, builtins, events, Stdin::Null).await
    }

    /// [`PluginClient::start`], giving a pipe-transport process `stdin`.
    pub(crate) async fn start_with(
        entry: &lsdocs_config::Plugin,
        init: &InitializeParams,
        root: &Path,
        builtins: &Builtins,
        events: &Events,
        stdin: Stdin,
    ) -> Result<Self, PluginError> {
        let name = entry.name.clone();
        let files = compile_globs(&name, &entry.files)?;
        let init = plugin_init(&name, init)?;
        let stash_dir = PathBuf::from(&init.stash);

        let version;
        let plugin_name;
        let config_files: Vec<String>;
        let (kind, capabilities) = match &entry.launch {
            Launch::Builtin { name: builtin } => {
                let plugin = builtins
                    .make(builtin)
                    .ok_or_else(|| PluginError::UnknownBuiltin {
                        plugin: name.clone(),
                        builtin: builtin.clone(),
                        known: builtins.names().join(", "),
                    })?;
                let sink = Arc::new(InProcessSink {
                    plugin: name.clone(),
                    events: events.clone(),
                });
                let setup = plugin
                    .setup(&init)
                    .map_err(|e| PluginError::handshake(&name, e))?;
                let ctx = Context::new(sink, &setup);
                let capabilities = plugin.capabilities_for(&setup);
                config_files = setup.config_files;
                version = plugin.info().version;
                plugin_name = plugin.info().name;
                (
                    Kind::InProcess {
                        plugin: Box::new(plugin),
                        ctx,
                    },
                    capabilities,
                )
            }
            Launch::External { command, transport } => {
                let mut cmd = command_for(command, root);
                cmd.current_dir(root)
                    .kill_on_drop(true)
                    .stderr(Stdio::inherit());
                let (transport, child) = match transport {
                    TransportKind::Stdio => {
                        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
                        let mut child = spawn(&name, &mut cmd)?;
                        let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take())
                        else {
                            let error = std::io::Error::other("no stdio pipes");
                            return Err(PluginError::launch(&name, error));
                        };
                        (Transport::new(stdout, stdin), child)
                    }
                    TransportKind::Pipe => {
                        let pipe_name = pipe::unique_name();
                        let listener = pipe::Listener::bind(&pipe_name)
                            .map_err(|e| PluginError::launch(&name, e))?;
                        cmd.env(pipe::ENV_VAR, &pipe_name)
                            .stdin(match stdin {
                                Stdin::Null => Stdio::null(),
                                Stdin::Inherit => Stdio::inherit(),
                            })
                            .stdout(Stdio::inherit());
                        let mut child = spawn(&name, &mut cmd)?;
                        let transport = tokio::select! {
                            accepted = tokio::time::timeout(STARTUP_TIMEOUT, listener.accept()) => match accepted {
                                Ok(Ok(t)) => t,
                                Ok(Err(e)) => return Err(PluginError::launch(&name, e)),
                                Err(_) => return Err(PluginError::handshake(&name, "did not connect to the pipe in time")),
                            },
                            status = child.wait() => {
                                let detail = match status {
                                    Ok(s) => format!("exited ({s}) before connecting"),
                                    Err(e) => format!("could not be waited on: {e}"),
                                };
                                return Err(PluginError::handshake(&name, detail));
                            }
                        };
                        (transport, child)
                    }
                };

                let router = router(&name, events);
                let (peer, connection) = lsdocs_rpc::connect(transport, router, Options::default());
                let connection = tokio::spawn(connection.run());
                let result = tokio::time::timeout(
                    STARTUP_TIMEOUT,
                    peer.request::<request::Initialize>(&init),
                )
                .await
                .map_err(|_| PluginError::handshake(&name, "did not answer `initialize` in time"))?
                .map_err(|e| PluginError::handshake(&name, e.to_string()))?;
                if !lsdocs_protocol::compatible(&result.protocol_version, PROTOCOL_VERSION) {
                    return Err(PluginError::ProtocolMismatch {
                        plugin: name,
                        theirs: result.protocol_version,
                        ours: PROTOCOL_VERSION.to_owned(),
                    });
                }
                tracing::debug!(plugin = %name, remote = %result.plugin.name, version = %result.plugin.version, "plugin started");
                version = result.plugin.version;
                plugin_name = result.plugin.name;
                config_files = result.config_files;
                (
                    Kind::Remote {
                        peer,
                        connection,
                        child: tokio::sync::Mutex::new(Box::new(child)),
                        exit: tokio::sync::OnceCell::new(),
                    },
                    result.capabilities,
                )
            }
        };

        if let Some(id) = duplicate_hook(&capabilities.hooks) {
            return Err(PluginError::handshake(
                &name,
                format!("declares the hook `{id}` more than once"),
            ));
        }
        let formats = capabilities.render.iter().flat_map(|r| &r.formats);
        if let Some(bad) = formats
            .map(|f| &f.name)
            .find(|name| !RenderFormat::is_valid_name(name))
        {
            return Err(PluginError::handshake(
                &name,
                format!(
                    "the format name `{bad}` is not valid (lowercase letters, digits and `-`, \
                     starting with a letter)"
                ),
            ));
        }
        let limit = capabilities
            .max_concurrency
            .map_or_else(default_concurrency, |n| (n as usize).max(1));
        Ok(Self {
            name,
            version,
            plugin_name,
            config_digest: config_digest(Path::new(&init.config.dir), &config_files),
            config_files: config_files
                .iter()
                .map(|f| Path::new(&init.config.dir).join(f))
                .collect(),
            capabilities,
            files,
            stash: stash_dir,
            unread: std::sync::OnceLock::new(),
            permits: Semaphore::new(limit),
            draw_permits: Semaphore::new(limit),
            kind,
        })
    }

    /// The name from the project config.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name the plugin reported, which may differ from the config's.
    pub fn plugin_name(&self) -> &str {
        &self.plugin_name
    }

    /// The version the plugin reported.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// A digest of the files the plugin read its settings from, for cache
    /// keys.
    pub fn config_digest(&self) -> &[u8] {
        &self.config_digest
    }

    /// The files (and directories) the plugin read its settings from.
    pub fn config_files(&self) -> &[PathBuf] {
        &self.config_files
    }

    /// What the plugin said it can do.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Whether the plugin is still running: always for an in-process one;
    /// for a child process, while its connection is open.
    pub fn is_alive(&self) -> bool {
        match &self.kind {
            Kind::InProcess { .. } => true,
            Kind::Remote {
                peer, connection, ..
            } => !connection.is_finished() && !peer.is_closed(),
        }
    }

    /// Whether this plugin should see `source` (by its `files` globs).
    pub fn wants_file(&self, source: &str) -> bool {
        self.files.as_ref().is_none_or(|set| set.is_match(source))
    }

    /// Whether the hook `hook` should be sent `doc`: the document matches
    /// the plugin's `files` globs, and it contains a node kind the hook
    /// reads (or the hook reads no node kind). False for a hook the plugin
    /// did not declare.
    pub fn hook_wants(&self, hook: &str, doc: &Document) -> bool {
        if !self.wants_file(&doc.source) {
            return false;
        }
        let Some(decl) = self.capabilities.hooks.iter().find(|h| h.id == hook) else {
            return false;
        };
        if decl
            .reads
            .iter()
            .any(|d| matches!(d, Data::Node(k) if k == "*"))
        {
            return true;
        }
        let patterns = decl.node_filter();
        patterns.is_empty()
            || doc.descendants().any(|n| {
                let kind = n.kind();
                patterns
                    .iter()
                    .any(|p| lsdocs_protocol::kind_matches(p, &kind))
            })
    }

    /// Parses a file (`parse`).
    pub async fn parse(&self, params: ParseParams) -> Result<ParseResult, PluginError> {
        let _permit = self.permits.acquire().await.ok();
        let source = params.source.clone();
        let result = match &self.kind {
            Kind::InProcess { plugin, ctx } => {
                plugin.parse(params, ctx).await.map_err(|e| e.to_string())
            }
            Kind::Remote { peer, .. } => peer
                .request::<request::Parse>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(result) => Ok(result),
            Err(message) => Err(self.failed("parse", &source, message).await),
        }
    }

    /// Runs a document hook on one document (`hook/document`).
    pub async fn hook_document(
        &self,
        params: HookDocumentParams,
    ) -> Result<HookDocumentResult, PluginError> {
        let _permit = self.permits.acquire().await.ok();
        let phase = format!("hook/document `{}`", params.hook);
        let source = params.document.source.clone();
        let result = match &self.kind {
            Kind::InProcess { plugin, ctx } => plugin
                .hook_document(params, ctx)
                .await
                .map_err(|e| e.to_string()),
            Kind::Remote { peer, .. } => peer
                .request::<request::HookDocument>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(result) => Ok(result),
            Err(message) => Err(self.failed(&phase, &source, message).await),
        }
    }

    /// Runs a project hook (`hook/project`).
    pub async fn hook_project(
        &self,
        params: HookProjectParams,
    ) -> Result<HookProjectResult, PluginError> {
        let _permit = self.permits.acquire().await.ok();
        let phase = format!("hook/project `{}`", params.hook);
        let result = match &self.kind {
            Kind::InProcess { plugin, ctx } => plugin
                .hook_project(params, ctx)
                .await
                .map_err(|e| e.to_string()),
            Kind::Remote { peer, .. } => peer
                .request::<request::HookProject>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(result) => Ok(result),
            Err(message) => Err(self.failed(&phase, "the whole project", message).await),
        }
    }

    /// Sends `initialized`, once every plugin has started. Only the first
    /// call sends it.
    pub async fn initialized(&self, params: InitializedParams) -> Result<(), PluginError> {
        if self.unread.set(params.unread.clone()).is_err() {
            return Ok(());
        }
        match &self.kind {
            Kind::InProcess { plugin, ctx } => {
                plugin.initialized(params, ctx);
                Ok(())
            }
            Kind::Remote { peer, .. } => peer
                .notify::<notification::Initialized>(&params)
                .await
                .map_err(|e| PluginError::handshake(&self.name, e.to_string())),
        }
    }

    /// The collections it writes that no plugin reads, as it was told with
    /// `initialized`.
    pub fn unread(&self) -> &[String] {
        self.unread.get().map(Vec::as_slice).unwrap_or_default()
    }

    /// The plugin's stash directory (empty if the host gave none).
    pub fn stash(&self) -> &Path {
        &self.stash
    }

    /// Delivers a collection of a format (`collection`), once before the
    /// plugin's first hook or render that reads it. The plugin keeps it.
    pub async fn send_collection(&self, params: CollectionParams) -> Result<(), PluginError> {
        let _permit = self.permits.acquire().await.ok();
        let name = params.name.clone();
        let result = match &self.kind {
            Kind::InProcess { plugin, ctx } => plugin
                .collection(params, ctx)
                .await
                .map_err(|e| e.to_string()),
            Kind::Remote { peer, .. } => peer
                .request::<request::Collection>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(()) => Ok(()),
            Err(message) => Err(self
                .failed("collection", &format!("`{name}`"), message)
                .await),
        }
    }

    /// Renders one document (`render`).
    pub async fn render(&self, params: RenderParams) -> Result<RenderResult, PluginError> {
        let _permit = self.permits.acquire().await.ok();
        let source = params.document.source.clone();
        let result = match &self.kind {
            Kind::InProcess { plugin, ctx } => {
                plugin.render(params, ctx).await.map_err(|e| e.to_string())
            }
            Kind::Remote { peer, .. } => peer
                .request::<request::Render>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(result) => Ok(result),
            Err(message) => Err(self.failed("render", &source, message).await),
        }
    }

    /// Draws nodes of the kinds the plugin draws (`draw`).
    pub async fn draw(&self, params: DrawParams) -> Result<DrawResult, PluginError> {
        let _permit = self.draw_permits.acquire().await.ok();
        let source = params.source.clone();
        let result = match &self.kind {
            Kind::InProcess { plugin, ctx } => plugin
                .draw_nodes(params, ctx)
                .await
                .map_err(|e| e.to_string()),
            Kind::Remote { peer, .. } => peer
                .request::<request::Draw>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(result) => Ok(result),
            Err(message) => Err(self.failed("draw", &source, message).await),
        }
    }

    /// Runs one of the plugin's commands (`command`) and returns its exit
    /// code. With no time limit: a command may wait on the user. Only for a
    /// process plugin; [`crate::command::run`] runs a built-in's directly.
    pub async fn command(&self, params: CommandParams) -> Result<CommandResult, PluginError> {
        let name = params.name.clone();
        let result = match &self.kind {
            Kind::InProcess { .. } => {
                Err("an in-process plugin's command runs directly".to_owned())
            }
            Kind::Remote { peer, .. } => peer
                .request::<request::Command>(&params)
                .await
                .map_err(|e| e.to_string()),
        };
        match result {
            Ok(result) => Ok(result),
            Err(message) => Err(self.failed("command", &name, message).await),
        }
    }

    /// Stops the plugin: `shutdown`, `exit`, then waits for the process,
    /// killing it if it does not exit in time.
    pub async fn shutdown(self) -> Result<(), PluginError> {
        let Kind::Remote {
            peer,
            connection,
            child,
            ..
        } = self.kind
        else {
            return Ok(());
        };
        let mut child = child.into_inner();
        let name = self.name;
        let polite = async {
            peer.request::<request::Shutdown>(&()).await?;
            peer.notify::<notification::Exit>(&()).await?;
            Ok::<_, lsdocs_rpc::Error>(())
        };
        if let Err(e) = tokio::time::timeout(EXIT_TIMEOUT, polite)
            .await
            .unwrap_or(Err(lsdocs_rpc::Error::Timeout))
        {
            tracing::warn!(plugin = %name, "shutdown failed: {e}");
        }
        peer.close();
        let _ = tokio::time::timeout(EXIT_TIMEOUT, connection).await;
        match tokio::time::timeout(EXIT_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Ok(status)) => {
                tracing::warn!(plugin = %name, "exited with {status}");
                Ok(())
            }
            Ok(Err(e)) => Err(PluginError::launch(&name, e)),
            Err(_) => {
                tracing::warn!(plugin = %name, "did not exit in time; killing it");
                let _ = child.kill().await;
                Ok(())
            }
        }
    }

    /// The error for a failed request: [`PluginError::Died`] if the
    /// connection closed and the plugin's process exited (waited for once,
    /// up to [`EXIT_STATUS_WAIT`]), else [`PluginError::Request`].
    async fn failed(&self, phase: &str, source: &str, message: String) -> PluginError {
        if let Kind::Remote {
            peer, child, exit, ..
        } = &self.kind
            && peer.is_closed()
        {
            let status = exit
                .get_or_init(|| async {
                    tokio::time::timeout(EXIT_STATUS_WAIT, async {
                        child.lock().await.wait().await
                    })
                    .await
                    .ok()
                    .and_then(Result::ok)
                })
                .await;
            if let Some(status) = status {
                return PluginError::Died {
                    plugin: self.name.clone(),
                    phase: phase.into(),
                    source_file: source.into(),
                    status: Some(*status),
                };
            }
        }
        PluginError::Request {
            plugin: self.name.clone(),
            phase: phase.into(),
            source_file: source.into(),
            message,
        }
    }
}

/// The first hook id declared more than once, if any: ids are unique
/// within a plugin, as requests name hooks by id alone.
fn duplicate_hook(hooks: &[HookDecl]) -> Option<&str> {
    let mut seen = std::collections::HashSet::new();
    hooks
        .iter()
        .map(|h| h.id.as_str())
        .find(|id| !seen.insert(*id))
}

fn compile_globs(plugin: &str, patterns: &[String]) -> Result<Option<GlobSet>, PluginError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).map_err(|e| {
            PluginError::Config(format!("plugin `{plugin}`: bad `files` pattern: {e}"))
        })?;
        builder.add(glob);
    }
    builder
        .build()
        .map(Some)
        .map_err(|e| PluginError::Config(format!("plugin `{plugin}`: {e}")))
}

/// Builds the process command for a plugin. Relative program paths are
/// resolved against the project root, as the child's working directory does
/// not apply to finding the program itself on every platform.
fn command_for(command: &Command, root: &Path) -> tokio::process::Command {
    let resolve = |program: &str| {
        let path = Path::new(program);
        if path.is_relative() && path.components().count() > 1 {
            root.join(path).into_os_string()
        } else {
            program.into()
        }
    };
    let mut cmd = tokio::process::Command::new(resolve(&command.program));
    cmd.args(&command.args);
    cmd
}

fn spawn(plugin: &str, cmd: &mut tokio::process::Command) -> Result<Child, PluginError> {
    cmd.spawn().map_err(|e| PluginError::launch(plugin, e))
}

/// Routes a remote plugin's notifications to [`Events`].
fn router(plugin: &str, events: &Events) -> Router {
    let (log_name, log_events) = (plugin.to_owned(), events.clone());
    let (progress_name, progress_events) = (plugin.to_owned(), events.clone());
    let (diag_name, diag_events) = (plugin.to_owned(), events.clone());
    let parse_events = events.clone();
    let render_events = events.clone();
    Router::new()
        .request::<request::HostParse, _, _>(move |params, _| {
            let events = parse_events.clone();
            async move {
                events
                    .host_parse(params)
                    .await
                    .map_err(lsdocs_rpc::RpcError::internal)
            }
        })
        .request::<request::HostRender, _, _>(move |params, _| {
            let events = render_events.clone();
            async move {
                events
                    .host_render(params)
                    .await
                    .map_err(lsdocs_rpc::RpcError::internal)
            }
        })
        .notification::<notification::Log, _>(move |p, _| {
            log_events.handle(&log_name, Event::Log(p))
        })
        .notification::<notification::Progress, _>(move |p, _| {
            progress_events.handle(&progress_name, Event::Progress(p))
        })
        .notification::<notification::Diagnostics, _>(move |p, _| {
            diag_events.handle(&diag_name, Event::Diagnostics(p))
        })
}

/// A digest of a plugin's settings files: each one's path and contents
/// (or that it is missing), relative paths from `.config/`.
fn config_digest(dir: &Path, files: &[String]) -> Vec<u8> {
    let mut hasher = blake3::Hasher::new();
    for file in files {
        hasher.update(&(file.len() as u64).to_le_bytes());
        hasher.update(file.as_bytes());
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                hasher.update(&[1]);
                hasher.update(blake3::hash(&bytes).as_bytes());
            }
            Err(_) => {
                hasher.update(&[0]);
            }
        }
    }
    hasher.finalize().as_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use lsdocs_plugin_sdk::{Parser, PluginResult};
    use lsdocs_protocol::doctree::{Document, Node, Paragraph, text};
    use lsdocs_protocol::{Fragment, FragmentContext, Origin};

    /// Parses `txt` into one paragraph saying which parser it is and what
    /// fragment and origin it was given.
    struct Echo(&'static str);

    impl Parser for Echo {
        fn extensions(&self) -> Vec<String> {
            vec!["txt".into()]
        }

        async fn parse(&self, params: ParseParams, _ctx: &Context) -> PluginResult<ParseResult> {
            let context = params.fragment.map(|f| match f.dialect_preset {
                Some(preset) => format!("{:?} {preset}", f.context),
                None => format!("{:?}", f.context),
            });
            let origin = params.origin.map(|o| format!("{}@{}", o.source, o.offset));
            let mut document = Document::new(params.source);
            document.children = vec![
                Paragraph {
                    span: None,
                    children: vec![text(format!("{} {context:?} {origin:?}", self.0))],
                }
                .into(),
            ];
            Ok(ParseResult {
                document,
                ..ParseResult::default()
            })
        }
    }

    fn first() -> Plugin {
        Plugin::new("echo-first", "0").parser(Echo("first"))
    }

    fn second() -> Plugin {
        Plugin::new("echo-second", "0").parser(Echo("second"))
    }

    async fn parsers() -> (Events, Vec<Arc<PluginClient>>) {
        let builtins = Builtins::new().with("first", first).with("second", second);
        let events = Events::default();
        let mut plugins = Vec::new();
        for name in ["a", "b"] {
            let entry = lsdocs_config::Plugin {
                name: name.into(),
                launch: Launch::Builtin {
                    name: if name == "a" { "first" } else { "second" }.into(),
                },
                files: vec!["only/**".into()],
                overrides: Vec::new(),
            };
            let init = InitializeParams::default();
            let client = PluginClient::start(&entry, &init, Path::new("."), &builtins, &events)
                .await
                .unwrap();
            plugins.push(Arc::new(client));
        }
        events.set_plugins(&plugins, Syntax::default());
        (events, plugins)
    }

    fn said(result: &ParseResult) -> String {
        match &result.document.children[0] {
            Node::Paragraph(p) => match &p.children[0] {
                Node::Text(t) => t.value.clone(),
                other => panic!("not text: {other:?}"),
            },
            other => panic!("not a paragraph: {other:?}"),
        }
    }

    fn params(parser: Option<&str>, extension: &str) -> HostParseParams {
        HostParseParams {
            extension: extension.into(),
            parser: parser.map(Into::into),
            source: "page.md".into(),
            text: "x".into(),
            ..HostParseParams::default()
        }
    }

    #[tokio::test]
    async fn host_parse_takes_the_first_parser_ignoring_globs() {
        let (events, _plugins) = parsers().await;
        let result = events.host_parse(params(None, "txt")).await.unwrap();
        assert_eq!(said(&result), "first None None");
    }

    #[tokio::test]
    async fn host_parse_uses_the_named_parser_with_fragment_and_origin() {
        let (events, _plugins) = parsers().await;
        let result = events
            .host_parse(HostParseParams {
                fragment: Some(Fragment {
                    context: FragmentContext::Inline,
                    dialect_preset: Some("doxygen".into()),
                }),
                origin: Some(Origin {
                    source: "/src/lib.rs".into(),
                    offset: 7,
                    ..Default::default()
                }),
                ..params(Some("b"), "txt")
            })
            .await
            .unwrap();
        assert_eq!(
            said(&result),
            "second Some(\"Inline doxygen\") Some(\"/src/lib.rs@7\")"
        );
    }

    #[tokio::test]
    async fn host_parse_rejects_unknown_or_unfit_parsers() {
        let (events, _plugins) = parsers().await;
        let unknown = events.host_parse(params(Some("c"), "txt")).await;
        assert_eq!(unknown.unwrap_err(), "no parser plugin is named `c`");
        let unfit = events.host_parse(params(Some("b"), "md")).await;
        assert_eq!(
            unfit.unwrap_err(),
            "the parser `b` does not take `.md` files"
        );
        let none = events.host_parse(params(None, "md")).await;
        assert_eq!(none.unwrap_err(), "no parser takes `.md` files");
    }
}
