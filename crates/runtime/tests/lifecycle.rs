//! Plugins as real child processes: this test binary runs itself as one
//! (the `plugin_process` test, which does nothing unless the host started
//! it with a pipe to connect to).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};

use lsdocs_config::{Command, Config, Launch, Transport};
use lsdocs_plugin_sdk::protocol::Stage;
use lsdocs_plugin_sdk::{
    Context, DocumentOutput, Hook, InspectDocument, Kind, Parser, Plugin, PluginResult,
    ProjectOutput, RunProject,
};
use lsdocs_protocol::doctree::{Document, Value};
use lsdocs_protocol::{
    CollectionParams, Entry, FormatInfo, HookDocumentParams, HookProjectParams, HostParseParams,
    InitializeParams, ParseParams, ParseResult,
};
use lsdocs_runtime::{Builtins, PluginError, Plugins};

/// Exits with status 3 when asked to parse text containing `EXIT`.
struct ExitsOnParse;

impl Parser for ExitsOnParse {
    fn extensions(&self) -> Vec<String> {
        vec!["txt".into()]
    }

    async fn parse(&self, params: ParseParams, _ctx: &Context) -> PluginResult<ParseResult> {
        if params.text.contains("EXIT") {
            std::process::exit(3);
        }
        Ok(ParseResult {
            document: Document::new(params.source),
            ..ParseResult::default()
        })
    }
}

/// Parses `ask` files by asking the host to parse their text as `txt`.
struct Asks;

impl Parser for Asks {
    fn extensions(&self) -> Vec<String> {
        vec!["ask".into()]
    }

    async fn parse(&self, params: ParseParams, ctx: &Context) -> PluginResult<ParseResult> {
        ctx.host_parse(HostParseParams {
            extension: "txt".into(),
            source: params.source,
            text: params.text,
            ..HostParseParams::default()
        })
        .await
    }
}

/// Parses nothing: an in-process plugin that is never revived.
struct Quiet;

impl Parser for Quiet {
    fn extensions(&self) -> Vec<String> {
        vec!["quiet".into()]
    }

    async fn parse(&self, params: ParseParams, _ctx: &Context) -> PluginResult<ParseResult> {
        Ok(ParseResult {
            document: Document::new(params.source),
            ..ParseResult::default()
        })
    }
}

/// Sets the metadata key `marked` on every document it is sent.
struct Mark;

impl InspectDocument for Mark {
    async fn run(
        &self,
        _doc: &Document,
        out: &mut DocumentOutput,
        _ctx: &Context,
    ) -> PluginResult<()> {
        out.set_metadata("marked", true)
    }
}

impl RunProject for Mark {
    async fn run(&self, out: &mut ProjectOutput, _ctx: &Context) -> PluginResult<()> {
        out.document(Document::new("generated.md"));
        Ok(())
    }
}

/// The hooks of the `marks` builtin.
fn marks() -> Plugin {
    Plugin::new("marks", "0")
        .hook(
            Hook::document("mark", Stage::Layout)
                .reads_metadata(&["title"])
                .writes_metadata(&["marked"]),
            Mark,
        )
        .hook(
            Hook::document("headings", Stage::Layout)
                .reads_nodes([Kind::Heading])
                .writes_metadata(&["headings"]),
            Mark,
        )
        .hook(
            Hook::project("generate", Stage::Draft).writes_documents(),
            Mark,
        )
}

/// Written by `first/a` and read by `second/b` at the same stage and
/// priority: a startup error, since config order may not decide it.
const SHARED: lsdocs_plugin_sdk::Collection<String> = lsdocs_plugin_sdk::Collection::new("shared");

