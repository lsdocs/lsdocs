//! A project's running plugins, as one set.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsdocs_config::Config;
use lsdocs_protocol::{Diagnostic, InitializeParams, Syntax};

use crate::collections::{self, CollectionPlan};
use crate::definitions::{self, Definer, Resolved};
use crate::graph::{self, BuildGraph, PluginHooks};
use crate::plugin::{Events, PluginClient};
use crate::prefix::OutputPrefix;
use crate::{Builtins, PluginError};

/// A project's plugins, started from its config and kept running until
/// [`Plugins::stop`].
pub struct Plugins {
    clients: Vec<Arc<PluginClient>>,
    events: Events,
    init: InitializeParams,
    root: PathBuf,
    builtins: Builtins,
    /// The config's plugin entries, to start them again.
    entries: Vec<lsdocs_config::Plugin>,
    /// What the running clients define, merged; replaced whenever clients
    /// are started again.
    resolved: Resolved,
    /// The running clients' hooks, ordered; replaced with `resolved`.
    graph: BuildGraph,
    /// The running clients' collections; replaced with `resolved`.
    collections: CollectionPlan,
    /// The running clients' output prefixes; replaced with `resolved`.
    output_prefix: OutputPrefix,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = self.clients.iter().map(|c| c.name()).collect();
        f.debug_tuple("Plugins").field(&names).finish()
    }
}

impl Plugins {
    /// Starts every plugin `config` lists, in order, telling each `init`;
    /// relative paths are resolved against `root`. If one fails to start,
    /// those already started are stopped.
    pub async fn start(
        config: &Config,
        init: InitializeParams,
        root: &Path,
        builtins: &Builtins,
    ) -> Result<Self, PluginError> {
        let events = Events::default();
        let clients = start_all(&config.plugins, &init, root, builtins, &events).await?;
        let mut plugins = Self {
            clients,
            resolved: Resolved::default(),
            graph: BuildGraph::default(),
            collections: CollectionPlan::default(),
            output_prefix: OutputPrefix::default(),
            events,
            init,
            root: root.to_path_buf(),
            builtins: builtins.clone(),
            entries: config.plugins.clone(),
        };
        plugins.settle().await?;
        Ok(plugins)
    }

    /// Resolves what the running clients define, handing the result to
    /// `host/parse` and [`Plugins::syntax`], and builds the graph of their
    /// hooks. If the definitions clash or the graph cannot be built, every
    /// plugin is stopped (none is left running) and the error is returned.
    async fn settle(&mut self) -> Result<(), PluginError> {
        let settled = resolve_definitions(&self.entries, &self.clients).and_then(|resolved| {
            let (graph, plan) = hook_graph(&self.entries, &self.clients)?;
            let prefix = output_prefix(&self.clients, &self.init)?;
            Ok((resolved, graph, plan, prefix))
        });
        match settled {
            Ok((resolved, graph, plan, prefix)) => {
                self.events
                    .set_plugins(&self.clients, resolved.syntax.clone());
                self.resolved = resolved;
                self.graph = graph;
                let site = prefix.joined().map(|_| prefix.site(&self.init.site));
                for (i, client) in self.clients.iter().enumerate() {
                    let unread = collections::unread_for(&plan, i);
                    let sent = client
                        .initialized(unread, site.clone(), prefix.joined())
                        .await;
                    if let Err(e) = sent {
                        self.collections = plan;
                        self.stop_all().await;
                        return Err(e);
                    }
                }
                self.collections = plan;
                self.output_prefix = prefix;
                Ok(())
            }
            Err(e) => {
                self.stop_all().await;
                Err(e)
            }
        }
    }

    /// Stops every plugin and forgets what they defined and their hooks.
    async fn stop_all(&mut self) {
        self.events.set_plugins(&[], Syntax::default());
        self.resolved = Resolved::default();
        self.graph = BuildGraph::default();
        self.collections = CollectionPlan::default();
        self.output_prefix = OutputPrefix::default();
        stop_clients(std::mem::take(&mut self.clients)).await;
    }

