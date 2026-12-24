//! The main loop: reads client messages and the reports of background work
//! (debounce timers, parses, project tasks) and answers from one place, so
//! no state is shared between tasks.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use lsdocs_host::Builtins;
use lsdocs_protocol::{Diagnostic, ParseResult, Severity};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::ServerError;
use crate::complete::{self, Markup};
use crate::diagnostics::{Pending, to_lsp};
use crate::project::{self, Command, Project, Report};
use crate::text::{Encoding, LineIndex, apply_change};
use crate::transport::{
    INVALID_PARAMS, METHOD_NOT_FOUND, Message, PARSE_ERROR, RequestId, ResponseError,
    SERVER_NOT_INITIALIZED, TransportError, read_message, write_message,
};
use crate::types;
use crate::uri::{from_path, normalize, to_path};

/// How long typing pauses before a document is parsed.
const PARSE_DELAY: Duration = Duration::from_millis(150);
/// How long saves pause before a project builds.
const BUILD_DELAY: Duration = Duration::from_millis(300);
/// How often the server checks config files itself, when the client
/// cannot watch them.
const POLL: Duration = Duration::from_secs(1);
/// How long the server waits at exit for its projects to stop.
const STOP: Duration = Duration::from_secs(5);
/// JSON-RPC's code for a request the server does not take now.
const INVALID_REQUEST: i64 = -32600;
/// The code of a config problem's diagnostic on `lsdocs.toml`.
const CONFIG_CODE: &str = "config";

/// Background work's reports.
enum Event {
    ParseDue {
        uri: String,
        generation: u64,
    },
    Parsed {
        uri: String,
        opened: u64,
        version: i32,
        result: Result<Option<ParseResult>, String>,
    },
    BuildDue {
        project: usize,
        generation: u64,
    },
    Project(usize, Report),
}

/// An open document.
struct Doc {
    path: PathBuf,
    project: Option<usize>,
    text: String,
    version: i32,
    /// Which opening of the document this is: a parse of the text of an
    /// earlier one is stale even at the same version.
    opened: u64,
    parse_gen: u64,
    /// Edits since the running build began, to shift its results through.
    edits_since_build: Option<Pending>,
}

struct Server {
    out: UnboundedSender<Message>,
    events: UnboundedSender<Event>,
    builtins: Builtins,
    initialized: bool,
    shutdown: bool,
    encoding: Encoding,
    folders: Vec<PathBuf>,
    /// The client watches files for us (dynamic registration).
    client_watches: bool,
    projects: Vec<Project>,
    docs: HashMap<String, Doc>,
    next_id: i64,
    /// Documents opened so far.
    opened: u64,
}

