//! Answering `host/render`: nodes go to the plugins that draw them, in
//! rounds, until nothing is left to draw.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use lsdocs_plugin_sdk::draw::in_rounds;
use lsdocs_protocol::{DrawParams, DrawResult, FileContent, HostRenderParams};

use crate::{FormatPlan, PluginClient};

/// The plugins that draw nodes. Weak, as those that [`Events`] has for
/// `host/parse`.
///
/// [`Events`]: crate::plugin::Events
#[derive(Debug, Default)]
pub(crate) struct Drawers {
    clients: Vec<Weak<PluginClient>>,
    /// By the name of a format, the client that draws each kind in it.
    formats: BTreeMap<String, BTreeMap<String, usize>>,
}

impl Drawers {
    /// What `plans` say that `clients` draw.
    pub fn new(clients: &[Arc<PluginClient>], plans: &[FormatPlan]) -> Self {
        Self {
            clients: clients.iter().map(Arc::downgrade).collect(),
            formats: plans
                .iter()
                .map(|plan| (plan.format.name.clone(), plan.drawn.clone()))
                .collect(),
        }
    }

    /// Answers `host/render`.
    pub async fn render(&self, params: HostRenderParams) -> Result<DrawResult, String> {
        let Some(drawn) = self.formats.get(&params.format.name) else {
            return Err(format!(
                "the format `{}` is not being built",
                params.format.name
            ));
        };
        in_rounds(
            params,
            |kind| drawn.get(kind).copied(),
            |plugin, params| self.draw(plugin, params),
        )
        .await
    }

    async fn draw(&self, plugin: usize, params: DrawParams) -> Result<DrawResult, String> {
        let client = self.clients.get(plugin).and_then(Weak::upgrade);
        let client = client.ok_or("the plugin that draws a node has stopped")?;
        let mut result = client.draw(params).await.map_err(|e| e.to_string())?;
        // The renderer has another stash.
        for file in &mut result.files {
            if let FileContent::Stash(path) = &mut file.content {
                *path = client.stash().join(&*path).to_string_lossy().into_owned();
            }
        }
        Ok(result)
    }
}