    /// Stops every plugin and starts them again, telling them `init`. If
    /// one fails to start, or their definitions clash, none is left running.
    pub async fn restart(&mut self, init: InitializeParams) -> Result<(), PluginError> {
        self.stop_all().await;
        self.init = init;
        self.clients = start_all(
            &self.entries,
            &self.init,
            &self.root,
            &self.builtins,
            &self.events,
        )
        .await?;
        self.settle().await
    }

    /// Starts again every plugin whose process exited, telling it the same
    /// `initialize` params, and returns their config names in order.
    /// In-process plugins are never restarted. After a failed
    /// [`Plugins::restart`], which leaves none running, every plugin is
    /// started. If one fails to start, that
    /// error is returned: those restarted before it keep running, and the
    /// rest are tried again by the next call. If the definitions of the
    /// running plugins clash afterwards, none is left running and that
    /// error is returned; the next call starts them all again.
    pub async fn revive(&mut self) -> Result<Vec<String>, PluginError> {
        if self.clients.is_empty() && !self.entries.is_empty() {
            // A failed restart left none running: start them all.
            tracing::warn!("plugins failed to start; starting them again");
            self.clients = start_all(
                &self.entries,
                &self.init,
                &self.root,
                &self.builtins,
                &self.events,
            )
            .await?;
            self.settle().await?;
            return Ok(self.entries.iter().map(|e| e.name.clone()).collect());
        }
        let mut revived = Vec::new();
        let mut result = Ok(());
        for (client, entry) in self.clients.iter_mut().zip(&self.entries) {
            if client.is_alive() {
                continue;
            }
            tracing::warn!("plugin `{}` had exited; restarting it", entry.name);
            match PluginClient::start(entry, &self.init, &self.root, &self.builtins, &self.events)
                .await
            {
                // The old client is dropped here; its process is gone, so
                // there is nothing to shut down politely.
                Ok(started) => {
                    *client = Arc::new(started);
                    revived.push(entry.name.clone());
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if revived.is_empty() && result.is_ok() {
            // All were alive: what they define and declare is unchanged.
            return Ok(revived);
        }
        // A revived plugin may define other things (or declare other hooks)
        // than it did before, so the definitions are resolved and the graph
        // built again from the running clients, before the error of a
        // failed start (if any) is returned.
        self.settle().await?;
        result.map(|()| revived)
    }

    /// The running plugins, in config order.
    pub fn clients(&self) -> &[Arc<PluginClient>] {
        &self.clients
    }

    /// Every plugin's directives and roles, resolved when the plugins were
    /// started (see [`definitions::resolve`]).
    pub fn syntax(&self) -> Syntax {
        self.resolved.syntax.clone()
    }

    /// The running plugins' definitions, resolved when they were started.
    pub fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    /// The running plugins' hooks, ordered when they were started (see
    /// [`graph::build_graph`]). A [`graph::HookRef`]'s `plugin` is an index
    /// into [`Plugins::clients`].
    pub fn graph(&self) -> &BuildGraph {
        &self.graph
    }

    /// The running plugins' collections, planned when they were started.
    pub fn collections(&self) -> &CollectionPlan {
        &self.collections
    }

    /// The output prefixes the running plugins declared.
    pub fn output_prefix(&self) -> &OutputPrefix {
        &self.output_prefix
    }

    /// What the plugins were told in `initialize`.
    pub fn init(&self) -> &InitializeParams {
        &self.init
    }

    /// The files (and directories) the plugins read their settings from.
    pub fn config_files(&self) -> BTreeSet<PathBuf> {
        self.clients
            .iter()
            .flat_map(|c| c.config_files().iter().cloned())
            .collect()
    }

    /// Takes the diagnostics plugins sent as notifications so far.
    pub fn take_diagnostics(&self) -> Vec<Diagnostic> {
        self.events.take_diagnostics()
    }

    /// Stops every plugin.
    pub async fn stop(self) {
        stop_clients(self.clients).await;
    }
}

/// Resolves what `clients` define (one per entry, in config order) and logs
/// each replacement.
fn resolve_definitions(
    entries: &[lsdocs_config::Plugin],
    clients: &[Arc<PluginClient>],
) -> Result<Resolved, PluginError> {
    let definers: Vec<_> = entries
        .iter()
        .zip(clients)
        .map(|(entry, client)| Definer {
            config_name: &entry.name,
            defines: &client.capabilities().defines,
            overrides: &entry.overrides,
            builtins: client.capabilities().parse.as_ref().map(|p| &p.builtins),
        })
        .collect();
    let resolved =
        definitions::resolve(&definers).map_err(|e| PluginError::Config(e.to_string()))?;
    for replacement in &resolved.replaced {
        tracing::info!("{replacement}");
    }
    for warning in &resolved.unmatched {
        tracing::warn!("{warning}");
    }
    Ok(resolved)
}

/// Orders the hooks `clients` declared (one per entry, in config order) and
/// plans their collections.
fn hook_graph(
    entries: &[lsdocs_config::Plugin],
    clients: &[Arc<PluginClient>],
) -> Result<(BuildGraph, CollectionPlan), PluginError> {
    let plugins: Vec<_> = entries
        .iter()
        .zip(clients)
        .map(|(entry, client)| PluginHooks {
            name: client.plugin_name().to_owned(),
            config_name: entry.name.clone(),
            hooks: client.capabilities().hooks.clone(),
            render: client
                .capabilities()
                .render
                .as_ref()
                .map(|r| (r.reads.clone(), r.writes.clone())),
        })
        .collect();
    let plan =
        collections::plan_collections(&plugins).map_err(|e| PluginError::Config(e.to_string()))?;
    for warning in &plan.warnings {
        tracing::warn!("{warning}");
    }
    let graph = graph::build_graph(&plugins).map_err(|e| PluginError::Config(e.to_string()))?;
    Ok((graph, plan))
}

/// Starts the plugins `entries` describe, in order; if one fails, stops
/// those started.
/// The output prefixes the clients declared, in config order. A prefix
/// that is not a safe output path is an error naming its plugin, and so
/// is a version request (`project.versioning`) no plugin's prefix is the
/// version of.
fn output_prefix(
    clients: &[Arc<PluginClient>],
    init: &InitializeParams,
) -> Result<OutputPrefix, PluginError> {
    let mut prefix = OutputPrefix::default();
    for (i, client) in clients.iter().enumerate() {
        if let Some(segment) = &client.capabilities().output_prefix {
            if !lsdocs_protocol::shape::is_safe_output_path(segment) {
                return Err(PluginError::Config(format!(
                    "plugin `{}` declares the output prefix `{segment}`, which is not a safe \
                     relative output path",
                    client.name()
                )));
            }
            prefix.segments.push((i, segment.clone()));
        }
    }
    if init.project.versioning.is_some() {
        let version = init.project.version.as_deref().unwrap_or_default();
        if !prefix.has_segment(version) {
            return Err(PluginError::Config(format!(
                "no configured plugin builds versions (none declared the output prefix \
                 `{version}`)"
            )));
        }
    }
    Ok(prefix)
}

async fn start_all(
    entries: &[lsdocs_config::Plugin],
    init: &InitializeParams,
    root: &Path,
    builtins: &Builtins,
    events: &Events,
) -> Result<Vec<Arc<PluginClient>>, PluginError> {
    let mut clients = Vec::with_capacity(entries.len());
    for entry in entries {
        match PluginClient::start(entry, init, root, builtins, events).await {
            Ok(client) => clients.push(Arc::new(client)),
            Err(e) => {
                stop_clients(clients).await;
                return Err(e);
            }
        }
    }
    Ok(clients)
}

/// Stops plugins. Every task using one has finished by now, so each `Arc`
/// is the last one.
async fn stop_clients(clients: Vec<Arc<PluginClient>>) {
    for client in clients {
        let Ok(client) = Arc::try_unwrap(client) else {
            tracing::warn!("a plugin is still in use at shutdown");
            continue;
        };
        if let Err(e) = client.shutdown().await {
            tracing::warn!("{e}");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::path::Path;

    use lsdocs_config::{Config, Launch};
    use lsdocs_plugin_sdk::Plugin;
    use lsdocs_protocol::{Defines, Definition, DirectiveSyntax, InitializeParams};

    use super::*;
    use crate::{Builtins, PluginError};

    fn declares(directive: &'static str) -> impl Fn(&lsdocs_plugin_sdk::Setup) -> Defines {
        move |_| Defines {
            directives: vec![Definition {
                syntax: DirectiveSyntax {
                    name: directive.into(),
                    ..DirectiveSyntax::default()
                },
                is_override: false,
            }],
            ..Defines::default()
        }
    }

    fn builtins() -> Builtins {
        Builtins::new()
            .with("a", || Plugin::new("a", "0").defines(declares("one")))
            .with("b", || Plugin::new("b", "0").defines(declares("two")))
    }

    fn config<const N: usize>(builtins: [&str; N]) -> Config {
        Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "site".into(),
            versioning: None,
            plugins: builtins
                .iter()
                .map(|b| lsdocs_config::Plugin {
                    name: format!("p-{b}"),
                    launch: Launch::Builtin {
                        name: (*b).to_owned(),
                    },
                    files: Vec::new(),
                    overrides: Vec::new(),
                })
                .collect(),
        }
    }

    #[tokio::test]
    async fn start_merges_syntax_in_config_order() {
        let plugins = Plugins::start(
            &config(["a", "b"]),
            InitializeParams::default(),
            Path::new("."),
            &builtins(),
        )
        .await
        .unwrap();
        let names: Vec<_> = plugins
            .syntax()
            .directives
            .iter()
            .map(|d| d.name.clone())
            .collect();
        assert_eq!(names, ["one", "two"]);
        assert_eq!(plugins.clients().len(), 2);
        plugins.stop().await;
    }

    fn prefixing() -> Builtins {
        Builtins::new()
            .with("fr", || {
                Plugin::new("fr", "0").output_prefix(|_| Ok(Some("fr".into())))
            })
            .with("v", || {
                Plugin::new("v", "0").output_prefix(|s| Ok(s.params.project.version.clone()))
            })
            .with("a", || Plugin::new("a", "0"))
    }

    fn versioned(request: bool) -> InitializeParams {
        let mut init = InitializeParams::default();
        init.project.version = Some("2.1".into());
        init.site.base_url = Some("https://x.org/".into());
        if request {
            init.project.versioning = Some(lsdocs_protocol::VersionRequest::default());
        }
        init
    }

    #[tokio::test]
    async fn start_joins_output_prefixes() {
        let plugins = Plugins::start(
            &config(["fr", "a", "v"]),
            versioned(false),
            Path::new("."),
            &prefixing(),
        )
        .await
        .unwrap();
        assert_eq!(plugins.output_prefix().joined().as_deref(), Some("fr/2.1"));
        assert_eq!(
            plugins.output_prefix().outside_base(2).as_deref(),
            Some("fr")
        );
        plugins.stop().await;
    }

    #[tokio::test]
    async fn version_request_needs_a_versioning_plugin() {
        let err = Plugins::start(
            &config(["fr", "a"]),
            versioned(true),
            Path::new("."),
            &prefixing(),
        )
        .await
        .err()
        .unwrap();
        let message = err.to_string();
        assert!(
            message.contains("no configured plugin builds versions"),
            "{message}"
        );
        assert!(message.contains("2.1"), "{message}");
        let plugins = Plugins::start(
            &config(["fr", "v"]),
            versioned(true),
            Path::new("."),
            &prefixing(),
        )
        .await
        .unwrap();
        plugins.stop().await;
    }

    #[tokio::test]
    async fn start_fails_on_an_unknown_builtin() {
        let err = Plugins::start(
            &config(["a", "nope"]),
            InitializeParams::default(),
            Path::new("."),
            &builtins(),
        )
        .await
        .err()
        .unwrap();
        assert!(
            matches!(err, PluginError::UnknownBuiltin { ref builtin, .. } if builtin == "nope"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn restart_starts_again_with_the_new_init() {
        let mut plugins = Plugins::start(
            &config(["a", "b"]),
            InitializeParams::default(),
            Path::new("."),
            &builtins(),
        )
        .await
        .unwrap();
        let mut init = InitializeParams::default();
        init.project.files = vec!["new.md".into()];
        plugins.restart(init).await.unwrap();
        assert_eq!(plugins.init().project.files, ["new.md"]);
        assert_eq!(plugins.clients().len(), 2);
        plugins.stop().await;
    }
}