/// Serves the client on `input` and `output` until `exit`.
pub async fn run<R, W>(input: R, output: W, builtins: Builtins) -> Result<(), ServerError>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (out, out_rx) = unbounded_channel();
    let writer = tokio::spawn(write_all(output, out_rx));
    let (incoming_tx, mut incoming) = unbounded_channel();
    // Reading on a task of its own: a read cut short by another branch of
    // the loop's `select!` would lose a message.
    let reader = tokio::spawn(async move {
        let mut input = BufReader::new(input);
        loop {
            let message = read_message(&mut input).await;
            // A body that is not JSON-RPC leaves the framing intact.
            let end = !matches!(message, Ok(Some(_)) | Err(TransportError::Body(_)));
            if incoming_tx.send(message).is_err() || end {
                break;
            }
        }
    });
    let (events, mut events_rx) = unbounded_channel();
    let (reports, mut reports_rx) = unbounded_channel();
    crate::log::attach(out.clone());
    let mut server = Server {
        out,
        events,
        builtins,
        initialized: false,
        shutdown: false,
        encoding: Encoding::Utf16,
        folders: Vec::new(),
        client_watches: false,
        projects: Vec::new(),
        docs: HashMap::new(),
        next_id: 0,
        opened: 0,
    };
    let mut poll = tokio::time::interval(POLL);
    let result = loop {
        tokio::select! {
            message = incoming.recv() => match message {
                Some(Ok(Some(message))) => {
                    if let Some(end) = server.handle(message, &reports) {
                        break end;
                    }
                }
                Some(Err(TransportError::Body(e))) => {
                    tracing::warn!("a message that is not JSON-RPC: {e}");
                    server.respond(RequestId::Null, Err(ResponseError {
                        code: PARSE_ERROR,
                        message: e,
                        data: None,
                    }));
                }
                Some(Err(e)) => break Err(ServerError::Transport(e)),
                Some(Ok(None)) | None => break if server.shutdown { Ok(()) } else { Err(ServerError::Closed) },
            },
            Some(event) = events_rx.recv() => server.event(event),
            Some((id, report)) = reports_rx.recv() => server.event(Event::Project(id, report)),
            _ = poll.tick() => server.poll_config(&reports),
        }
    };
    crate::log::detach();
    reader.abort();
    // Dropping the server drops the project tasks' senders: they finish
    // what they run, stop their sessions (shutting their plugins down) and
    // end. A build that takes longer is left to the runtime.
    let tasks: Vec<_> = server
        .projects
        .iter_mut()
        .filter_map(|p| p.handle.take())
        .collect();
    drop(server);
    let deadline = tokio::time::Instant::now() + STOP;
    for task in tasks {
        let _ = tokio::time::timeout_at(deadline, task).await;
    }
    let _ = writer.await;
    result
}

async fn write_all<W: AsyncWrite + Unpin>(mut output: W, mut rx: UnboundedReceiver<Message>) {
    while let Some(message) = rx.recv().await {
        if write_message(&mut output, &message).await.is_err() {
            break;
        }
    }
}

fn params<T: serde::de::DeserializeOwned>(value: Value) -> Option<T> {
    match serde_json::from_value(value) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!("ignoring a message with bad params: {e}");
            None
        }
    }
}

/// A request's params, or the error that says they are not what it takes.
fn typed<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ResponseError> {
    serde_json::from_value(value).map_err(|e| ResponseError {
        code: INVALID_PARAMS,
        message: e.to_string(),
        data: None,
    })
}

impl Server {
    fn send(&self, message: Message) {
        let _ = self.out.send(message);
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(Message::Notification {
            method: method.into(),
            params,
        });
    }

