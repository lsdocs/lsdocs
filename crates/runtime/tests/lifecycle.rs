//! Plugins as real child processes: this test binary runs itself as one
//! (the `plugin_process` test, which does nothing unless the host started
//! it with a pipe to connect to).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};

use lsdocs_config::{Command, Config, Launch, Transport};
use lsdocs_plugin_sdk::{Context, Parser, Plugin, PluginResult};
use lsdocs_protocol::doctree::Document;
use lsdocs_protocol::{InitializeParams, ParseParams, ParseResult};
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

/// The plugin side, when this binary was started as a plugin.
#[test]
fn plugin_process() {
    if std::env::var_os(lsdocs_rpc::transport::pipe::ENV_VAR).is_none() {
        return;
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
            command: Command::Program {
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
    }
}

fn config(plugins: Vec<lsdocs_config::Plugin>) -> Config {
    Config {
        title: None,
        base_url: None,
        source_dir: "docs".into(),
        output_dir: "site".into(),
        plugins,
    }
}

async fn start(root: &Path, plugins: Vec<lsdocs_config::Plugin>) -> Plugins {
    Plugins::start(
        &config(plugins),
        InitializeParams::default(),
        root,
        &Builtins::new(),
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
