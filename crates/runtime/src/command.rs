//! Plugin commands: the command-line tools a project's plugins offer, run
//! as `lsdocs <name> [args...]`.
//!
//! [`find`] starts every configured plugin to read the commands it
//! declares; [`run`] runs one. A built-in's command runs in-process on a
//! worker thread; a process plugin is started on the `pipe` transport
//! (whatever its configured transport), with the user's stdin, stdout and
//! stderr, sent `initialized`, then `command`, then `shutdown`/`exit`.

use std::path::Path;
use std::sync::Arc;

use lsdocs_config::{Config, Launch, Transport};
use lsdocs_plugin_sdk::Context;
use lsdocs_protocol::{CommandParams, CommandSpec, InitializeParams};

use crate::PluginError;
use crate::plugin::{Builtins, Events, InProcessSink, PluginClient, Stdin};

/// A command a plugin of the project offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    /// The plugin's name in the project config.
    pub plugin: String,
    /// The command.
    pub spec: CommandSpec,
}

/// The commands the project's plugins offer, in config order, and the
/// plugins that could not be started to ask. Each plugin is started (on
/// its configured transport), asked, and stopped, all at once.
pub async fn find(
    config: &Config,
    init: &InitializeParams,
    root: &Path,
    builtins: &Builtins,
) -> (Vec<Offered>, Vec<PluginError>) {
    let mut asks = tokio::task::JoinSet::new();
    for (i, entry) in config.plugins.iter().enumerate() {
        let (entry, init, root, builtins) = (
            entry.clone(),
            init.clone(),
            root.to_owned(),
            builtins.clone(),
        );
        asks.spawn(async move {
            let events = Events::default();
            let client = PluginClient::start(&entry, &init, &root, &builtins, &events).await;
            let result = match client {
                Ok(client) => {
                    let commands = client.capabilities().commands.clone();
                    if let Err(e) = client.shutdown().await {
                        tracing::warn!(plugin = %entry.name, "{e}");
                    }
                    Ok(commands)
                }
                Err(e) => Err(e),
            };
            (i, entry.name, result)
        });
    }
    let mut answers = Vec::new();
    while let Some(answer) = asks.join_next().await {
        match answer {
            Ok(answer) => answers.push(answer),
            Err(e) => tracing::warn!("asking a plugin for its commands failed: {e}"),
        }
    }
    answers.sort_by_key(|(i, _, _)| *i);
    let (mut offered, mut failed) = (Vec::new(), Vec::new());
    for (_, plugin, result) in answers {
        match result {
            Ok(commands) => offered.extend(commands.into_iter().map(|spec| Offered {
                plugin: plugin.clone(),
                spec,
            })),
            Err(e) => failed.push(e),
        }
    }
    (offered, failed)
}

/// Runs the command `params` names in the plugin `entry` and returns its
/// exit code.
pub async fn run(
    entry: &lsdocs_config::Plugin,
    init: &InitializeParams,
    root: &Path,
    builtins: &Builtins,
    params: CommandParams,
) -> Result<i32, PluginError> {
    let mut init = init.clone();
    init.config.name = entry.name.clone();
    let events = Events::default();
    match &entry.launch {
        Launch::Builtin { name: builtin } => {
            let plugin = builtins
                .make(builtin)
                .ok_or_else(|| PluginError::UnknownBuiltin {
                    plugin: entry.name.clone(),
                    builtin: builtin.clone(),
                    known: builtins.names().join(", "),
                })?;
            // As builds start it: its own config name and stash directory.
            let init = crate::plugin::plugin_init(&entry.name, &init)?;
            let setup = plugin
                .setup(&init)
                .map_err(|e| PluginError::handshake(&entry.name, e))?;
            let sink = Arc::new(InProcessSink {
                plugin: entry.name.clone(),
                events,
            });
            let ctx = Context::new(sink, &setup);
            let name = params.name.clone();
            // The handler may block on stdin or run long.
            let ran = tokio::task::spawn_blocking(move || plugin.run_command(params, &ctx))
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result);
            match ran {
                Ok(result) => Ok(result.exit_code),
                Err(message) => Err(PluginError::Request {
                    plugin: entry.name.clone(),
                    phase: "command".into(),
                    source_file: name,
                    message,
                }),
            }
        }
        Launch::External { command, .. } => {
            let entry = lsdocs_config::Plugin {
                launch: Launch::External {
                    command: command.clone(),
                    transport: Transport::Pipe,
                },
                ..entry.clone()
            };
            let client =
                PluginClient::start_with(&entry, &init, root, builtins, &events, Stdin::Inherit)
                    .await?;
            client.initialized(Vec::new(), None, None).await?;
            let result = client.command(params).await;
            if let Err(e) = client.shutdown().await {
                tracing::warn!(plugin = %entry.name, "{e}");
            }
            Ok(result?.exit_code)
        }
    }
}