    fn respond(&self, id: RequestId, result: Result<Value, ResponseError>) {
        let (result, error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        self.send(Message::Response { id, result, error });
    }

    fn show(&self, severity: i32, message: &str) {
        self.notify(
            "window/showMessage",
            json!({"type": severity, "message": message}),
        );
    }

    /// Handles a client message; `Some` ends the loop.
    fn handle(
        &mut self,
        message: Message,
        reports: &UnboundedSender<(usize, Report)>,
    ) -> Option<Result<(), ServerError>> {
        match message {
            Message::Request { id, method, params } => {
                let answer = self.request(&method, params);
                self.respond(id, answer);
                None
            }
            Message::Notification { method, params } => {
                if method == "exit" {
                    return Some(if self.shutdown {
                        Ok(())
                    } else {
                        Err(ServerError::ExitBeforeShutdown)
                    });
                }
                if self.initialized && !self.shutdown {
                    self.notification(&method, params, reports);
                }
                None
            }
            Message::Response { .. } => None,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, ResponseError> {
        let error = |code, message: &str| ResponseError {
            code,
            message: message.into(),
            data: None,
        };
        if method == "initialize" {
            if self.initialized {
                return Err(error(INVALID_REQUEST, "already initialized"));
            }
            return Ok(self.initialize(params));
        }
        if !self.initialized {
            return Err(error(SERVER_NOT_INITIALIZED, "not initialized"));
        }
        if self.shutdown {
            return Err(error(INVALID_REQUEST, "shutting down"));
        }
        match method {
            "shutdown" => {
                self.shutdown = true;
                Ok(Value::Null)
            }
            "textDocument/completion" => Ok(self.completion(typed(params)?)),
            "textDocument/hover" => Ok(self.hover(typed(params)?)),
            "textDocument/definition" => Ok(self.definition(typed(params)?)),
            "textDocument/codeAction" => Ok(self.code_actions(typed(params)?)),
            _ => Err(error(METHOD_NOT_FOUND, &format!("no method {method}"))),
        }
    }

    /// An open document of a started project, the byte offset of a
    /// position in it, and its project's declared syntax.
    fn at(
        &self,
        uri: &str,
        position: types::Position,
    ) -> Option<(&Doc, usize, std::sync::Arc<lsdocs_protocol::Syntax>)> {
        let doc = self.docs.get(uri)?;
        let live = self.projects[doc.project?].live.as_ref()?;
        let index = LineIndex::new(&doc.text);
        let offset = index.offset(&doc.text, position, self.encoding)?;
        Some((doc, offset, live.syntax.clone()))
    }

    /// Directive, role and option names where one starts.
    fn completion(&self, p: types::CompletionParams) -> Value {
        let items = Some(p)
            .and_then(|p| {
                let (doc, offset, syntax) = self.at(&p.text_document.uri, p.position)?;
                let markup = Markup::of(&doc.path);
                let mut items =
                    complete::items(&syntax, &complete::context(&doc.text, offset, markup));
                // Each replaces the whole name typed so far.
                let index = LineIndex::new(&doc.text);
                let range = json!({
                    "start": index.position(&doc.text, complete::name_start(&doc.text, offset), self.encoding),
                    "end": index.position(&doc.text, offset, self.encoding),
                });
                for item in &mut items {
                    let label = item["label"].clone();
                    item["textEdit"] = json!({"range": range, "newText": label});
                }
                Some(items)
            })
            .unwrap_or_default();
        json!({"isIncomplete": false, "items": items})
    }

    /// What the directive or role under the cursor does.
    fn hover(&self, p: types::HoverParams) -> Value {
        Some(p)
            .and_then(|p| {
                let (doc, offset, syntax) = self.at(&p.text_document.uri, p.position)?;
                let target = complete::target(&doc.text, offset, Markup::of(&doc.path))?;
                complete::hover(&syntax, &target)
            })
            .unwrap_or(Value::Null)
    }

    /// Where the cross-reference under the cursor points, from the last
    /// build (positions are not mapped through edits since).
    fn definition(&self, p: types::DefinitionParams) -> Value {
        let Some(doc) = self.docs.get(&p.text_document.uri) else {
            return Value::Null;
        };
        let Some(project) = doc.project.map(|id| &self.projects[id]) else {
            return Value::Null;
        };
        let Some(source) = project.source_of(&doc.path) else {
            return Value::Null;
        };
        let index = LineIndex::new(&doc.text);
        let Some(offset) = index.offset(&doc.text, p.position, self.encoding) else {
            return Value::Null;
        };
        let tree = |source: &str| project.trees.iter().find(|t| t.source == source);
        let Some(target) = tree(&source).and_then(|t| crate::definition::target_at(t, offset))
        else {
            return Value::Null;
        };
        let document = target.document.clone().unwrap_or(source);
        let Some(target_tree) = tree(&document) else {
            return Value::Null;
        };
        let place = target
            .anchor
            .as_deref()
            .and_then(|a| crate::definition::anchor_place(target_tree, a));
        let file = place.and_then(|(file, _)| file).unwrap_or(&document);
        let path = project.file_of(Some(file));
        let open = self.docs.iter().find(|(_, d)| d.path == path);
        let text = match open {
            Some((_, d)) => d.text.clone(),
            None => std::fs::read_to_string(&path).unwrap_or_default(),
        };
        let index = LineIndex::new(&text);
        let (start, end) = place.map_or((0, 0), |(_, s)| (s.start as usize, s.end as usize));
        json!({
            "uri": open.map_or_else(|| from_path(&path), |(uri, _)| uri.clone()),
            "range": {
                "start": index.position(&text, start, self.encoding),
                "end": index.position(&text, end, self.encoding),
            },
        })
    }

    /// Code actions for an open document of a project.
    fn code_actions(&self, p: types::CodeActionParams) -> Value {
        let uri = p.text_document.uri;
        let Some((doc, id)) = self.docs.get(&uri).and_then(|d| Some((d, d.project?))) else {
            return json!([]);
        };
        let diagnostics = self.projects[id]
            .stored
            .get(&doc.path)
            .map(|s| s.published())
            .unwrap_or_default();
        let index = LineIndex::new(&doc.text);
        let at = |pos| {
            index
                .offset(&doc.text, pos, self.encoding)
                .unwrap_or(doc.text.len())
        };
        let range = at(p.range.start)..at(p.range.end);
        let only: Option<Vec<String>> = p
            .context
            .only
            .map(|kinds| kinds.into_iter().map(|k| k.0.into_owned()).collect());
        Value::Array(crate::actions::actions(
            &uri,
            &doc.text,
            &diagnostics,
            range,
            only.as_deref(),
            self.encoding,
        ))
    }

    fn initialize(&mut self, value: Value) -> Value {
        let init: Option<types::InitializeParams> = params(value);
        if let Some(init) = init {
            let caps = &init.capabilities;
            let utf8 = caps
                .general
                .as_ref()
                .and_then(|g| g.position_encodings.as_ref())
                .is_some_and(|kinds| kinds.iter().any(|k| k.0 == "utf-8"));
            self.encoding = if utf8 {
                Encoding::Utf8
            } else {
                Encoding::Utf16
            };
            self.client_watches = caps
                .workspace
                .as_ref()
                .and_then(|w| w.did_change_watched_files.as_ref())
                .and_then(|d| d.dynamic_registration)
                .unwrap_or(false);
            self.folders = match (&init.workspace_folders, &init.root_uri, &init.root_path) {
                (Some(folders), _, _) => folders.iter().filter_map(|f| to_path(&f.uri)).collect(),
                (None, Some(uri), _) => to_path(uri).into_iter().collect(),
                (None, None, Some(path)) => vec![normalize(Path::new(path))],
                _ => Vec::new(),
            };
        }
        self.initialized = true;
        let encoding = match self.encoding {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf16 => "utf-16",
        };
        json!({
            "capabilities": {
                "positionEncoding": encoding,
                "textDocumentSync": {"openClose": true, "change": 2, "save": {"includeText": false}},
                "completionProvider": {"triggerCharacters": [".", " ", ":", "{"]},
                "hoverProvider": true,
                "definitionProvider": true,
                "codeActionProvider": {"codeActionKinds": ["quickfix", "source.fixAll.lsdocs"]},
            },
            "serverInfo": {"name": "lsdocs", "version": env!("CARGO_PKG_VERSION")},
        })
    }

    fn notification(
        &mut self,
        method: &str,
        value: Value,
        reports: &UnboundedSender<(usize, Report)>,
    ) {
        match method {
            "textDocument/didOpen" => {
                if let Some(p) = params::<types::DidOpenTextDocumentParams>(value) {
                    let item = p.text_document;
                    self.open(item.uri, item.text, item.version, reports);
                }
            }
            "textDocument/didChange" => {
                if let Some(p) = params::<types::DidChangeTextDocumentParams>(value) {
                    self.change(
                        &p.text_document.uri,
                        p.text_document.version,
                        &p.content_changes,
                    );
                }
            }
            "textDocument/didSave" => {
                if let Some(p) = params::<types::DidSaveTextDocumentParams>(value)
                    && let Some(project) =
                        self.docs.get(&p.text_document.uri).and_then(|d| d.project)
                {
                    self.schedule_build(project);
                }
            }
            "textDocument/didClose" => {
                if let Some(p) = params::<types::DidCloseTextDocumentParams>(value) {
                    self.close(&p.text_document.uri);
                }
            }
            "workspace/didChangeWatchedFiles" => {
                if let Some(p) = params::<types::DidChangeWatchedFilesParams>(value) {
                    let paths: Vec<PathBuf> =
                        p.changes.iter().filter_map(|c| to_path(&c.uri)).collect();
                    let changed: BTreeSet<usize> = (0..self.projects.len())
                        .filter(|&i| {
                            let watched = self.projects[i].watch_list();
                            paths
                                .iter()
                                .any(|p| watched.iter().any(|w| p.starts_with(w)))
                        })
                        .collect();
                    for id in changed {
                        self.start_project(id, reports);
                    }
                }
            }
            _ => {}
        }
    }

    /// The project `path` belongs to: the nearest `lsdocs.toml` at or above
    /// it, within the workspace folders (when there are any).
    fn project_for(
        &mut self,
        path: &Path,
        reports: &UnboundedSender<(usize, Report)>,
    ) -> Option<usize> {
        let folder = self
            .folders
            .iter()
            .filter(|f| path.starts_with(f))
            .max_by_key(|f| f.as_os_str().len())
            .cloned();
        if folder.is_none() && !self.folders.is_empty() {
            return None;
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if folder.as_ref().is_some_and(|f| !d.starts_with(f)) {
                break;
            }
            let config = d.join("lsdocs.toml");
            if let Some(id) = self.projects.iter().position(|p| p.config_path == config) {
                return Some(id);
            }
            if config.is_file() {
                self.projects.push(Project::new(config));
                let id = self.projects.len() - 1;
                self.start_project(id, reports);
                return Some(id);
            }
            dir = d.parent();
        }
        None
    }

    /// (Re)reads project `id`'s config and starts a session with it.
    fn start_project(&mut self, id: usize, reports: &UnboundedSender<(usize, Report)>) {
        let config = self.projects[id].load_config();
        match config {
            Ok(config) => {
                let project = &mut self.projects[id];
                if project.task.is_none() {
                    let (task, handle) = project::spawn(
                        id,
                        project.root.clone(),
                        self.builtins.clone(),
                        reports.clone(),
                    );
                    project.task = Some(task);
                    project.handle = Some(handle);
                }
                if let Some(task) = &project.task {
                    let _ = task.send(Command::Start(Box::new(config)));
                }
            }
            Err(message) => self.config_problem(id, &message),
        }
        self.watch(id);
    }

    /// Reports a config or plugin start problem on `lsdocs.toml`.
    fn config_problem(&mut self, id: usize, message: &str) {
        let path = self.projects[id].config_path.clone();
        self.show(1, &format!("lsdocs: {}: {message}", path.display()));
        // Kept apart from build diagnostics: builds with the last good
        // session go on until the config is fixed.
        self.projects[id].config_error = Some(message.into());
        self.publish(id, &path);
    }

    /// Watches project `id`'s config files: through the client, else by
    /// polling ([`Self::poll_config`]).
    fn watch(&mut self, id: usize) {
        let files = self.projects[id].watch_list();
        if self.client_watches {
            let registered = &mut self.projects[id].registered;
            if registered.as_ref() == Some(&files) {
                return;
            }
            let replaces = registered.replace(files.clone()).is_some();
            let watchers: Vec<Value> = files
                .iter()
                .flat_map(|f| {
                    let f = f.to_string_lossy().replace('\\', "/");
                    [
                        json!({"globPattern": f}),
                        json!({"globPattern": format!("{f}/**")}),
                    ]
                })
                .collect();
            let registration = format!("lsdocs-config-{id}");
            self.next_id += 1;
            if replaces {
                self.send(Message::Request {
                    id: RequestId::Str(format!("unregister-{}", self.next_id)),
                    method: "client/unregisterCapability".into(),
                    params: json!({"unregisterations": [{"id": registration, "method": "workspace/didChangeWatchedFiles"}]}),
                });
            }
            self.send(Message::Request {
                id: RequestId::Str(format!("register-{}", self.next_id)),
                method: "client/registerCapability".into(),
                params: json!({"registrations": [{
                    "id": registration,
                    "method": "workspace/didChangeWatchedFiles",
                    "registerOptions": {"watchers": watchers},
                }]}),
            });
        } else {
            self.projects[id].watched = project::snapshot(&files);
        }
    }

    fn poll_config(&mut self, reports: &UnboundedSender<(usize, Report)>) {
        if self.client_watches || self.shutdown {
            return;
        }
        for id in 0..self.projects.len() {
            let now = project::snapshot(&self.projects[id].watch_list());
            if now != self.projects[id].watched {
                self.start_project(id, reports);
            }
        }
    }

    fn open(
        &mut self,
        uri: String,
        text: String,
        version: i32,
        reports: &UnboundedSender<(usize, Report)>,
    ) {
        let Some(path) = to_path(&uri) else {
            return;
        };
        let project = self.project_for(&path, reports);
        if let Some(id) = project
            && let (Some(live), Some(source)) =
                (&self.projects[id].live, self.projects[id].source_of(&path))
        {
            live.overlays.set(&source, text.clone());
        }
        self.opened += 1;
        self.docs.insert(
            uri.clone(),
            Doc {
                path,
                project,
                text,
                version,
                opened: self.opened,
                parse_gen: 0,
                edits_since_build: None,
            },
        );
        self.schedule_parse(&uri);
    }

    fn change(
        &mut self,
        uri: &str,
        version: i32,
        changes: &[types::TextDocumentContentChangeEvent],
    ) {
        let encoding = self.encoding;
        let Some(doc) = self.docs.get_mut(uri) else {
            return;
        };
        let mut edits = Vec::new();
        for change in changes {
            let old_len = doc.text.len();
            let edit = apply_change(&mut doc.text, change, encoding)
                .unwrap_or((0..old_len, doc.text.len()));
            if let Some(pending) = &mut doc.edits_since_build {
                pending.push(edit.0.clone(), edit.1, &doc.text);
            }
            edits.push(edit);
        }
        doc.version = version;
        let (path, project, text) = (doc.path.clone(), doc.project, doc.text.clone());
        let Some(id) = project else {
            return;
        };
        let stored = self.projects[id].stored.entry(path.clone()).or_default();
        for (range, len) in edits {
            stored.shift(range, len);
        }
        let source = self.projects[id].source_of(&path);
        match (&self.projects[id].live, source) {
            (Some(live), Some(source)) if live.parser.handles(&source) => {
                live.overlays.set(&source, text);
                self.schedule_parse(uri);
            }
            // Not parsed alone: what is left of its build diagnostics, now.
            _ => self.publish(id, &path),
        }
    }

    fn close(&mut self, uri: &str) {
        let Some(doc) = self.docs.remove(uri) else {
            return;
        };
        if let Some(id) = doc.project {
            let project = &self.projects[id];
            if let (Some(live), Some(source)) = (&project.live, project.source_of(&doc.path)) {
                live.overlays.remove(&source);
            }
            // The text on disk is what counts again.
            self.schedule_build(id);
        }
    }

    fn schedule_parse(&mut self, uri: &str) {
        let Some(doc) = self.docs.get_mut(uri) else {
            return;
        };
        doc.parse_gen += 1;
        let (uri, generation, events) = (uri.to_owned(), doc.parse_gen, self.events.clone());
        tokio::spawn(async move {
            tokio::time::sleep(PARSE_DELAY).await;
            let _ = events.send(Event::ParseDue { uri, generation });
        });
    }

    fn schedule_build(&mut self, id: usize) {
        let project = &mut self.projects[id];
        if project.live.is_none() {
            return;
        }
        project.build_gen += 1;
        let (generation, events) = (project.build_gen, self.events.clone());
        tokio::spawn(async move {
            tokio::time::sleep(BUILD_DELAY).await;
            let _ = events.send(Event::BuildDue {
                project: id,
                generation,
            });
        });
    }

    fn event(&mut self, event: Event) {
        if self.shutdown {
            return;
        }
        match event {
            Event::ParseDue { uri, generation } => self.parse(uri, generation),
            Event::Parsed {
                uri,
                opened,
                version,
                result,
            } => self.parsed(&uri, (opened, version), result),
            Event::BuildDue {
                project,
                generation,
            } => {
                if self.projects[project].build_gen == generation {
                    self.build(project);
                }
            }
            Event::Project(id, Report::Started(live)) => self.started(id, live),
            Event::Project(id, Report::Failed(message)) => self.config_problem(id, &message),
            Event::Project(id, Report::Built(result)) => self.built(id, result),
        }
    }

    fn parse(&mut self, uri: String, generation: u64) {
        let Some(doc) = self.docs.get(&uri) else {
            return;
        };
        let Some(id) = doc.project.filter(|_| doc.parse_gen == generation) else {
            return;
        };
        let project = &self.projects[id];
        let (Some(live), Some(source)) = (&project.live, project.source_of(&doc.path)) else {
            return;
        };
        if !live.parser.handles(&source) {
            return;
        }
        let (parser, text, version) = (live.parser.clone(), doc.text.clone(), doc.version);
        let opened = doc.opened;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = parser
                .parse(&source, &text)
                .await
                .map_err(|e| e.to_string());
            let _ = events.send(Event::Parsed {
                uri,
                opened,
                version,
                result,
            });
        });
    }

    /// A parse of the document `uri` as it was at `(opened, version)`.
    fn parsed(
        &mut self,
        uri: &str,
        (opened, version): (u64, i32),
        result: Result<Option<ParseResult>, String>,
    ) {
        let Some(doc) = self
            .docs
            .get(uri)
            .filter(|d| (d.opened, d.version) == (opened, version))
        else {
            return;
        };
        let (Some(id), path) = (doc.project, doc.path.clone()) else {
            return;
        };
        let diagnostics = match result {
            Ok(Some(parsed)) => parsed.diagnostics,
            Ok(None) => Vec::new(),
            Err(e) => {
                tracing::warn!("parsing {}: {e}", path.display());
                return;
            }
        };
        let project = &mut self.projects[id];
        let source = project.source_of(&path);
        let mine: Vec<Diagnostic> = diagnostics
            .into_iter()
            .filter(|d| d.source.is_none() || d.source == source)
            .collect();
        project.stored.entry(path.clone()).or_default().parse = mine;
        self.publish(id, &path);
    }

    fn build(&mut self, id: usize) {
        let project = &mut self.projects[id];
        if project.building {
            project.queued = true;
            return;
        }
        let Some(task) = &project.task else {
            return;
        };
        if task.send(Command::Build).is_err() {
            return;
        }
        project.building = true;
        for doc in self.docs.values_mut().filter(|d| d.project == Some(id)) {
            doc.edits_since_build = Some(Pending::default());
        }
    }

    fn started(&mut self, id: usize, live: project::Live) {
        let project = &mut self.projects[id];
        project.live = Some(live);
        let config = project.config_path.clone();
        project.config_error = None;
        let uris: Vec<String> = self
            .docs
            .iter()
            .filter(|(_, d)| d.project == Some(id))
            .map(|(uri, _)| uri.clone())
            .collect();
        for uri in &uris {
            let project = &self.projects[id];
            let doc = &self.docs[uri];
            if let (Some(live), Some(source)) = (&project.live, project.source_of(&doc.path)) {
                live.overlays.set(&source, doc.text.clone());
            }
        }
        for uri in &uris {
            self.schedule_parse(uri);
        }
        self.publish(id, &config);
        self.watch(id);
        self.schedule_build(id);
    }

    fn built(&mut self, id: usize, result: Result<Box<lsdocs_host::BuildReport>, String>) {
        self.projects[id].building = false;
        match result {
            Ok(report) => {
                self.projects[id].build_failed = false;
                self.apply(id, *report);
            }
            Err(e) => {
                tracing::error!("building {}: {e}", self.projects[id].root.display());
                if !std::mem::replace(&mut self.projects[id].build_failed, true) {
                    self.show(1, &format!("lsdocs: build failed: {e}"));
                }
                for doc in self.docs.values_mut().filter(|d| d.project == Some(id)) {
                    doc.edits_since_build = None;
                }
            }
        }
        if std::mem::take(&mut self.projects[id].queued) {
            self.build(id);
        }
    }

    /// Takes a build's diagnostics and publishes every file that has or
    /// had some.
    fn apply(&mut self, id: usize, report: lsdocs_host::BuildReport) {
        let project = &mut self.projects[id];
        let parsed = report.parser_diagnostics().len();
        let mut fresh: HashMap<PathBuf, crate::diagnostics::Stored> = HashMap::new();
        for (i, d) in report.diagnostics.iter().enumerate() {
            let stored = fresh
                .entry(project.file_of(d.source.as_deref()))
                .or_default();
            if i < parsed {
                stored.parse.push(d.clone());
            } else {
                stored.build.push(d.clone());
            }
        }
        for doc in self.docs.values_mut().filter(|d| d.project == Some(id)) {
            let pending = doc.edits_since_build.take();
            let source = project.source_of(&doc.path);
            let parsed = project
                .live
                .as_ref()
                .is_some_and(|live| source.as_deref().is_some_and(|s| live.parser.handles(s)));
            if !parsed {
                // Not a document, which builds read as it is in the editor:
                // the build read the file as it was saved.
                if let Some(stored) = fresh.get_mut(&doc.path)
                    && let Ok(saved) = std::fs::read_to_string(&doc.path)
                    && saved != doc.text
                {
                    let (range, len) = crate::diagnostics::difference(&saved, &doc.text);
                    stored.shift(range, len);
                }
                continue;
            }
            let Some(pending) = pending else {
                continue;
            };
            if !pending.edited() {
                continue;
            }
            // Edited during the build: its own parse is newer, and the
            // build's spans move through the edits it did not see (it read
            // the editor text some time after it was asked for).
            let seen = source.and_then(|s| report.source_text(&s));
            let old = project
                .stored
                .get(&doc.path)
                .map(|s| s.parse.clone())
                .unwrap_or_default();
            let stored = fresh.entry(doc.path.clone()).or_default();
            for (range, len, _) in pending.unseen(seen) {
                stored.shift(range.clone(), *len);
            }
            // Shifted as it was edited already.
            stored.parse = old;
        }
        project.trees = report.trees;
        let mut files: BTreeSet<PathBuf> = project.stored.keys().cloned().collect();
        files.extend(fresh.keys().cloned());
        project.stored = fresh;
        for path in &files {
            self.publish(id, path);
        }
        let open: BTreeSet<&PathBuf> = self.docs.values().map(|d| &d.path).collect();
        self.projects[id]
            .stored
            .retain(|path, s| open.contains(path) || !(s.parse.is_empty() && s.build.is_empty()));
    }

    /// Publishes `path`'s diagnostics in project `id`.
    fn publish(&self, id: usize, path: &Path) {
        let doc = self.docs.iter().find(|(_, d)| d.path == path);
        let text = match doc {
            Some((_, d)) => d.text.clone(),
            None => std::fs::read_to_string(path).unwrap_or_default(),
        };
        let index = LineIndex::new(&text);
        let project = &self.projects[id];
        let mut published = project
            .stored
            .get(path)
            .map(|s| s.published())
            .unwrap_or_default();
        if path == project.config_path
            && let Some(message) = &project.config_error
        {
            published.push(Diagnostic {
                severity: Severity::Error,
                message: message.clone(),
                code: Some(CONFIG_CODE.into()),
                ..Diagnostic::default()
            });
        }
        let diagnostics: Vec<types::Diagnostic> = published
            .iter()
            .map(|d| to_lsp(d, &text, &index, self.encoding))
            .collect();
        let params = types::PublishDiagnosticsParams {
            uri: doc.map_or_else(|| from_path(path), |(uri, _)| uri.clone()),
            version: doc.map(|(_, d)| d.version),
            diagnostics,
        };
        self.notify(
            "textDocument/publishDiagnostics",
            serde_json::to_value(params).unwrap_or(Value::Null),
        );
    }
}

impl From<TransportError> for ServerError {
    fn from(e: TransportError) -> Self {
        Self::Transport(e)
    }
}
