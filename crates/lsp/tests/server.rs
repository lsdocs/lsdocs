//! Drives the server over an in-memory pipe, with test plugins compiled in
//! as builtins.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use lsdocs_lsp::transport::{Message, RequestId, ResponseError, read_message, write_message};
use lsdocs_plugin_sdk::doctree::{Document, Link, LinkTarget, Node, Section, Span};
use lsdocs_plugin_sdk::protocol::{
    Builtins as Syntax, ContentSyntax, Diagnostic, DirectiveSyntax, Fix, OptionSpec, OptionSyntax,
    ParseParams, ParseResult, RoleSyntax, Severity, Stage, TextEdit,
};
use lsdocs_plugin_sdk::{
    Context, DocumentOutput, Hook, InspectDocument, Parser, Plugin, PluginResult, ProjectOutput,
    Rewrite, RewriteDocument, RunProject,
};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
use tokio::task::JoinHandle;

/// Reports a `todo` lint finding on each `TODO`; records where `[[` is in
/// metadata `link_at`; sleeps on `SLOW`.
struct Todo;

impl Parser for Todo {
    fn extensions(&self) -> Vec<String> {
        vec!["txt".into()]
    }
    fn builtins(&self) -> Syntax {
        Syntax {
            directives: vec![DirectiveSyntax {
                name: "note".into(),
                description: Some("A note.".into()),
                options: [(
                    "class".to_owned(),
                    OptionSpec {
                        kind: OptionSyntax::Value,
                        description: Some("Classes to add.".into()),
                    },
                )]
                .into(),
                content: ContentSyntax::Blocks,
                ..DirectiveSyntax::default()
            }],
            roles: vec![RoleSyntax {
                name: "kbd".into(),
                description: Some("A key.".into()),
            }],
        }
    }
    async fn parse(&self, params: ParseParams, _: &Context) -> PluginResult<ParseResult> {
        let text = params.text;
        if text.contains("SLOW") {
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        let diagnostics = text
            .match_indices("TODO")
            .map(|(i, _)| Diagnostic {
                severity: Severity::Warning,
                message: "todo left".into(),
                code: Some("todo".into()),
                span: Some(Span::new(i as u32, i as u32 + 4)),
                lint: true,
                fixes: fixes(&text, i),
                ..Diagnostic::default()
            })
            .collect();
        let mut document = Document::new(params.source);
        document.children = nodes(&text);
        if let Some(at) = text.find("[[") {
            document.metadata.insert("link_at".into(), json!(at));
        }
        Ok(ParseResult {
            document,
            diagnostics,
            ..ParseResult::default()
        })
    }
}

/// A section per `# id` line and a link per `<<label>>`, labels unresolved.
fn nodes(text: &str) -> Vec<Node> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let span = Some(Span::new(at as u32, (at + line.len()) as u32));
        if let Some(id) = line.strip_prefix("# ") {
            out.push(Node::Section(Section {
                span,
                id: Some(id.trim().to_owned()),
                ..Section::default()
            }));
        }
        let mut rest = line;
        while let (Some(open), Some(close)) = (rest.find("<<"), rest.find(">>")) {
            let start = at + (line.len() - rest.len()) + open;
            let label = &rest[open + 2..close];
            out.push(Node::Link(Link {
                span: Some(Span::new(start as u32, (start + label.len() + 4) as u32)),
                target: Some(LinkTarget {
                    label: Some(label.to_owned()),
                    ..LinkTarget::default()
                }),
                ..Link::default()
            }));
            rest = &rest[close + 2..];
        }
        at += line.len();
    }
    out
}

/// Resolves link labels `doc#anchor` (`#anchor`: this document).
struct Resolve;

impl RewriteDocument for Resolve {
    async fn run(
        &self,
        doc: &mut Document,
        _: &mut DocumentOutput<Rewrite>,
        _: &Context,
    ) -> PluginResult<()> {
        for node in &mut doc.children {
            if let Node::Link(link) = node
                && let Some(target) = &mut link.target
                && let Some(label) = target.label.take()
            {
                let (document, anchor) = label.split_once('#').unwrap_or((&label, ""));
                target.document = (!document.is_empty()).then(|| document.to_owned());
                target.anchor = (!anchor.is_empty()).then(|| anchor.to_owned());
            }
        }
        Ok(())
    }
}

