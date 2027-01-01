//! `host/render`: a renderer's nodes drawn by other plugins. This test
//! binary also runs itself as a plugin (see `plugin_process`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lsdocs_config::{Command, Config, Launch, Transport};
use lsdocs_plugin_sdk::draw::{Draw, Drawing};
use lsdocs_plugin_sdk::{Context, Plugin, PluginError, PluginResult, Renderer};
use lsdocs_protocol::doctree::{Custom, Document, List, ListItem, Node, Paragraph, text};
use lsdocs_protocol::{
    Defines, FileContent, FileEntry, InitializeParams, NodeDefinition, RenderFormat, RenderParams,
    RenderResult,
};
use lsdocs_runtime::{Builtins, Plugins};

/// Renders the texts and raw nodes of a document, and the kinds of the
/// custom nodes that are left.
struct Plain;

impl Renderer for Plain {
    fn formats(&self) -> Vec<RenderFormat> {
        vec!["html".into(), "other".into()]
    }

    async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
        let mut output = String::new();
        for node in params.document.descendants() {
            match node {
                Node::Text(t) => output.push_str(&t.value),
                Node::Raw(r) => output.push_str(&r.value),
                Node::Custom(c) => output.push_str(&format!("({})", c.kind)),
                _ => {}
            }
        }
        for file in ctx.drawn_files() {
            if let FileContent::Stash(path) = &file.content {
                let content = std::fs::read_to_string(path).unwrap();
                output.push_str(&format!(" {}={content}", file.path));
            }
        }
        Ok(RenderResult {
            output: output.into_bytes(),
            extension: "html".into(),
            ..RenderResult::default()
        })
    }
}

/// Draws its kinds as their children in a tag of the kind, but `tabs` as
/// its `tab` children, `loop` as itself, and `none` not at all.
struct Tag;

impl Draw for Tag {
    async fn draw(
        &self,
        node: &Custom,
        out: &mut Drawing,
        ctx: &Context,
    ) -> PluginResult<Option<Vec<Node>>> {
        match node.kind.as_str() {
            "loop" => return Ok(Some(vec![Node::Custom(node.clone())])),
            "none" => return Ok(None),
            "broken" => return Err(PluginError::new("out of ink")),
            "icon" => {
                ctx.stash().write("icon.svg", b"svg")?;
                out.file(FileEntry::new(
                    "icon.svg",
                    FileContent::Stash("icon.svg".into()),
                ));
            }
            _ => {}
        }
        let mut nodes = vec![out.raw(format!("<{}>", node.kind))];
        nodes.extend(node.children.iter().cloned());
        nodes.push(out.raw(format!("</{}>", node.kind)));
        Ok(Some(nodes))
    }
}

/// A plugin that draws `kinds`.
fn drawer(name: &str, kinds: &'static [&'static str]) -> Plugin {
    let mut plugin = Plugin::new(name, "0").defines(|_| Defines {
        nodes: kinds
            .iter()
            .map(|kind| NodeDefinition {
                name: format!("custom:{kind}"),
                ..NodeDefinition::default()
            })
            .collect(),
        ..Defines::default()
    });
    for kind in kinds {
        plugin = plugin.draw(kind, &["html"], Tag);
    }
    plugin
}

/// A plugin that renders, and draws buttons, one request at a time.
fn both() -> Plugin {
    drawer("both", &["button"])
        .renderer(Plain)
        .max_concurrency(1)
}

fn builtins() -> Builtins {
    Builtins::new()
        .with("plain", || Plugin::new("plain", "0").renderer(Plain))
        .with("tabs", || drawer("tabs", &["tabs", "tab"]))
        .with("buttons", || drawer("buttons", &["button", "icon"]))
        .with("odd", || drawer("odd", &["loop", "none", "broken"]))
        .with("both", both)
}

fn entry(name: &str) -> lsdocs_config::Plugin {
    lsdocs_config::Plugin {
        name: name.into(),
        launch: Launch::Builtin { name: name.into() },
        files: Vec::new(),
        overrides: Vec::new(),
    }
}

/// The plugin side of `both` as a child process.
#[test]
fn plugin_process() {
    if std::env::var_os(lsdocs_rpc::transport::pipe::ENV_VAR).is_none() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(lsdocs_plugin_sdk::serve(both())).unwrap();
}

/// The entry that runs this binary as `both`.
fn both_process() -> lsdocs_config::Plugin {
    lsdocs_config::Plugin {
        launch: Launch::External {
            command: Command {
                program: std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                args: vec![
                    "--exact".into(),
                    "plugin_process".into(),
                    "--nocapture".into(),
                ],
            },
            transport: Transport::Pipe,
        },
        ..entry("both")
    }
}

/// A directory for a test, deleted when dropped.
struct Root(PathBuf);

