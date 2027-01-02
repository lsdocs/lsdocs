//! What a session's builds run for each of its formats.

use std::collections::BTreeMap;
use std::sync::Arc;

use lsdocs_protocol::RenderFormat;

use crate::collections::{self, CollectionPlan};
use crate::definitions::Resolved;
use crate::graph::{self, BuildGraph, PluginHooks};
use crate::{PluginClient, PluginError};

/// What a build of one format runs.
#[derive(Debug, Clone)]
pub struct FormatPlan {
    /// The format, as its renderer declared it.
    pub format: RenderFormat,
    /// The client that renders it (an index into
    /// [`Plugins::clients`](crate::Plugins::clients)): the first that does.
    /// None only in a session without output, which needs no renderer.
    pub renderer: Option<usize>,
    /// The hooks that run for it, ordered.
    pub graph: BuildGraph,
    /// Its collections.
    pub collections: CollectionPlan,
    /// For each node kind that a plugin draws in its markup, the client
    /// that does.
    pub drawn: BTreeMap<String, usize>,
}

/// Plans each of `formats` (names; one given twice counts once), in order.
/// Without `output`, a format need not have a renderer.
pub(crate) fn plan(
    entries: &[lsdocs_config::Plugin],
    clients: &[Arc<PluginClient>],
    resolved: &Resolved,
    formats: &[String],
    output: bool,
) -> Result<Vec<FormatPlan>, PluginError> {
    let hooks: Vec<_> = entries
        .iter()
        .zip(clients)
        .map(|(entry, client)| {
            let capabilities = client.capabilities();
            let render = capabilities.render.as_ref();
            PluginHooks {
                name: client.plugin_name().to_owned(),
                config_name: entry.name.clone(),
                hooks: capabilities.hooks.clone(),
                render: render.map(|r| (r.reads.clone(), r.writes.clone())),
                formats: render
                    .iter()
                    .flat_map(|r| &r.formats)
                    .map(|f| f.name.clone())
                    .collect(),
            }
        })
        .collect();
    let mut plans: Vec<FormatPlan> = Vec::new();
    for name in formats {
        if plans.iter().any(|p| p.format.name == *name) {
            continue;
        }
        let renderer = graph::renderer(&hooks, name);
        let format = match renderer.and_then(|p| clients[p].capabilities().render.as_ref()) {
            Some(render) => render.formats.iter().find(|f| f.name == *name).cloned(),
            None if output => return Err(PluginError::Config(unknown(name, &hooks))),
            None => None,
        };
        let format = format.unwrap_or_else(|| RenderFormat::from(name.as_str()));
        let config = |e: &dyn std::fmt::Display| PluginError::Config(e.to_string());
        let collections = collections::plan_collections(&hooks, name).map_err(|e| config(&e))?;
        let graph = graph::build_graph(&hooks, name).map_err(|e| config(&e))?;
        plans.push(FormatPlan {
            drawn: drawn(clients, resolved, &format.info().markup),
            format,
            renderer,
            graph,
            collections,
        });
    }
    Ok(plans)
}

/// For each kind drawn in `markup`, the client that does: the one whose
/// definition of it counts.
fn drawn(
    clients: &[Arc<PluginClient>],
    resolved: &Resolved,
    markup: &str,
) -> BTreeMap<String, usize> {
    let mut drawn = BTreeMap::new();
    for (i, client) in clients.iter().enumerate() {
        for node in &client.capabilities().defines.nodes {
            if resolved.node_owners.get(&node.name).map(String::as_str) == Some(client.name())
                && node.draws.iter().any(|m| m == markup)
            {
                drawn.insert(node.name.clone(), i);
            }
        }
    }
    drawn
}

/// Why there is no build of `format`: the formats there are, and the plugin
/// that would render it, or another way to it, if that is known.
fn unknown(format: &str, plugins: &[PluginHooks]) -> String {
    let mut message = format!("no configured plugin renders `{format}`");
    let mut known: Vec<&str> = Vec::new();
    for name in plugins.iter().flat_map(|p| &p.formats) {
        if !known.contains(&name.as_str()) {
            known.push(name);
        }
    }
    if !known.is_empty() {
        message.push_str(&format!("; formats: {}", known.join(", ")));
    }
    match format {
        "html" | "latex" => message.push_str(&format!("; add the plugin render-{format}")),
        "pdf" => message.push_str(
            "; to get a PDF, build `latex` (the plugin render-latex) and run TeX on it",
        ),
        _ => {}
    }
    message
}