/// A safe fix removing the `TODO` at `i`; one more, unsafe, for `TODO!`.
fn fixes(text: &str, i: usize) -> Vec<Fix> {
    let edit = |text: &str| TextEdit {
        span: Span::new(i as u32, i as u32 + 4),
        text: text.into(),
    };
    let mut fixes = vec![Fix {
        message: "Remove it".into(),
        edits: vec![edit("")],
        safe: true,
    }];
    if text[i..].starts_with("TODO!") {
        fixes.push(Fix {
            message: "Make it DONE".into(),
            edits: vec![edit("DONE")],
            safe: false,
        });
    }
    fixes
}

/// Reports a `broken-link` at metadata `link_at`, in the build.
struct Links;

impl InspectDocument for Links {
    async fn run(&self, doc: &Document, out: &mut DocumentOutput, _: &Context) -> PluginResult<()> {
        if let Some(at) = doc.metadata.get("link_at").and_then(Value::as_u64) {
            out.diagnostic(Diagnostic {
                severity: Severity::Warning,
                message: "broken link".into(),
                code: Some("broken-link".into()),
                span: Some(Span::new(at as u32, at as u32 + 5)),
                ..Diagnostic::default()
            });
        }
        Ok(())
    }
}

/// How often [`Code`] ran.
static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Reports the `BAD` in `code.h`, which no parser takes, as it is on disk;
/// the code is `run-` and which run it is.
struct Code;

impl RunProject for Code {
    async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
        let dir = ctx.project().source_dir.clone().unwrap_or_default();
        let text = std::fs::read_to_string(Path::new(&dir).join("code.h")).unwrap_or_default();
        let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(at) = text.find("BAD") {
            out.diagnostic(Diagnostic {
                severity: Severity::Warning,
                message: "bad".into(),
                code: Some(format!("run-{run}")),
                source: Some("code.h".into()),
                span: Some(Span::new(at as u32, at as u32 + 3)),
                ..Diagnostic::default()
            });
        }
        Ok(())
    }
}

/// Signalled when [`Gate`] starts; releases it.
static ENTERED: tokio::sync::Notify = tokio::sync::Notify::const_new();
static RELEASE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Holds the build until [`RELEASE`].
struct Gate;

impl RunProject for Gate {
    async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
        ENTERED.notify_one();
        RELEASE.notified().await;
        Ok(())
    }
}

fn builtins() -> lsdocs_host::Builtins {
    lsdocs_host::Builtins::new()
        .with("resolve", || {
            Plugin::new("resolve", "0").hook(
                Hook::document("resolve", Stage::Draft).writes_all_nodes(),
                Resolve,
            )
        })
        .with("gate", || {
            Plugin::new("gate", "0").hook(Hook::project("gate", Stage::Draft), Gate)
        })
        .with("code", || {
            Plugin::new("code", "0").hook(Hook::project("code", Stage::Draft), Code)
        })
        .with("todo", || Plugin::new("todo", "0").parser(Todo))
        .with("links", || {
            Plugin::new("links", "0").hook(
                Hook::document("links", Stage::Draft).reads_metadata(&["link_at"]),
                Links,
            )
        })
}

const CONFIG: &str = "[[plugins]]\nname = \"todo\"\nbuiltin = \"todo\"\n\n\
                      [[plugins]]\nname = \"resolve\"\nbuiltin = \"resolve\"\n\n\
                      [[plugins]]\nname = \"links\"\nbuiltin = \"links\"\n";

/// A fresh directory for test `name`.
fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lsdocs-lsp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A project at `root`, with `files` under `docs/`.
fn project(root: &Path, files: &[(&str, &str)]) {
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join("lsdocs.toml"), CONFIG).unwrap();
    for (name, text) in files {
        std::fs::write(root.join("docs").join(name), text).unwrap();
    }
}

fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.trim_start_matches('/');
    format!("file:///{}", path.replace(' ', "%20"))
}

struct Client {
    reader: BufReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
    server: JoinHandle<Result<(), lsdocs_lsp::ServerError>>,
    next_id: i64,
    /// Notifications read while waiting for something else.
    pending: Vec<(String, Value)>,
    /// The server's requests, answered with `null`.
    requests: Vec<(String, Value)>,
}

impl Client {
    async fn start(root: &Path, capabilities: Value) -> (Self, Value) {
        let (client, server) = tokio::io::duplex(1 << 20);
        let (server_read, server_write) = tokio::io::split(server);
        let server = tokio::spawn(lsdocs_lsp::run(server_read, server_write, builtins()));
        let (read, writer) = tokio::io::split(client);
        let mut client = Self {
            reader: BufReader::new(read),
            writer,
            server,
            next_id: 0,
            pending: Vec::new(),
            requests: Vec::new(),
        };
        let result = client
            .request(
                "initialize",
                json!({
                    "processId": null,
                    "rootUri": uri(root),
                    "capabilities": capabilities,
                    "workspaceFolders": [{"uri": uri(root), "name": "ws"}],
                }),
            )
            .await;
        client.notify("initialized", json!({})).await;
        (client, result)
    }

    async fn notify(&mut self, method: &str, params: Value) {
        let message = Message::Notification {
            method: method.into(),
            params,
        };
        write_message(&mut self.writer, &message).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let answer = self.call(method, params).await;
        assert!(answer.is_ok(), "{method}: {answer:?}");
        answer.unwrap()
    }

    /// Sends a request; its result or error.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, ResponseError> {
        self.next_id += 1;
        let id = RequestId::Int(self.next_id);
        let message = Message::Request {
            id: id.clone(),
            method: method.into(),
            params,
        };
        write_message(&mut self.writer, &message).await.unwrap();
        loop {
            match self.read().await {
                Message::Response {
                    id: got,
                    result,
                    error,
                } if got == id => {
                    return match error {
                        Some(e) => Err(e),
                        None => Ok(result.unwrap_or(Value::Null)),
                    };
                }
                Message::Notification { method, params } => self.pending.push((method, params)),
                Message::Request { id, method, params } => {
                    self.requests.push((method, params));
                    self.answer(id).await;
                }
                Message::Response { .. } => {}
            }
        }
    }

    async fn answer(&mut self, id: RequestId) {
        let message = Message::Response {
            id,
            result: Some(Value::Null),
            error: None,
        };
        write_message(&mut self.writer, &message).await.unwrap();
    }

    async fn read(&mut self) -> Message {
        let read =
            tokio::time::timeout(Duration::from_secs(20), read_message(&mut self.reader)).await;
        assert!(read.is_ok(), "the server answers");
        read.unwrap().unwrap().unwrap()
    }

    /// The next notification `method` (from those read already first),
    /// or `None` after `wait`.
    async fn notification(&mut self, method: &str, wait: Duration) -> Option<Value> {
        if let Some(i) = self.pending.iter().position(|(m, _)| m == method) {
            return Some(self.pending.remove(i).1);
        }
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let message = tokio::time::timeout_at(deadline, read_message(&mut self.reader)).await;
            match message.ok()?.unwrap().unwrap() {
                Message::Notification { method: m, params } if m == method => return Some(params),
                Message::Notification { method, params } => self.pending.push((method, params)),
                Message::Request { id, method, params } => {
                    self.requests.push((method, params));
                    self.answer(id).await;
                }
                Message::Response { .. } => {}
            }
        }
    }

    /// Waits for a `publishDiagnostics` for `uri` whose diagnostics pass
    /// `check`; publishes for other files are kept.
    async fn published(&mut self, uri: &str, check: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let mut others = Vec::new();
        let found = loop {
            let params = self
                .notification("textDocument/publishDiagnostics", Duration::from_secs(20))
                .await;
            assert!(params.is_some(), "no publish for {uri} passing the check");
            let params = params.unwrap();
            let list = params["diagnostics"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if params["uri"] == uri && check(&list) {
                break list;
            }
            others.push(params);
        };
        // Keep what was skipped for later waits, in order.
        let rest = std::mem::take(&mut self.pending);
        self.pending = others
            .into_iter()
            .map(|p| ("textDocument/publishDiagnostics".to_owned(), p))
            .chain(rest)
            .collect();
        found
    }

    async fn open(&mut self, path: &Path, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri(path), "languageId": "plaintext", "version": 1, "text": text}}),
        )
        .await;
    }

    async fn change(&mut self, path: &Path, version: i32, changes: Value) {
        self.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": uri(path), "version": version}, "contentChanges": changes}),
        )
        .await;
    }

    async fn stop(mut self) -> Result<(), lsdocs_lsp::ServerError> {
        assert_eq!(self.request("shutdown", Value::Null).await, Value::Null);
        self.notify("exit", Value::Null).await;
        tokio::time::timeout(Duration::from_secs(20), self.server)
            .await
            .unwrap()
            .unwrap()
    }
}