impl Root {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lsdocs-draw-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn start(root: &Path, plugins: Vec<lsdocs_config::Plugin>) -> Plugins {
    let config = Config {
        name: None,
        version: None,
        title: None,
        base_url: None,
        source_dir: "docs".into(),
        output_dir: "site".into(),
        versioning: None,
        plugins,
    };
    let init = InitializeParams {
        stash: root.join("stash").to_string_lossy().into_owned(),
        ..InitializeParams::default()
    };
    Plugins::start(
        &config,
        init,
        root,
        &builtins(),
        &["html".to_owned(), "other".to_owned()],
        true,
    )
    .await
    .unwrap()
}

fn custom(kind: &str, children: Vec<Node>) -> Node {
    Node::Custom(Custom {
        kind: kind.into(),
        children,
        ..Custom::default()
    })
}

/// Renders `nodes` as the page `a.txt` with the session's renderer.
async fn render(plugins: &Plugins, format: &str, nodes: Vec<Node>) -> Result<String, String> {
    let mut document = Document::new("a.txt");
    document.children = nodes;
    let plan = plugins
        .plans()
        .iter()
        .find(|p| p.format.name == format)
        .unwrap();
    let client = Arc::clone(&plugins.clients()[plan.renderer.unwrap()]);
    let params = RenderParams {
        document,
        format: plan.format.info(),
    };
    tokio::time::timeout(Duration::from_secs(20), client.render(params))
        .await
        .expect("the render did not finish in time")
        .map(|r| String::from_utf8(r.output).unwrap())
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn nodes_go_to_their_plugins() {
    let root = Root::new("go");
    let plugins = start(
        &root.0,
        vec![entry("plain"), entry("tabs"), entry("buttons")],
    )
    .await;
    let nodes = || {
        vec![
            custom("button", vec![text("1")]),
            custom("tab", vec![text("2")]),
            text("3"),
            custom("icon", vec![text("4")]),
            custom("unknown", vec![text("5")]),
        ]
    };
    assert_eq!(
        render(&plugins, "html", nodes()).await.unwrap(),
        "<button>1</button><tab>2</tab>3<icon>4</icon>(unknown)5 icon.svg=svg"
    );
    // Nobody draws them in the other format.
    assert_eq!(
        render(&plugins, "other", nodes()).await.unwrap(),
        "(button)1(tab)23(icon)4(unknown)5"
    );
    plugins.stop().await;
}

#[tokio::test]
async fn answers_are_drawn_too() {
    let root = Root::new("nested");
    let plugins = start(
        &root.0,
        vec![entry("plain"), entry("tabs"), entry("buttons")],
    )
    .await;
    let list = Node::List(List {
        children: vec![Node::ListItem(ListItem {
            children: vec![custom("button", vec![text("b")])],
            ..ListItem::default()
        })],
        ..List::default()
    });
    let nodes = vec![Node::Paragraph(Paragraph {
        children: vec![custom(
            "tabs",
            vec![
                custom("tab", vec![text("one"), list]),
                custom("tab", vec![custom("icon", vec![text("c")])]),
            ],
        )],
        ..Paragraph::default()
    })];
    assert_eq!(
        render(&plugins, "html", nodes).await.unwrap(),
        "<tabs><tab>one<button>b</button></tab><tab><icon>c</icon></tab></tabs> icon.svg=svg"
    );
    plugins.stop().await;
}

#[tokio::test]
async fn odd_answers() {
    let root = Root::new("odd");
    let plugins = start(
        &root.0,
        vec![entry("plain"), entry("odd"), entry("buttons")],
    )
    .await;
    // A node that draws itself stops.
    let error = render(&plugins, "html", vec![custom("loop", vec![])])
        .await
        .unwrap_err();
    assert!(
        error.contains("custom:loop") && error.contains("32"),
        "{error}"
    );
    // One its plugin does not draw is there itself, with what is in it
    // drawn.
    let nodes = vec![custom("none", vec![custom("button", vec![text("b")])])];
    assert_eq!(
        render(&plugins, "html", nodes).await.unwrap(),
        "(none)<button>b</button>"
    );
    // A plugin that fails is named.
    let error = render(&plugins, "html", vec![custom("broken", vec![])])
        .await
        .unwrap_err();
    for part in ["`odd`", "a.txt", "out of ink"] {
        assert!(error.contains(part), "{error}");
    }
    plugins.stop().await;
}

/// It waits for itself, with one request at a time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_plugin_that_renders_and_draws() {
    for (tag, both) in [("in-process", entry("both")), ("child", both_process())] {
        let root = Root::new(tag);
        let plugins = start(&root.0, vec![both]).await;
        let renders = (0..8).map(|i| {
            let button = custom("button", vec![text(i.to_string())]);
            render(&plugins, "html", vec![button])
        });
        for (i, page) in futures_util::future::join_all(renders)
            .await
            .into_iter()
            .enumerate()
        {
            assert_eq!(page.unwrap(), format!("<button>{i}</button>"), "{tag}");
        }
        plugins.stop().await;
    }
}

/// The plugins are theirs who started them, not kept by what answers their
/// requests.
#[tokio::test]
async fn plugins_are_held_weakly() {
    let root = Root::new("weak");
    let plugins = start(&root.0, vec![entry("plain"), entry("buttons")]).await;
    for client in plugins.clients() {
        assert_eq!(Arc::strong_count(client), 1);
    }
    plugins.stop().await;
}
