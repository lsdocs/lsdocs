//! `lsdocs <name> [args...]`: runs a command of one of the project's
//! plugins, its arguments untouched (as `cargo <name>` runs a third-party
//! subcommand); `lsdocs commands`: lists the commands the project's plugins
//! offer.
//!
//! Only inside a project: the commands are the ones the project's
//! configured plugins declare, found by starting each of them. Outside
//! one, run the plugin's executable directly.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use lsdocs_config::{Config, Launch, Overrides};
use lsdocs_host::command::{self, Offered};
use lsdocs_plugin_sdk::protocol::{CommandParams, InitializeParams};

/// lsdocs' own subcommands: a plugin command of one of these names cannot
/// be reached through `lsdocs`.
const BUILT_IN: &[&str] = &[
    "build",
    "lint",
    "lsp",
    "serve",
    "init",
    "shapes",
    "commands",
    "plugin-test",
    "help",
];

const NOT_IN_A_PROJECT: &str = "not in an lsdocs project (no lsdocs.toml); run the plugin's \
                                executable directly, e.g. `lsdocs-parser-rst rst-linter`";

/// The nearest `lsdocs.toml` at or above `dir`.
fn find_config(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .map(|d| d.join("lsdocs.toml"))
        .find(|p| p.is_file())
}

/// A project: its config, root and `initialize` params.
struct Project {
    config: Config,
    root: PathBuf,
    init: InitializeParams,
}

fn project(cwd: &Path) -> Result<Project, String> {
    let path = find_config(cwd).ok_or_else(|| NOT_IN_A_PROJECT.to_owned())?;
    let config = crate::load_config(&path, Overrides::default())?;
    let root = crate::project_root(&path);
    let init = lsdocs_host::command_init(&config, &root);
    Ok(Project { config, root, init })
}

/// The project's plugins' commands; warns about each plugin that could
/// not be asked.
async fn offered(project: &Project) -> Vec<Offered> {
    let (offered, failed) = command::find(
        &project.config,
        &project.init,
        &project.root,
        &crate::builtins(),
    )
    .await;
    for e in failed {
        eprintln!("warning: could not ask a plugin for its commands: {e}");
    }
    offered
}

/// `lsdocs commands`.
pub(crate) async fn list(cwd: &Path) -> ExitCode {
    let project = match project(cwd) {
        Ok(p) => p,
        Err(message) => return usage(&message),
    };
    let offered = offered(&project).await;
    if offered.is_empty() {
        eprintln!("this project's plugins offer no commands");
        return ExitCode::SUCCESS;
    }
    let width = offered.iter().map(|o| o.spec.name.len()).max().unwrap_or(0);
    for o in &offered {
        println!(
            "{:width$}  {}  ({})",
            o.spec.name,
            o.spec.summary,
            o.plugin,
            width = width
        );
    }
    for o in offered
        .iter()
        .filter(|o| BUILT_IN.contains(&o.spec.name.as_str()))
    {
        eprintln!(
            "warning: `{}` of the plugin `{}` cannot be reached: `lsdocs {}` is lsdocs' own; \
             run the plugin's executable directly",
            o.spec.name, o.plugin, o.spec.name
        );
    }
    ExitCode::SUCCESS
}

/// `lsdocs <name> [args...]`: `words` is the name and its arguments.
pub(crate) async fn run(cwd: &Path, words: Vec<OsString>) -> ExitCode {
    let mut words = words.into_iter();
    let Some(name) = words.next() else {
        return usage("no command given");
    };
    let Some(name) = name.to_str().map(str::to_owned) else {
        return usage("the command name is not valid UTF-8");
    };
    let args: Option<Vec<String>> = words.map(|w| w.into_string().ok()).collect();
    let Some(args) = args else {
        return usage(&format!("an argument of `{name}` is not valid UTF-8"));
    };
    let project = match project(cwd) {
        Ok(p) => p,
        Err(message) => return usage(&message),
    };
    let offered = offered(&project).await;
    let matching: Vec<&Offered> = offered.iter().filter(|o| o.spec.name == name).collect();
    let plugin = match matching.as_slice() {
        [] => {
            return usage(&format!(
                "no plugin of this project offers `{name}`; `lsdocs commands` lists the ones \
                 they do"
            ));
        }
        [one] => one.plugin.clone(),
        several => {
            let names: Vec<&str> = several.iter().map(|o| o.plugin.as_str()).collect();
            return usage(&format!(
                "`{name}` is offered by more than one plugin: {}; run the one you mean \
                 directly",
                names.join(", ")
            ));
        }
    };
    let Some(entry) = project.config.plugins.iter().find(|p| p.name == plugin) else {
        return usage(&format!("no plugin is named `{plugin}`"));
    };
    if matches!(entry.launch, Launch::External { .. }) {
        ignore_ctrl_c();
    }
    let params = CommandParams {
        name,
        args,
        cwd: cwd.to_string_lossy().into_owned(),
    };
    match command::run(
        entry,
        &project.init,
        &project.root,
        &crate::builtins(),
        params,
    )
    .await
    {
        Ok(code) => u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from),
        Err(e) => {
            // The plugin and lsdocs get one Ctrl+C at once; give the signal
            // task a moment to see it, in case the plugin's end came first.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if INTERRUPTED.load(Ordering::Relaxed) {
                // Ctrl+C ended the plugin: an interrupted program's exit,
                // 128 + SIGINT, with nothing more to say.
                return ExitCode::from(130);
            }
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Whether Ctrl+C came while a plugin's command ran.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// From here on, Ctrl+C does not end lsdocs: the plugin's process gets it
/// too (one process group, or one console on Windows), and the command
/// decides what it means, as cargo leaves it to a subcommand. lsdocs
/// then exits with the command's code. A built-in's command runs inside
/// lsdocs, so Ctrl+C still ends it.
fn ignore_ctrl_c() {
    // Registered here, not on a task's first poll, so there is no gap.
    #[cfg(unix)]
    let signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt());
    #[cfg(windows)]
    let signal = tokio::signal::windows::ctrl_c();
    match signal {
        Ok(mut signal) => {
            tokio::spawn(async move {
                while signal.recv().await.is_some() {
                    INTERRUPTED.store(true, Ordering::Relaxed);
                }
            });
        }
        Err(e) => tracing::warn!("Ctrl+C will end lsdocs before the command: {e}"),
    }
}

fn usage(message: &str) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::from(2)
}