fn codes(list: &[Value]) -> Vec<&str> {
    list.iter().filter_map(|d| d["code"].as_str()).collect()
}

#[tokio::test]
async fn lifecycle() {
    let root = dir("lifecycle");
    let (client, result) = Client::start(&root, json!({})).await;
    let caps = &result["capabilities"];
    assert_eq!(caps["positionEncoding"], "utf-16");
    assert_eq!(caps["textDocumentSync"]["change"], 2);
    assert_eq!(caps["textDocumentSync"]["openClose"], true);
    assert!(caps["textDocumentSync"]["save"].is_object());
    assert_eq!(
        caps["completionProvider"]["triggerCharacters"],
        json!([".", " ", ":", "{"])
    );
    assert_eq!(caps["hoverProvider"], true);
    assert_eq!(caps["definitionProvider"], true);
    assert_eq!(
        caps["codeActionProvider"]["codeActionKinds"],
        json!(["quickfix", "source.fixAll.lsdocs"])
    );
    assert!(client.stop().await.is_ok());

    let (client, result) = Client::start(
        &root,
        json!({"general": {"positionEncodings": ["utf-8", "utf-16"]}}),
    )
    .await;
    assert_eq!(result["capabilities"]["positionEncoding"], "utf-8");
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn typing_publishes_parse_diagnostics() {
    let root = dir("typing");
    project(&root, &[("a.txt", "a TODO\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "a TODO\n").await;
    let list = client.published(&uri(&a), |l| codes(l) == ["todo"]).await;
    assert_eq!(
        list[0]["range"]["start"],
        json!({"line": 0, "character": 2})
    );
    assert_eq!(list[0]["source"], "lsdocs");
    client.change(&a, 2, json!([{"text": "done\n"}])).await;
    client.published(&uri(&a), <[Value]>::is_empty).await;
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn save_publishes_build_diagnostics() {
    let root = dir("save");
    project(&root, &[("a.txt", "one\n[[x]]\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "one\n[[x]]\n").await;
    client
        .notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri(&a)}}),
        )
        .await;
    let list = client
        .published(&uri(&a), |l| codes(l) == ["broken-link"])
        .await;
    assert_eq!(
        list[0]["range"]["start"],
        json!({"line": 1, "character": 0})
    );
    // Typing above it moves it down a line.
    let edit = json!([{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "text": "new\n"}]);
    client.change(&a, 2, edit).await;
    let list = client
        .published(&uri(&a), |l| {
            codes(l) == ["broken-link"] && l[0]["range"]["start"]["line"] == 2
        })
        .await;
    assert_eq!(list[0]["range"]["end"], json!({"line": 2, "character": 5}));
    // Several changes in one message, in order: a line above, then into
    // the link (now on line 3), which drops it until the next build.
    let at = |line: u32, c: u32| json!({"line": line, "character": c});
    let edits = json!([
        {"range": {"start": at(0, 0), "end": at(0, 0)}, "text": "a\n"},
        {"range": {"start": at(3, 2), "end": at(3, 3)}, "text": "y"},
    ]);
    client.change(&a, 3, edits).await;
    client.published(&uri(&a), |l| l.is_empty()).await;
    assert!(client.stop().await.is_ok());
}

/// A build reads a file that is not a document from disk: what it finds
/// there is shown where that is in the editor's unsaved text.
#[tokio::test]
async fn build_diagnostics_in_an_unsaved_source_file() {
    let root = dir("unsaved-source");
    project(&root, &[("a.txt", "one\n"), ("code.h", "x\nBAD y\n")]);
    let config = format!("{CONFIG}\n[[plugins]]\nname = \"code\"\nbuiltin = \"code\"\n");
    std::fs::write(root.join("lsdocs.toml"), config).unwrap();
    let (a, code) = (root.join("docs/a.txt"), root.join("docs/code.h"));
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "one\n").await;
    client.open(&code, "x\nBAD y\n").await;
    let at = |line: u32, c: u32| json!({"line": line, "character": c});
    let list = client.published(&uri(&code), |l| l.len() == 1).await;
    assert_eq!(list[0]["range"]["start"], at(1, 0));
    let before = list[0]["code"].clone();
    let edit = json!([{"range": {"start": at(0, 0), "end": at(0, 0)}, "text": "new\nlines\n"}]);
    client.change(&code, 2, edit).await;
    // Twice: the edit is before the last build then.
    let mut last = before;
    for _ in 0..2 {
        client
            .notify(
                "textDocument/didSave",
                json!({"textDocument": {"uri": uri(&a)}}),
            )
            .await;
        let list = client
            .published(&uri(&code), |l| l.len() == 1 && l[0]["code"] != last)
            .await;
        assert_eq!(list[0]["range"]["start"], at(3, 0), "{list:?}");
        assert_eq!(list[0]["range"]["end"], at(3, 3), "{list:?}");
        last = list[0]["code"].clone();
    }
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn no_project_is_quiet() {
    let root = dir("none");
    std::fs::write(root.join("a.txt"), "TODO").unwrap();
    let a = root.join("a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "TODO").await;
    let list = client
        .request(
            "textDocument/completion",
            json!({"textDocument": {"uri": uri(&a)}, "position": {"line": 0, "character": 0}}),
        )
        .await;
    assert_eq!(list["items"], json!([]));
    let published = client
        .notification(
            "textDocument/publishDiagnostics",
            Duration::from_millis(800),
        )
        .await;
    assert!(published.is_none(), "{published:?}");
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn bad_config_is_reported() {
    let root = dir("bad-config");
    project(&root, &[("a.txt", "a")]);
    std::fs::write(root.join("lsdocs.toml"), "[[plugins]]\nname = 1\n").unwrap();
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&root.join("docs/a.txt"), "a").await;
    let shown = client
        .notification("window/showMessage", Duration::from_secs(20))
        .await;
    assert!(shown.is_some());
    client
        .published(&uri(&root.join("lsdocs.toml")), |l| !l.is_empty())
        .await;
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn config_problem_outlasts_builds() {
    let root = dir("config-outlasts");
    project(&root, &[("a.txt", "[[x]]\n")]);
    let a = root.join("docs/a.txt");
    let config = uri(&root.join("lsdocs.toml"));
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "[[x]]\n").await;
    client
        .published(&uri(&a), |l| codes(l) == ["broken-link"])
        .await;
    // Broken while the session runs: the server polls and reports it.
    std::fs::write(root.join("lsdocs.toml"), "[[plugins]]\nname = 1\n").unwrap();
    client.published(&config, |l| !l.is_empty()).await;
    client.pending.clear();
    // A build with the last good session leaves the problem in place.
    client
        .notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri(&a)}}),
        )
        .await;
    let mut built = false;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        let Some(params) = client
            .notification("textDocument/publishDiagnostics", left)
            .await
        else {
            break;
        };
        built |= params["uri"] == uri(&a);
        if params["uri"] == config {
            assert_ne!(
                params["diagnostics"],
                json!([]),
                "the config problem was cleared"
            );
        }
    }
    assert!(built, "the save built");
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn stale_parse_is_dropped() {
    let root = dir("stale");
    project(&root, &[("a.txt", "x\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "x\n").await;
    // Its parse starts after the debounce and takes 400 ms...
    client.change(&a, 2, json!([{"text": "SLOW TODO\n"}])).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    // ...this one's finishes first.
    client.change(&a, 3, json!([{"text": "TODO TODO\n"}])).await;
    client.published(&uri(&a), |l| l.len() == 2).await;
    // Only what comes after it counts.
    client.pending.clear();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(900);
    while let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        let Some(params) = client
            .notification("textDocument/publishDiagnostics", left)
            .await
        else {
            break;
        };
        if params["uri"] == uri(&a) {
            assert_eq!(
                params["diagnostics"].as_array().unwrap().len(),
                2,
                "{params}"
            );
        }
    }
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn two_projects() {
    let root = dir("two");
    project(
        &root.join("one"),
        &[("a.txt", "TODO\n"), ("b.txt", "b TODO\n")],
    );
    project(&root.join("two"), &[("a.txt", "fine\n")]);
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&root.join("one/docs/a.txt"), "TODO\n").await;
    client.open(&root.join("two/docs/a.txt"), "fine\n").await;
    // A closed file of project one, from its build.
    client
        .published(&uri(&root.join("one/docs/b.txt")), |l| codes(l) == ["todo"])
        .await;
    client
        .published(&uri(&root.join("one/docs/a.txt")), |l| codes(l) == ["todo"])
        .await;
    let pending = std::mem::take(&mut client.pending);
    for (_, params) in &pending {
        if params["uri"] == uri(&root.join("two/docs/a.txt")) {
            assert_eq!(params["diagnostics"], json!([]));
        }
    }
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn code_actions_from_fixes() {
    let root = dir("actions");
    project(&root, &[("a.txt", "x\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "TODO a TODO!\n").await;
    client.published(&uri(&a), |l| l.len() == 2).await;
    let actions = client
        .request(
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": uri(&a)},
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 12}},
                "context": {"diagnostics": []},
            }),
        )
        .await;
    let actions = actions.as_array().unwrap();
    let quick: Vec<&str> = actions
        .iter()
        .filter(|a| a["kind"] == "quickfix")
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert_eq!(quick, ["Remove it", "Remove it", "Make it DONE"]);
    let first = actions.iter().find(|a| a["kind"] == "quickfix").unwrap();
    assert_eq!(first["diagnostics"][0]["code"], "todo");
    let all: Vec<&Value> = actions
        .iter()
        .filter(|a| a["kind"] == "source.fixAll.lsdocs")
        .collect();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["title"], "Fix all safe lint problems");
    let range = |s: u32, e: u32| json!({"start": {"line": 0, "character": s}, "end": {"line": 0, "character": e}});
    assert_eq!(
        all[0]["edit"]["changes"][uri(&a)],
        json!([{"range": range(0, 4), "newText": ""}, {"range": range(7, 11), "newText": ""}])
    );
    // Asked for fix-all only.
    let only = client
        .request(
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": uri(&a)},
                "range": range(0, 0),
                "context": {"diagnostics": [], "only": ["source.fixAll"]},
            }),
        )
        .await;
    assert_eq!(only.as_array().unwrap().len(), 1);
    // Typed before the findings, asked again before the parse is due (fix
    // on save): the edits follow the text.
    client
        .change(&a, 2, json!([{"range": range(0, 0), "text": "xy"}]))
        .await;
    let again = client
        .request(
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": uri(&a)},
                "range": range(0, 0),
                "context": {"diagnostics": [], "only": ["source.fixAll"]},
            }),
        )
        .await;
    assert_eq!(
        again[0]["edit"]["changes"][uri(&a)],
        json!([{"range": range(2, 6), "newText": ""}, {"range": range(9, 13), "newText": ""}])
    );
    assert!(client.stop().await.is_ok());
}

