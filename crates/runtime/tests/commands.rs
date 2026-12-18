//! Plugin commands: found through the project's plugins and run with
//! their arguments untouched.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lsdocs_config::{Command, Config, Launch, Transport};
use lsdocs_plugin_sdk::{Context, Plugin};
use lsdocs_protocol::{CommandParams, InitializeParams};
use lsdocs_runtime::Builtins;
use lsdocs_runtime::command::{find, run};

/// The arguments `echo` was run with.
static SEEN: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());

fn cmds() -> Plugin {
    Plugin::new("cmds", "0").command(
        "echo",
        "Record the arguments",
        |args: Vec<String>, _: PathBuf, _: &Context| {
            let code = args.len() as i32;
            SEEN.lock().unwrap().push(args);
            code
        },
    )
}

/// `where`: 0 if the command's stash is `<stash>/<plugin name>` and exists.
fn stash_check() -> Plugin {
    Plugin::new("stash-check", "0").command(
        "where",
        "Check the stash directory",
        |_: Vec<String>, _: PathBuf, ctx: &Context| {
            let ok = ctx
                .stash()
                .dir()
                .is_some_and(|dir| dir.ends_with("mine") && dir.is_dir());
            i32::from(!ok)
        },
    )
}

fn builtins() -> Builtins {
    Builtins::new()
        .with("cmds", cmds)
        .with("stash-check", stash_check)
}

fn builtin_entry(name: &str) -> lsdocs_config::Plugin {
    lsdocs_config::Plugin {
        name: name.into(),
        launch: Launch::Builtin {
            name: "cmds".into(),
        },
        files: Vec::new(),
        overrides: Vec::new(),
    }
}

fn missing_entry() -> lsdocs_config::Plugin {
    lsdocs_config::Plugin {
        name: "missing".into(),
        launch: Launch::External {
            command: Command {
                program: "no-such-program-xyz".into(),
                args: Vec::new(),
            },
            transport: Transport::Stdio,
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

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[tokio::test]
async fn in_process_command_runs() {
    let params = CommandParams {
        name: "echo".into(),
        args: vec!["--help".into(), "-v".into(), "x".into()],
        cwd: ".".into(),
    };
    let code = run(
        &builtin_entry("cmds"),
        &InitializeParams::default(),
        root(),
        &builtins(),
        params,
    )
    .await
    .unwrap();
    assert_eq!(code, 3);
    assert!(SEEN.lock().unwrap().contains(&vec![
        "--help".to_owned(),
        "-v".to_owned(),
        "x".to_owned()
    ]));
}

#[tokio::test]
async fn an_unknown_command_is_an_error() {
    let params = CommandParams {
        name: "nope".into(),
        args: Vec::new(),
        cwd: ".".into(),
    };
    let err = run(
        &builtin_entry("cmds"),
        &InitializeParams::default(),
        root(),
        &builtins(),
        params,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("nope"), "{err}");
}

#[tokio::test]
async fn find_lists_commands() {
    let (offered, failed) = find(
        &config(vec![builtin_entry("cmds")]),
        &InitializeParams::default(),
        root(),
        &builtins(),
    )
    .await;
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].plugin, "cmds");
    assert_eq!(offered[0].spec.name, "echo");
    assert_eq!(offered[0].spec.summary, "Record the arguments");
}

#[tokio::test]
async fn failing_plugin_is_reported() {
    let (offered, failed) = find(
        &config(vec![builtin_entry("cmds"), missing_entry()]),
        &InitializeParams::default(),
        root(),
        &builtins(),
    )
    .await;
    assert_eq!(offered.len(), 1);
    assert_eq!(failed.len(), 1);
    assert!(failed[0].to_string().contains("missing"), "{}", failed[0]);
}

#[tokio::test]
async fn a_builtin_command_gets_its_own_stash() {
    let stash = std::env::temp_dir().join(format!("lsdocs-command-stash-{}", std::process::id()));
    let init = InitializeParams {
        stash: stash.to_string_lossy().into_owned(),
        ..InitializeParams::default()
    };
    let entry = lsdocs_config::Plugin {
        launch: Launch::Builtin {
            name: "stash-check".into(),
        },
        ..builtin_entry("mine")
    };
    let params = CommandParams {
        name: "where".into(),
        args: Vec::new(),
        cwd: ".".into(),
    };
    let code = run(&entry, &init, root(), &builtins(), params)
        .await
        .unwrap();
    std::fs::remove_dir_all(&stash).ok();
    assert_eq!(code, 0, "the command's stash is not <stash>/mine");
}
