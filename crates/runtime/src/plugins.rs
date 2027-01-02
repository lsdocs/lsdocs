//! A project's running plugins, as one set.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsdocs_config::Config;
use lsdocs_protocol::{Diagnostic, InitializeParams, InitializedParams, Syntax};

use crate::collections;
use crate::definitions::{self, Definer, Resolved};
use crate::draw::Drawers;
use crate::formats::{self, FormatPlan};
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
    /// The names of the formats to build.
    formats: Vec<String>,
    /// Whether builds render.
    output: bool,
    /// What the running clients do for each format; replaced with
    /// `resolved`.
    plans: Vec<FormatPlan>,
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
    ///
    /// `formats` names the formats the session's builds are for, the same
    /// for all of them. Each needs a plugin that renders it, unless builds
    /// have no `output`.
    pub async fn start(
        config: &Config,
        init: InitializeParams,
        root: &Path,
        builtins: &Builtins,
        formats: &[String],
        output: bool,
    ) -> Result<Self, PluginError> {
        let events = Events::default();
        let clients = start_all(&config.plugins, &init, root, builtins, &events).await?;
        let mut plugins = Self {
            clients,
            resolved: Resolved::default(),
            formats: formats.to_vec(),
            output,
            plans: Vec::new(),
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
    /// `host/parse` and [`Plugins::syntax`], and plans each format: the
    /// graph of its hooks and its collections. If the definitions clash or
    /// a format cannot be built, every plugin is stopped (none is left
    /// running) and the error is returned.
    async fn settle(&mut self) -> Result<(), PluginError> {
        let settled = resolve_definitions(&self.entries, &self.clients).and_then(|resolved| {
            let plans = formats::plan(
                &self.entries,
                &self.clients,
                &resolved,
                &self.formats,
                self.output,
            )?;
            let prefix = output_prefix(&self.clients, &self.init)?;
            Ok((resolved, plans, prefix))
        });
        match settled {
            Ok((resolved, plans, prefix)) => {
                let warnings: BTreeSet<&String> =
                    plans.iter().flat_map(|p| &p.collections.warnings).collect();
                for warning in warnings {
                    tracing::warn!("{warning}");
                }
                self.events
                    .set_plugins(&self.clients, resolved.syntax.clone());
                self.events.set_drawers(Drawers::new(&self.clients, &plans));
                self.resolved = resolved;
                self.plans = plans;
                let site = prefix.joined().map(|_| prefix.site(&self.init.site));
                let plans: Vec<_> = self.plans.iter().map(|p| &p.collections).collect();
                for (i, client) in self.clients.iter().enumerate() {
                    let params = InitializedParams {
                        unread: collections::unread_for(&plans, i),
                        site: site.clone(),
                        output_prefix: prefix.joined(),
                        drawn: self.drawn_for(i),
                    };
                    if let Err(e) = client.initialized(params).await {
                        self.stop_all().await;
                        return Err(e);
                    }
                }
                self.output_prefix = prefix;
                Ok(())
            }
            Err(e) => {
                self.stop_all().await;
                Err(e)
            }
        }
    }

    /// By markup, the node kinds that plugins draw in the formats that the
    /// client `renderer` renders.
    fn drawn_for(&self, renderer: usize) -> BTreeMap<String, Vec<String>> {
        self.plans
            .iter()
            .filter(|p| p.renderer == Some(renderer) && !p.drawn.is_empty())
            .map(|p| (p.format.info().markup, p.drawn.keys().cloned().collect()))
            .collect()
    }

    /// Stops every plugin and forgets what they defined and their hooks.
    async fn stop_all(&mut self) {
        self.events.set_plugins(&[], Syntax::default());
        self.events.set_drawers(Drawers::default());
        self.resolved = Resolved::default();
        self.plans = Vec::new();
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

    /// What a build runs for each of the session's formats, in the order
    /// they were given, planned when the plugins were started.
    pub fn plans(&self) -> &[FormatPlan] {
        &self.plans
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

/// Starts the plugins `entries` describe, in order; if one fails, stops
/// those started.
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
    use lsdocs_protocol::{
        Defines, Definition, DirectiveSyntax, InitializeParams, NodeDefinition, RenderFormat,
    };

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

    /// Starts the plugins of `config`, which need not render.
    async fn start(
        config: &Config,
        init: InitializeParams,
        builtins: &Builtins,
    ) -> Result<Plugins, PluginError> {
        let html = ["html".to_owned()];
        Plugins::start(config, init, Path::new("."), builtins, &html, false).await
    }

    /// Renders `format`, drawing nothing.
    struct Renders(&'static str);

    impl lsdocs_plugin_sdk::Renderer for Renders {
        fn formats(&self) -> Vec<RenderFormat> {
            vec![RenderFormat {
                markup: (self.0 == "pdf").then(|| "typst".into()),
                ..RenderFormat::from(self.0)
            }]
        }

        async fn render(
            &self,
            _: lsdocs_protocol::RenderParams,
            _: &lsdocs_plugin_sdk::Context,
        ) -> lsdocs_plugin_sdk::PluginResult<lsdocs_protocol::RenderResult> {
            unreachable!("no build")
        }
    }

    fn defines_node(
        draws: &'static [&'static str],
    ) -> impl Fn(&lsdocs_plugin_sdk::Setup) -> Defines {
        move |_| Defines {
            nodes: vec![NodeDefinition {
                name: "custom:x".into(),
                draws: draws.iter().map(|&m| m.to_owned()).collect(),
                ..NodeDefinition::default()
            }],
            ..Defines::default()
        }
    }

    fn rendering() -> Builtins {
        Builtins::new()
            .with("html", || {
                Plugin::new("html", "0").renderer(Renders("html"))
            })
            .with("pdf", || Plugin::new("pdf", "0").renderer(Renders("pdf")))
            .with("other", || {
                Plugin::new("other", "0").renderer(Renders("html"))
            })
            .with("draws", || {
                Plugin::new("draws", "0").defines(defines_node(&["html", "typst"]))
            })
            .with("too", || {
                Plugin::new("too", "0").defines(defines_node(&["latex"]))
            })
    }

    async fn start_formats<const N: usize>(
        plugins: [&str; N],
        formats: &[&str],
    ) -> Result<Plugins, PluginError> {
        let formats: Vec<String> = formats.iter().map(|&f| f.to_owned()).collect();
        let init = InitializeParams::default();
        Plugins::start(
            &config(plugins),
            init,
            Path::new("."),
            &rendering(),
            &formats,
            true,
        )
        .await
    }

    #[tokio::test]
    async fn each_format_has_a_plan() {
        let plugins = start_formats(["draws", "html", "other", "pdf"], &["pdf", "html", "pdf"])
            .await
            .unwrap();
        let plans: Vec<_> = plugins
            .plans()
            .iter()
            .map(|p| (p.format.info().markup, p.renderer, p.drawn.clone()))
            .collect();
        let drawn = BTreeMap::from([("custom:x".to_owned(), 0)]);
        assert_eq!(
            plans,
            [
                ("typst".into(), Some(3), drawn.clone()),
                ("html".into(), Some(1), drawn)
            ]
        );
        let kinds = vec!["custom:x".to_owned()];
        assert_eq!(
            plugins.drawn_for(3),
            BTreeMap::from([("typst".into(), kinds)])
        );
        assert!(plugins.drawn_for(0).is_empty() && plugins.drawn_for(2).is_empty());
        plugins.stop().await;
    }

    #[tokio::test]
    async fn an_unknown_format_lists_the_known() {
        let message = |plugins, format| async move {
            let error = start_formats::<2>(plugins, &["html", format]).await;
            error.err().unwrap().to_string()
        };
        assert_eq!(
            message(["html", "pdf"], "pfd").await,
            "config: no configured plugin renders `pfd`; formats: html, pdf"
        );
        assert_eq!(
            message(["html", "other"], "pdf").await,
            "config: no configured plugin renders `pdf`; formats: html; \
             to get a PDF, build `latex` (the plugin render-latex) and run TeX on it"
        );
        let none = start_formats(["draws"], &["html"]).await.err().unwrap();
        assert_eq!(
            none.to_string(),
            "config: no configured plugin renders `html`; add the plugin render-html"
        );
    }

    /// Without output, no renderer is needed.
    #[tokio::test]
    async fn a_session_without_output_has_a_plan() {
        let plugins = start(&config(["a"]), InitializeParams::default(), &builtins())
            .await
            .unwrap();
        let [plan] = plugins.plans() else {
            unreachable!("one format")
        };
        assert_eq!((plan.format.name.as_str(), plan.renderer), ("html", None));
        plugins.stop().await;
    }

    #[tokio::test]
    async fn two_drawers_of_a_kind() {
        let error = start_formats(["html", "draws", "too"], &["html"]).await;
        let message = error.err().unwrap().to_string();
        assert!(
            message.contains("node `custom:x` is defined by both `p-draws` and `p-too`"),
            "{message}"
        );
        // Overridden, the later definition counts, which draws no HTML.
        let mut config = config(["html", "draws", "too"]);
        config.plugins[2].overrides = vec![lsdocs_config::DefinitionRef::Node("custom:x".into())];
        for (format, kinds) in [("html", 0), ("latex", 1)] {
            let plugins = Plugins::start(
                &config,
                InitializeParams::default(),
                Path::new("."),
                &rendering(),
                &[format.to_owned()],
                false,
            )
            .await
            .unwrap();
            assert_eq!(plugins.plans()[0].drawn.len(), kinds, "{format}");
            plugins.stop().await;
        }
    }

    #[tokio::test]
    async fn start_merges_syntax_in_config_order() {
        let plugins = start(
            &config(["a", "b"]),
            InitializeParams::default(),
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
        let plugins = start(&config(["fr", "a", "v"]), versioned(false), &prefixing())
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
        let err = start(&config(["fr", "a"]), versioned(true), &prefixing())
            .await
            .err()
            .unwrap();
        let message = err.to_string();
        assert!(
            message.contains("no configured plugin builds versions"),
            "{message}"
        );
        assert!(message.contains("2.1"), "{message}");
        let plugins = start(&config(["fr", "v"]), versioned(true), &prefixing())
            .await
            .unwrap();
        plugins.stop().await;
    }

    #[tokio::test]
    async fn start_fails_on_an_unknown_builtin() {
        let err = start(
            &config(["a", "nope"]),
            InitializeParams::default(),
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
        let mut plugins = start(
            &config(["a", "b"]),
            InitializeParams::default(),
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