async fn complete(client: &mut Client, path: &Path, line: u32, character: u32) -> Value {
    client
        .request(
            "textDocument/completion",
            json!({"textDocument": {"uri": uri(path)}, "position": {"line": line, "character": character}}),
        )
        .await
}

#[tokio::test]
async fn completion_with_descriptions() {
    let root = dir("completion");
    project(&root, &[("a.txt", "x\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "x\n").await;
    client.published(&uri(&a), |_| true).await;
    client
        .change(
            &a,
            2,
            json!([{"text": "x\n.. no\nsee :kb\n.. note::\n   :cl\n"}]),
        )
        .await;
    let list = complete(&mut client, &a, 1, 5).await;
    let note = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "note")
        .cloned()
        .unwrap_or_default();
    assert_eq!(note["kind"], 3);
    // Replaces what was typed: clients' word patterns stop at `-` and `:`.
    let at = |line: u32, s: u32, e: u32| json!({"start": {"line": line, "character": s}, "end": {"line": line, "character": e}});
    assert_eq!(
        note["textEdit"],
        json!({"range": at(1, 3, 5), "newText": "note"})
    );
    assert_eq!(
        note["detail"],
        "0 required, 0 optional argument(s); content: blocks"
    );
    let roles = complete(&mut client, &a, 2, 7).await;
    assert_eq!(roles["items"][0]["label"], "kbd");
    assert_eq!(roles["items"][0]["documentation"]["value"], "A key.");
    assert_eq!(roles["items"][0]["textEdit"]["range"], at(2, 5, 7));
    let options = complete(&mut client, &a, 4, 6).await;
    assert_eq!(options["items"][0]["label"], "class");
    assert_eq!(options["items"][0]["detail"], "a value (may be empty)");
    assert_eq!(
        options["items"][0]["documentation"]["value"],
        "Classes to add."
    );
    let none = complete(&mut client, &a, 0, 1).await;
    assert_eq!(none["items"], json!([]));
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn hover_shows_description() {
    let root = dir("hover");
    project(&root, &[("a.txt", "x\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, ".. note:: hi\n").await;
    client.published(&uri(&a), |_| true).await;
    let hover = client
        .request(
            "textDocument/hover",
            json!({"textDocument": {"uri": uri(&a)}, "position": {"line": 0, "character": 4}}),
        )
        .await;
    let text = hover["contents"]["value"].as_str().unwrap_or_default();
    assert!(text.starts_with("**note** (directive)"), "{hover}");
    assert!(text.contains("content: blocks"), "{hover}");
    assert!(text.ends_with("A note."), "{hover}");
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn completion_during_a_build() {
    let root = dir("during-build");
    project(&root, &[("a.txt", "x\n")]);
    std::fs::write(
        root.join("lsdocs.toml"),
        format!("{CONFIG}\n[[plugins]]\nname = \"gate\"\nbuiltin = \"gate\"\n"),
    )
    .unwrap();
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, ".. \n").await;
    let entered = tokio::time::timeout(Duration::from_secs(20), ENTERED.notified()).await;
    assert!(entered.is_ok(), "the build reaches the gate");
    let list = tokio::time::timeout(Duration::from_secs(5), complete(&mut client, &a, 0, 3)).await;
    assert!(list.is_ok(), "completion answers during the build");
    assert_eq!(list.unwrap()["items"][0]["label"], "note");
    RELEASE.notify_one();
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn definition_across_documents() {
    let root = dir("definition");
    let a_text = "see <<b.txt#intro>> and <<nowhere>>\n";
    project(
        &root,
        &[("a.txt", a_text), ("b.txt", "text\n# intro\nmore\n")],
    );
    let (a, b) = (root.join("docs/a.txt"), root.join("docs/b.txt"));
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, a_text).await;
    let at = |character: u32| json!({"textDocument": {"uri": uri(&a)}, "position": {"line": 0, "character": character}});
    // After the first build.
    let mut found = Value::Null;
    for _ in 0..100 {
        found = client.request("textDocument/definition", at(8)).await;
        if !found.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(found["uri"], uri(&b), "{found}");
    assert_eq!(found["range"]["start"], json!({"line": 1, "character": 0}));
    // An unresolved label, and plain text.
    assert_eq!(
        client.request("textDocument/definition", at(28)).await,
        Value::Null
    );
    assert_eq!(
        client.request("textDocument/definition", at(1)).await,
        Value::Null
    );
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn bad_messages_are_answered() {
    let root = dir("bad-messages");
    project(&root, &[("a.txt", "x\n")]);
    let (mut client, _) = Client::start(&root, json!({})).await;
    // Not JSON-RPC, though framed: a parse error, and the server goes on.
    client
        .writer
        .write_all(b"Content-Length: 5\r\n\r\n{bad}")
        .await
        .unwrap();
    let answer = client.read().await;
    assert!(
        matches!(&answer, Message::Response { id: RequestId::Null, error: Some(e), .. } if e.code == -32700),
        "{answer:?}"
    );
    let again = client.call("initialize", json!({"capabilities": {}})).await;
    assert_eq!(again.map_err(|e| e.code), Err(-32600));
    let bad = client
        .call("textDocument/hover", json!({"textDocument": 1}))
        .await;
    assert_eq!(bad.map_err(|e| e.code), Err(-32602));
    let a = root.join("docs/a.txt");
    client.open(&a, "x\n").await;
    let none = complete(&mut client, &a, 0, 1).await;
    assert_eq!(none["items"], json!([]));
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn parse_of_a_closed_document_is_dropped() {
    let root = dir("closed-pending");
    project(&root, &[("a.txt", "x\n")]);
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    // Its parse starts after the debounce and takes 400 ms...
    client.open(&a, "SLOW TODO\n").await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    // ... closed and opened again at the same version meanwhile.
    client
        .notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri(&a)}}),
        )
        .await;
    client.open(&a, "x\n").await;
    client.pending.clear();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1200);
    while let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        let Some(params) = client
            .notification("textDocument/publishDiagnostics", left)
            .await
        else {
            break;
        };
        if params["uri"] == uri(&a) {
            assert_eq!(
                params["diagnostics"],
                json!([]),
                "a stale parse was published"
            );
        }
    }
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn config_watch_is_registered_once() {
    let root = dir("watch-once");
    project(&root, &[("a.txt", "x\n")]);
    let a = root.join("docs/a.txt");
    let caps = json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}});
    let (mut client, _) = Client::start(&root, caps).await;
    client.open(&a, "x\n").await;
    client.published(&uri(&a), |_| true).await;
    // The same files after a restart: nothing to register again.
    client
        .notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes": [{"uri": uri(&root.join("lsdocs.toml")), "type": 2}]}),
        )
        .await;
    client.published(&uri(&a), |_| true).await;
    let count =
        |client: &Client, method: &str| client.requests.iter().filter(|(m, _)| m == method).count();
    assert_eq!(count(&client, "client/registerCapability"), 1);
    assert_eq!(count(&client, "client/unregisterCapability"), 0);
    assert!(client.stop().await.is_ok());
}

#[tokio::test]
async fn plugin_start_failure_keeps_the_server_up() {
    let root = dir("plugin-fails");
    project(&root, &[("a.txt", "a")]);
    std::fs::write(
        root.join("lsdocs.toml"),
        "[[plugins]]\nname = \"gone\"\ncommand = [\"lsdocs-no-such-plugin\"]\n",
    )
    .unwrap();
    let a = root.join("docs/a.txt");
    let (mut client, _) = Client::start(&root, json!({})).await;
    client.open(&a, "a").await;
    client
        .published(&uri(&root.join("lsdocs.toml")), |l| !l.is_empty())
        .await;
    // Still answering, with nothing to offer.
    let none = complete(&mut client, &a, 0, 1).await;
    assert_eq!(none["items"], json!([]));
    let hover = client
        .request(
            "textDocument/hover",
            json!({"textDocument": {"uri": uri(&a)}, "position": {"line": 0, "character": 0}}),
        )
        .await;
    assert_eq!(hover, Value::Null);
    assert!(client.stop().await.is_ok());
}