fn builtins() -> Builtins {
    Builtins::new()
        .with("asks", || Plugin::new("asks", "0").parser(Asks))
        .with("quiet", || Plugin::new("quiet", "0").parser(Quiet))
        .with("marks", marks)
        .with("first", || {
            Plugin::new("first", "0").hook(Hook::document("a", Stage::Layout).writes(&SHARED), Mark)
        })
        .with("second", || {
            Plugin::new("second", "0").hook(Hook::document("b", Stage::Layout).reads(&SHARED), Mark)
        })
}

fn builtin_entry(name: &str) -> lsdocs_config::Plugin {
    lsdocs_config::Plugin {
        name: name.into(),
        launch: Launch::Builtin { name: name.into() },
        files: Vec::new(),
        overrides: Vec::new(),
    }
}

/// The plugin side, when this binary was started as a plugin.
#[test]
fn plugin_process() {
    if std::env::var_os(lsdocs_rpc::transport::pipe::ENV_VAR).is_none() {
        return;
    }
    // The host runs plugins in their root: a `fail-start` file there makes
    // this one exit before it connects.
    if Path::new("fail-start").exists() {
        std::process::exit(1);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let plugin = Plugin::new("exits", "0").parser(ExitsOnParse);
    runtime.block_on(lsdocs_plugin_sdk::serve(plugin)).unwrap();
}

/// A fresh directory for one test's plugins to run in.
fn root(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lsdocs-runtime-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The config entry running this binary as the `exits` plugin.
fn exits_entry() -> lsdocs_config::Plugin {
    let exe = std::env::current_exe().unwrap();
    lsdocs_config::Plugin {
        name: "exits".into(),
        launch: Launch::External {
            command: Command {
                program: exe.to_string_lossy().into_owned(),
                args: vec![
                    "--exact".into(),
                    "plugin_process".into(),
                    "--nocapture".into(),
                ],
            },
            transport: Transport::Pipe,
        },
        files: Vec::new(),
        overrides: Vec::new(),
    }
}

fn config(plugins: Vec<lsdocs_config::Plugin>) -> Config {
    Config {
        name: None,
        version: None,
        title: None,
        base_url: None,
        source_dir: "docs".into(),
        output_dir: "site".into(),
        versioning: None,
        plugins,
    }
}

async fn start(root: &Path, plugins: Vec<lsdocs_config::Plugin>) -> Plugins {
    Plugins::start(
        &config(plugins),
        InitializeParams::default(),
        root,
        &builtins(),
        &["html".to_owned()],
        false,
    )
    .await
    .unwrap()
}

fn params(source: &str, text: &str) -> ParseParams {
    ParseParams {
        source: source.into(),
        text: text.into(),
        ..ParseParams::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_that_exits_mid_request_is_died_with_its_status() {
    let root = root("died");
    let plugins = start(&root, vec![exits_entry()]).await;
    let err = plugins.clients()[0]
        .parse(params("a.txt", "EXIT"))
        .await
        .unwrap_err();
    match &err {
        PluginError::Died {
            plugin,
            phase,
            source_file,
            status,
        } => {
            assert_eq!(
                (plugin.as_str(), phase.as_str(), source_file.as_str()),
                ("exits", "parse", "a.txt")
            );
            assert_eq!(status.and_then(|s| s.code()), Some(3));
        }
        other => panic!("not Died: {other}"),
    }
    assert!(
        err.to_string().starts_with("plugin `exits` exited ("),
        "{err}"
    );
    assert!(!plugins.clients()[0].is_alive());
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_requests_all_report_died() {
    let root = root("parallel");
    let plugins = start(&root, vec![exits_entry()]).await;
    let client = &plugins.clients()[0];
    let results = futures_util::future::join_all(
        (0..8).map(|i| client.parse(params(&format!("{i}.txt"), "EXIT"))),
    )
    .await;
    assert!(
        results
            .iter()
            .all(|r| matches!(r, Err(PluginError::Died { .. }))),
        "{results:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn revive_restarts_only_dead_remote_plugins() {
    let root = root("revive");
    let mut plugins = start(&root, vec![builtin_entry("quiet"), exits_entry()]).await;
    assert_eq!(plugins.revive().await.unwrap(), Vec::<String>::new());
    let _ = plugins.clients()[1].parse(params("a.txt", "EXIT")).await;
    assert_eq!(plugins.revive().await.unwrap(), ["exits"]);
    assert!(plugins.clients().iter().all(|c| c.is_alive()));
    plugins.clients()[1]
        .parse(params("a.txt", "fine"))
        .await
        .unwrap();
    plugins.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revive_reregisters_for_host_parse() {
    let root = root("reregister");
    let mut plugins = start(&root, vec![exits_entry(), builtin_entry("asks")]).await;
    let _ = plugins.clients()[0].parse(params("a.txt", "EXIT")).await;
    plugins.revive().await.unwrap();
    plugins.clients()[1]
        .parse(params("b.ask", "fine"))
        .await
        .unwrap();
    plugins.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revive_failure_is_retried_next_time() {
    let root = root("retry");
    let mut plugins = start(&root, vec![exits_entry()]).await;
    let marker = root.join("fail-start");
    std::fs::write(&marker, "").unwrap();
    let _ = plugins.clients()[0].parse(params("a.txt", "EXIT")).await;
    let failed = plugins.revive().await;
    assert!(
        matches!(failed, Err(PluginError::Handshake { .. })),
        "{failed:?}"
    );
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(plugins.revive().await.unwrap(), ["exits"]);
    plugins.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn revive_after_a_failed_restart_starts_every_plugin() {
    let root = root("failed-restart");
    let mut plugins = start(&root, vec![exits_entry()]).await;
    let marker = root.join("fail-start");
    std::fs::write(&marker, "").unwrap();
    let mut init = InitializeParams::default();
    init.project.files = vec!["new.txt".into()];
    assert!(plugins.restart(init).await.is_err());
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(plugins.revive().await.unwrap(), ["exits"]);
    assert_eq!(plugins.clients().len(), 1);
    plugins.stop().await;
}

/// A Python interpreter: `LSDOCS_PYTHON`, else `python3` or `python`.
fn python() -> Option<String> {
    let candidates = std::env::var("LSDOCS_PYTHON")
        .into_iter()
        .chain(["python3".to_owned(), "python".to_owned()]);
    candidates.into_iter().find(|p| {
        std::process::Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_connection_to_a_live_plugin_is_a_request_error() {
    let Some(python) = python() else {
        eprintln!("skipped: no Python found");
        return;
    };
    let root = root("bad-frame");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/bad_frame.py");
    let entry = lsdocs_config::Plugin {
        name: "bad".into(),
        launch: Launch::External {
            command: Command {
                program: python,
                args: vec![script.to_string_lossy().into_owned()],
            },
            transport: Transport::Stdio,
        },
        files: Vec::new(),
        overrides: Vec::new(),
    };
    let plugins = start(&root, vec![entry]).await;
    let err = plugins.clients()[0]
        .parse(params("a.txt", "x"))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Request { .. }), "{err}");
    assert!(!plugins.clients()[0].is_alive());
}

#[tokio::test(flavor = "multi_thread")]
async fn hook_document_in_process() {
    let root = root("hook-in-process");
    let plugins = start(&root, vec![builtin_entry("marks")]).await;
    let client = &plugins.clients()[0];
    let result = client
        .hook_document(HookDocumentParams {
            hook: "mark".into(),
            document: Document::new("a.md"),
            format: FormatInfo::default(),
        })
        .await
        .unwrap();
    assert_eq!(
        result.metadata.unwrap().get("marked"),
        Some(&Value::Bool(true))
    );
    let project = client
        .hook_project(HookProjectParams {
            hook: "generate".into(),
            format: FormatInfo::default(),
        })
        .await
        .unwrap();
    assert_eq!(project.documents.len(), 1);
    let err = client
        .hook_document(HookDocumentParams {
            hook: "nope".into(),
            document: Document::new("a.md"),
            format: FormatInfo::default(),
        })
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Request { .. }), "{err}");
    assert!(err.to_string().contains("nope"), "{err}");

    // `mark` reads no node kind, so it wants every document; `headings`
    // only documents with a heading.
    let doc = Document::new("a.md");
    assert!(client.hook_wants("mark", &doc));
    assert!(!client.hook_wants("headings", &doc));
    assert!(!client.hook_wants("nope", &doc));

    let labels: Vec<_> = plugins.plans()[0]
        .graph
        .order
        .iter()
        .map(|&h| plugins.plans()[0].graph.label(h))
        .collect();
    assert_eq!(labels, ["marks/generate", "marks/mark", "marks/headings"]);
    plugins.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn graph_error_fails_start() {
    let root = root("graph-error");
    let err = Plugins::start(
        &config(vec![builtin_entry("first"), builtin_entry("second")]),
        InitializeParams::default(),
        &root,
        &builtins(),
        &["html".to_owned()],
        false,
    )
    .await
    .err()
    .unwrap();
    let message = err.to_string();
    assert!(
        message.contains("first/a") && message.contains("second/b"),
        "{message}"
    );
}

/// The config entry running `tests/plugins/hooks.py` with `args`.
fn hooks_entry(python: String, args: &[&str]) -> lsdocs_config::Plugin {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/hooks.py");
    let mut all = vec![script.to_string_lossy().into_owned()];
    all.extend(args.iter().map(|a| (*a).to_owned()));
    lsdocs_config::Plugin {
        name: "hooks".into(),
        launch: Launch::External {
            command: Command {
                program: python,
                args: all,
            },
            transport: Transport::Stdio,
        },
        files: Vec::new(),
        overrides: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn collection_then_hook_remote() {
    let Some(python) = python() else {
        eprintln!("skipped: no Python found");
        return;
    };
    let root = root("collection-remote");
    let plugins = start(&root, vec![hooks_entry(python, &[])]).await;
    let client = &plugins.clients()[0];
    client
        .send_collection(CollectionParams {
            name: "greeting".into(),
            entries: vec![Entry {
                from: "test".into(),
                source: None,
                value: Value::from("hello"),
            }],
            format: FormatInfo::default(),
        })
        .await
        .unwrap();
    let result = client
        .hook_document(HookDocumentParams {
            hook: "echo".into(),
            document: Document::new("a.md"),
            format: FormatInfo::default(),
        })
        .await
        .unwrap();
    assert_eq!(
        result.metadata.unwrap().get("echo"),
        Some(&Value::from("hello"))
    );
    assert_eq!(plugins.plans()[0].graph.order.len(), 1);
    plugins.stop().await;
}

#[tokio::test]
async fn an_invalid_format_name_fails_start() {
    let Some(python) = python() else {
        eprintln!("skipped: no Python found");
        return;
    };
    let root = root("format-name");
    let err = Plugins::start(
        &config(vec![hooks_entry(python, &["--format", "../up"])]),
        InitializeParams::default(),
        &root,
        &builtins(),
        &["html".to_owned()],
        false,
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(err, PluginError::Handshake { .. }), "{err}");
    let message = err.to_string();
    assert!(
        message.contains("`hooks`") && message.contains("format name `../up`"),
        "{message}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_hook_ids_fail_start() {
    let Some(python) = python() else {
        eprintln!("skipped: no Python found");
        return;
    };
    let root = root("duplicate-hooks");
    let err = Plugins::start(
        &config(vec![hooks_entry(python, &["--duplicate"])]),
        InitializeParams::default(),
        &root,
        &builtins(),
        &["html".to_owned()],
        false,
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(err, PluginError::Handshake { .. }), "{err}");
    let message = err.to_string();
    assert!(
        message.contains("`hooks`") && message.contains("`echo`"),
        "{message}"
    );
}
