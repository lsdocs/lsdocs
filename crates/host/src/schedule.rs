//! Runs the hooks of the build graph (see "Running the graph" in
//! `spec/wire.md`).
//!
//! The graph is fixed when the plugins start ([`Plugins::graph`]); this
//! module walks it for one build. It is driven by one coordinator loop that
//! owns every document and all scheduling state; plugin requests run as
//! tasks in a [`JoinSet`] and report back to it. Nothing waits inside a
//! task for another task, so nothing can be left waiting on a barrier.
//!
//! - **Nodes.** Every project hook is a node, and so is every export some
//!   hook reads (an export barrier). A node *fires* once: a project hook
//!   by running, an export by being sent (`export`) to every plugin with a
//!   hook that reads it.
//! - **Gates.** Before a document hook runs on a document, every node it
//!   comes after must have fired: each project hook that precedes it in
//!   the graph and each export it reads. Until then the document is
//!   parked. Otherwise the hook runs if [`PluginClient::hook_wants`] the
//!   document as it is now, and is skipped if not.
//! - **Latches.** A node fires once every node it comes after has fired
//!   and every document is past the document hooks it waits for (for a
//!   project hook, those preceding it; for an export, its writers). Each
//!   node counts the documents still short of them; a document is counted
//!   off after its last such hook, run or skipped.
//! - **Generated documents** (from a project hook) are checked (a safe,
//!   free path), marked `generated`, normalized and added to the latches
//!   of the nodes they can still reach, before the hook counts as fired;
//!   then they walk the document hooks the generating hook precedes.
//! - **Errors.** The first error a task returns stops the loop; dropping
//!   the [`JoinSet`] aborts every task still running.
//!
//! An export's writers are the hooks that name it in `writes`, plus hooks
//! writing `any` (legacy transformers export what they collect that way)
//! that precede every hook reading it and do not read it themselves.
//! Document hooks' values are merged into a map from document source to
//! value; a project hook writing the export gives the whole value.
//!
//! The order of the output does not depend on timing: each document only
//! changes on its own walk, in graph order; export maps are keyed by
//! source; diagnostics are gathered by (graph position, document) and
//! sorted; generated documents follow the parsed ones in the order of the
//! hooks that made them; and link targets and generated documents'
//! normalization only see the documents of generating hooks that precede
//! the hook in question.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use lsdocs_protocol::doctree::{Document, Value};
use lsdocs_protocol::{
    Data, Diagnostic, HookDocumentParams, HookDocumentResult, HookProjectParams, HookProjectResult,
    OutputFile, RenderedPage, Scope, Severity, Stage,
};
use lsdocs_runtime::graph::{BuildGraph, HookRef};
use lsdocs_runtime::{PluginClient, Plugins};
use tokio::task::JoinSet;

use crate::cache::{self, Cache};
use crate::{BuildReport, HostError, add_dependencies, is_safe_output_path, normalize};

/// The export of rendered pages the host provides to `assemble` hooks.
const PAGES: &str = "pages";

/// What the pre-render hooks exported, for [`run_assemble`].
#[derive(Debug, Default)]
pub(crate) struct Exported {
    /// Every export sent, by name, with a digest of its value (empty
    /// without a cache).
    exports: BTreeMap<String, Vec<u8>>,
    /// Every `export` request sent: the plugin's index and the export's
    /// name.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) delivered: Vec<(usize, String)>,
}

/// Runs the hooks of the stages before render over `documents`, which
/// are normalized. Generated documents are added after the parsed ones.
/// Diagnostics and dependencies go to `report`.
pub(crate) async fn run_pre_render(
    plugins: &Plugins,
    documents: &mut Vec<Document>,
    cache: &Option<Arc<Cache>>,
    report: &mut BuildReport,
    root: &Path,
) -> Result<Exported, HostError> {
    let mut run = Run::new(plugins, cache, false, BTreeMap::new());
    for (i, document) in std::mem::take(documents).into_iter().enumerate() {
        run.parsed_sources.insert(document.source.clone());
        run.add_document(document, None, (0, i));
    }
    run.all_sources = run.parsed_sources.clone();
    run.drive().await?;

    let mut docs: Vec<DocState> = std::mem::take(&mut run.docs);
    docs.sort_by_key(|d| d.key);
    documents.extend(docs.into_iter().filter_map(|d| d.document));
    run.diagnostics.sort_by_key(|(key, _)| *key);
    for (_, diagnostics) in std::mem::take(&mut run.diagnostics) {
        report.diagnostics.extend(diagnostics);
    }
    add_dependencies(report, root, &run.dependencies);
    let exports = run
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Export(name) => Some((name.clone(), n.digest.clone())),
            NodeKind::Project(_) => None,
        })
        .collect();
    Ok(Exported {
        exports,
        delivered: run.delivered,
    })
}

/// Runs the `assemble` hooks with the `pages` export, after render, and
/// returns the files they made. Files are taken from the renderer's
/// hooks first (plugin index `renderer`), then in config order; a file
/// whose path is not safe or is in `taken` is dropped with an error.
/// `taken` gets every path kept.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_assemble(
    plugins: &Plugins,
    pages: Vec<RenderedPage>,
    exported: &Exported,
    renderer: Option<usize>,
    taken: &mut HashSet<String>,
    cache: &Option<Arc<Cache>>,
    report: &mut BuildReport,
    root: &Path,
) -> Result<Vec<OutputFile>, HostError> {
    let pages = serde_json::to_value(&pages).unwrap_or_default();
    let mut provided: BTreeMap<String, Provided> = exported
        .exports
        .iter()
        .map(|(name, digest)| (name.clone(), Provided::Sent(digest.clone())))
        .collect();
    provided.insert(PAGES.into(), Provided::Send(Arc::new(pages)));
    let mut run = Run::new(plugins, cache, true, provided);
    run.drive().await?;
    add_dependencies(report, root, &run.dependencies);

    let clients = plugins.clients();
    let mut results = std::mem::take(&mut run.project_results);
    results.sort_by_key(|(h, _)| run.rank[h]);
    let order = renderer
        .into_iter()
        .chain((0..clients.len()).filter(|&p| Some(p) != renderer));
    let mut files = Vec::new();
    for plugin in order {
        for (_, result) in results.iter_mut().filter(|(h, _)| h.plugin == plugin) {
            report
                .diagnostics
                .extend(std::mem::take(&mut result.diagnostics));
            for file in std::mem::take(&mut result.files) {
                if !is_safe_output_path(&file.path) || !taken.insert(file.path.clone()) {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "plugin `{}` returned an output file with an invalid or taken path `{}`",
                            clients[plugin].name(),
                            file.path
                        ),
                        ..Diagnostic::default()
                    });
                    continue;
                }
                files.push(file);
            }
        }
    }
    Ok(files)
}

/// An export the host already has when a run starts.
enum Provided {
    /// Sent in an earlier run; its digest.
    Sent(Vec<u8>),
    /// To send at the start of this run.
    Send(Arc<Value>),
}

/// Where a diagnostic sorts: the hook's graph position, then the
/// document (`(0, i)` for the `i`th parsed one, `(1 + position of the
/// generating hook, n)` for the `n`th it generated; `(usize::MAX, 0)` for
/// a project hook), then a sub-order within one hook's result.
type Key = (usize, (usize, usize), usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fire {
    Waiting,
    Running,
    Fired,
}

#[derive(Debug)]
enum NodeKind {
    Project(HookRef),
    Export(String),
}

struct NodeState {
    kind: NodeKind,
    /// Nodes that must fire first.
    preds: Vec<usize>,
    /// Document hooks (indices into `Run::doc_hooks`) every document must
    /// be past first.
    latch: Vec<bool>,
    /// Documents not yet past them.
    remaining: usize,
    state: Fire,
    /// An export's writers.
    writers: HashSet<HookRef>,
    /// An export's project-hook writer, which gives its whole value.
    project_writer: Option<HookRef>,
    /// An export's values from document hooks, by source.
    values: BTreeMap<String, Value>,
    /// An export's value from its project-hook writer.
    whole: Option<Value>,
    /// An export the host provides.
    provided: Option<Provided>,
    /// With a cache: an export's value digest, or a project hook's result
    /// digest.
    digest: Vec<u8>,
}

impl NodeState {
    fn new(kind: NodeKind, doc_hooks: usize) -> Self {
        Self {
            kind,
            preds: Vec::new(),
            latch: vec![false; doc_hooks],
            remaining: 0,
            state: Fire::Waiting,
            writers: HashSet::new(),
            project_writer: None,
            values: BTreeMap::new(),
            whole: None,
            provided: None,
            digest: Vec::new(),
        }
    }
}

/// The document hooks a document walks, and where it is counted off.
struct Template {
    /// Indices into `Run::doc_hooks`, in order.
    hooks: Vec<usize>,
    /// For each position in `hooks`, the nodes whose latch the document
    /// leaves after it.
    finish_at: Vec<Vec<usize>>,
    /// Every node whose latch the document is in.
    counts: Vec<usize>,
}

struct DocState {
    /// `None` while a hook has it.
    document: Option<Document>,
    template: usize,
    /// Position in the template's hooks.
    cursor: usize,
    /// Sort key (see [`Key`]).
    key: (usize, usize),
    running: bool,
    done: bool,
}

/// What a task did.
enum Done {
    Document {
        doc: usize,
        document: Document,
        result: HookDocumentResult,
    },
    Project {
        node: usize,
        result: HookProjectResult,
    },
    Delivered {
        node: usize,
        to: Vec<usize>,
    },
}

struct Run<'a> {
    clients: &'a [Arc<PluginClient>],
    graph: &'a BuildGraph,
    cache: Option<Arc<Cache>>,
    /// Whether this is the `assemble` run (no documents; project results
    /// are kept for the caller).
    assemble: bool,
    /// Each hook's position in the graph order.
    rank: HashMap<HookRef, usize>,
    /// This run's document hooks, in graph order.
    doc_hooks: Vec<HookRef>,
    nodes: Vec<NodeState>,
    exports: HashMap<String, usize>,
    /// For each document hook, the nodes that must fire before it runs.
    gates: Vec<Vec<usize>>,
    templates: Vec<Template>,
    template_of: HashMap<Option<HookRef>, usize>,
    docs: Vec<DocState>,
    parked: Vec<usize>,
    parsed_sources: BTreeSet<String>,
    /// Every document's source, for the generated documents' check.
    all_sources: BTreeSet<String>,
    /// Generated documents: the generating hook and the source.
    generated: Vec<(HookRef, String)>,
    /// The sources a document hook's link targets are set among.
    link_sources: HashMap<usize, Arc<BTreeSet<String>>>,
    diagnostics: Vec<(Key, Vec<Diagnostic>)>,
    dependencies: Vec<String>,
    project_results: Vec<(HookRef, HookProjectResult)>,
    delivered: Vec<(usize, String)>,
    tasks: JoinSet<Result<Done, HostError>>,
}

/// Whether `list` names the export `name`.
fn names_export(list: Option<&Vec<Data>>, name: &str) -> bool {
    list.into_iter()
        .flatten()
        .any(|d| matches!(d, Data::Export(x) if x == name))
}

impl<'a> Run<'a> {
    fn new(
        plugins: &'a Plugins,
        cache: &Option<Arc<Cache>>,
        assemble: bool,
        mut provided: BTreeMap<String, Provided>,
    ) -> Self {
        let graph = plugins.graph();
        let in_run = |h: &HookRef| (graph.decl(*h).stage == Stage::Assemble) == assemble;
        let rank: HashMap<HookRef, usize> = graph
            .order
            .iter()
            .enumerate()
            .map(|(i, h)| (*h, i))
            .collect();
        let hooks: Vec<HookRef> = graph.order.iter().copied().filter(in_run).collect();
        let doc_hooks: Vec<HookRef> = hooks
            .iter()
            .copied()
            .filter(|h| graph.decl(*h).scope == Scope::Document)
            .collect();
        let mut nodes = Vec::new();
        let mut projects = Vec::new();
        for &h in &hooks {
            if graph.decl(h).scope == Scope::Project {
                projects.push((nodes.len(), h));
                nodes.push(NodeState::new(NodeKind::Project(h), doc_hooks.len()));
            }
        }

        // Exports: every name some hook (of any stage) reads.
        let read_anywhere: BTreeSet<String> = graph
            .order
            .iter()
            .flat_map(|&h| graph.decl(h).reads.iter().flatten())
            .filter_map(|d| match d {
                Data::Export(x) => Some(x.clone()),
                _ => None,
            })
            .chain(provided.keys().cloned())
            .collect();
        let mut exports = HashMap::new();
        for name in read_anywhere {
            let mut node = NodeState::new(NodeKind::Export(name.clone()), doc_hooks.len());
            if let Some(p) = provided.remove(&name) {
                node.provided = Some(p);
            } else {
                if name == PAGES && !assemble {
                    continue;
                }
                let readers: Vec<HookRef> = hooks
                    .iter()
                    .copied()
                    .filter(|&h| names_export(graph.decl(h).reads.as_ref(), &name))
                    .collect();
                let explicit: Vec<HookRef> = hooks
                    .iter()
                    .copied()
                    .filter(|&h| names_export(graph.decl(h).writes.as_ref(), &name))
                    .collect();
                if explicit.is_empty() && readers.is_empty() {
                    continue;
                }
                let any_writers = hooks.iter().copied().filter(|&h| {
                    !readers.is_empty()
                        && !readers.contains(&h)
                        && graph
                            .decl(h)
                            .writes()
                            .iter()
                            .any(|d| matches!(d, Data::Any(_)))
                        && readers.iter().all(|&r| graph.precedes(h, r))
                });
                node.writers = explicit.iter().copied().chain(any_writers).collect();
                node.project_writer = explicit
                    .iter()
                    .copied()
                    .find(|&h| graph.decl(h).scope == Scope::Project);
                for (i, h) in doc_hooks.iter().enumerate() {
                    node.latch[i] = node.writers.contains(h);
                }
                for &(n, q) in &projects {
                    if node.writers.iter().any(|&w| w == q || graph.precedes(q, w)) {
                        node.preds.push(n);
                    }
                }
            }
            exports.insert(name, nodes.len());
            nodes.push(node);
        }

        // Project hooks wait for the project hooks before them, the exports
        // they read and every document past the document hooks before them.
        for &(n, q) in &projects {
            let mut preds: Vec<usize> = projects
                .iter()
                .filter(|&&(_, q2)| graph.precedes(q2, q))
                .map(|&(m, _)| m)
                .collect();
            preds.extend(
                exports
                    .iter()
                    .filter(|(name, _)| names_export(graph.decl(q).reads.as_ref(), name))
                    .map(|(_, &m)| m),
            );
            preds.sort_unstable();
            nodes[n].preds = preds;
            for (i, &h) in doc_hooks.iter().enumerate() {
                nodes[n].latch[i] = graph.precedes(h, q);
            }
        }

        let gates = doc_hooks
            .iter()
            .map(|&h| {
                let mut gates: Vec<usize> = projects
                    .iter()
                    .filter(|&&(_, q)| graph.precedes(q, h))
                    .map(|&(n, _)| n)
                    .collect();
                gates.extend(
                    exports
                        .iter()
                        .filter(|(name, _)| names_export(graph.decl(h).reads.as_ref(), name))
                        .map(|(_, &n)| n),
                );
                gates.sort_unstable();
                gates
            })
            .collect();

        Self {
            clients: plugins.clients(),
            graph,
            cache: cache.clone(),
            assemble,
            rank,
            doc_hooks,
            nodes,
            exports,
            gates,
            templates: Vec::new(),
            template_of: HashMap::new(),
            docs: Vec::new(),
            parked: Vec::new(),
            parsed_sources: BTreeSet::new(),
            all_sources: BTreeSet::new(),
            generated: Vec::new(),
            link_sources: HashMap::new(),
            diagnostics: Vec::new(),
            dependencies: Vec::new(),
            project_results: Vec::new(),
            delivered: Vec::new(),
            tasks: JoinSet::new(),
        }
    }

    /// The template for documents starting after the project hook
    /// `start` (every document hook, for `None`).
    fn template(&mut self, start: Option<HookRef>) -> usize {
        if let Some(&t) = self.template_of.get(&start) {
            return t;
        }
        let hooks: Vec<usize> = (0..self.doc_hooks.len())
            .filter(|&i| start.is_none_or(|g| self.graph.precedes(g, self.doc_hooks[i])))
            .collect();
        let mut finish_at = vec![Vec::new(); hooks.len()];
        let mut counts = Vec::new();
        for (n, node) in self.nodes.iter().enumerate() {
            if let Some(last) = hooks.iter().rposition(|&i| node.latch[i]) {
                finish_at[last].push(n);
                counts.push(n);
            }
        }
        self.templates.push(Template {
            hooks,
            finish_at,
            counts,
        });
        self.template_of.insert(start, self.templates.len() - 1);
        self.templates.len() - 1
    }

    /// Adds a document that walks the hooks after `start`, counting it in
    /// the latches it is part of.
    fn add_document(&mut self, document: Document, start: Option<HookRef>, key: (usize, usize)) {
        let template = self.template(start);
        for &n in &self.templates[template].counts {
            let node = &mut self.nodes[n];
            if node.state == Fire::Waiting {
                node.remaining += 1;
            } else {
                tracing::warn!(
                    "schedule: {:?} fired before a document it waits for",
                    node.kind
                );
            }
        }
        self.docs.push(DocState {
            document: Some(document),
            template,
            cursor: 0,
            key,
            running: false,
            done: false,
        });
    }

    /// Runs the graph to the end, or to the first error.
    async fn drive(&mut self) -> Result<(), HostError> {
        for d in 0..self.docs.len() {
            self.advance(d);
        }
        self.fire_ready();
        while let Some(joined) = self.tasks.join_next().await {
            let done = match joined {
                Ok(done) => done?,
                Err(e) => match e.try_into_panic() {
                    Ok(panic) => std::panic::resume_unwind(panic),
                    Err(e) => return Err(HostError::Internal(format!("a hook task failed: {e}"))),
                },
            };
            match done {
                Done::Document {
                    doc,
                    document,
                    result,
                } => self.document_done(doc, document, result),
                Done::Project { node, result } => self.project_done(node, result),
                Done::Delivered { node, to } => {
                    if let NodeKind::Export(name) = &self.nodes[node].kind {
                        self.delivered
                            .extend(to.into_iter().map(|p| (p, name.clone())));
                    }
                    self.fired(node);
                }
            }
            self.fire_ready();
        }
        let stuck: Vec<String> = self
            .nodes
            .iter()
            .filter(|n| n.state != Fire::Fired)
            .map(|n| match &n.kind {
                NodeKind::Project(h) => self.graph.label(*h),
                NodeKind::Export(x) => format!("export `{x}`"),
            })
            .collect();
        let waiting = self.docs.iter().filter(|d| !d.done).count();
        if !stuck.is_empty() || waiting > 0 {
            return Err(HostError::Internal(format!(
                "the build graph stalled with {waiting} document(s) waiting and these not run: {}",
                stuck.join(", ")
            )));
        }
        Ok(())
    }

    /// Moves document `d` along its walk until a hook runs on it, it waits
    /// for a gate, or it is done.
    fn advance(&mut self, d: usize) {
        loop {
            let doc = &self.docs[d];
            if doc.running || doc.done {
                return;
            }
            let template = &self.templates[doc.template];
            let Some(&hi) = template.hooks.get(doc.cursor) else {
                self.docs[d].done = true;
                return;
            };
            if !self.gates[hi]
                .iter()
                .all(|&n| self.nodes[n].state == Fire::Fired)
            {
                self.parked.push(d);
                return;
            }
            let h = self.doc_hooks[hi];
            let client = &self.clients[h.plugin];
            let id = &self.graph.decl(h).id;
            let Some(document) = &doc.document else {
                return;
            };
            if client.hook_wants(id, document) {
                self.spawn_document(d, h);
                return;
            }
            self.pass(d);
        }
    }

    /// Counts document `d` past its current hook.
    fn pass(&mut self, d: usize) {
        let doc = &mut self.docs[d];
        for &n in &self.templates[doc.template].finish_at[doc.cursor] {
            self.nodes[n].remaining -= 1;
        }
        doc.cursor += 1;
    }

    /// The digests a document hook's cache key covers besides the
    /// document: each export it reads, and each earlier project hook of
    /// its own plugin (whose result the plugin may keep and use, as a
    /// legacy transformer's generated documents).
    fn key_extra(&self, h: HookRef, hi: usize) -> Vec<u8> {
        if self.cache.is_none() {
            return Vec::new();
        }
        let mut extra = Vec::new();
        for &n in &self.gates[hi] {
            let node = &self.nodes[n];
            let counts = match node.kind {
                NodeKind::Export(_) => true,
                NodeKind::Project(q) => q.plugin == h.plugin,
            };
            if counts {
                extra.extend_from_slice(&node.digest);
            }
        }
        extra
    }

    fn spawn_document(&mut self, d: usize, h: HookRef) {
        let hi = self.templates[self.docs[d].template].hooks[self.docs[d].cursor];
        let extra = self.key_extra(h, hi);
        let doc = &mut self.docs[d];
        let Some(document) = doc.document.take() else {
            return;
        };
        doc.running = true;
        let client = Arc::clone(&self.clients[h.plugin]);
        let cache = self.cache.clone();
        let id = self.graph.decl(h).id.clone();
        tracing::trace!("hook {}: {}", self.graph.label(h), document.source);
        self.tasks.spawn(async move {
            let phase = format!("hook/document {id}");
            let key = cache::document_key(&cache, &client, &phase, &document, &extra);
            if let Some(result) = cache::get(&cache, &key) {
                return Ok(Done::Document {
                    doc: d,
                    document,
                    result,
                });
            }
            let result = client
                .hook_document(HookDocumentParams {
                    hook: id,
                    document: document.clone(),
                })
                .await?;
            cache::put(&cache, &key, &result, &result.dependencies);
            Ok(Done::Document {
                doc: d,
                document,
                result,
            })
        });
    }

    /// Applies a document hook's result.
    fn document_done(&mut self, d: usize, mut document: Document, result: HookDocumentResult) {
        let hi = self.templates[self.docs[d].template].hooks[self.docs[d].cursor];
        let h = self.doc_hooks[hi];
        let source = document.source.clone();
        // No `document` means the tree is unchanged (a hook that only
        // inspects, or a legacy `read`).
        if let Some(mut changed) = result.document {
            changed.source = source.clone();
            document = changed;
        }
        if let Some(patch) = result.metadata {
            for (key, value) in patch {
                if value.is_null() {
                    document.metadata.remove(&key);
                } else {
                    document.metadata.insert(key, value);
                }
            }
        }
        for (name, value) in result.exports {
            match self.exports.get(&name) {
                Some(&n) if self.nodes[n].writers.contains(&h) => {
                    self.nodes[n].values.insert(source.clone(), value);
                }
                _ => tracing::debug!(
                    "hook {} exported `{name}`, which it does not write or no hook reads",
                    self.graph.label(h)
                ),
            }
        }
        let writes_links = self
            .graph
            .decl(h)
            .writes()
            .iter()
            .any(|d| matches!(d, Data::Any(_)) || matches!(d, Data::Node(k) if k == "link"));
        if writes_links {
            let sources = self.link_sources(hi);
            normalize::link_targets(&mut document, &sources);
        }
        let diagnostics: Vec<Diagnostic> = result
            .diagnostics
            .into_iter()
            .map(|mut diag| {
                diag.source.get_or_insert_with(|| source.clone());
                diag
            })
            .collect();
        if !diagnostics.is_empty() {
            self.diagnostics
                .push(((self.rank[&h], self.docs[d].key, 0), diagnostics));
        }
        self.dependencies.extend(result.dependencies);
        let doc = &mut self.docs[d];
        doc.document = Some(document);
        doc.running = false;
        self.pass(d);
        self.advance(d);
    }

    /// The parsed documents and those generated by project hooks before
    /// `h`.
    fn sources_before(&self, h: HookRef) -> BTreeSet<String> {
        let mut sources = self.parsed_sources.clone();
        sources.extend(
            self.generated
                .iter()
                .filter(|(g, _)| self.graph.precedes(*g, h))
                .map(|(_, s)| s.clone()),
        );
        sources
    }

    /// [`Run::sources_before`] the document hook `hi`, computed when it
    /// first runs (by then every hook generating before it has run).
    fn link_sources(&mut self, hi: usize) -> Arc<BTreeSet<String>> {
        if let Some(sources) = self.link_sources.get(&hi) {
            return Arc::clone(sources);
        }
        let sources = Arc::new(self.sources_before(self.doc_hooks[hi]));
        self.link_sources.insert(hi, Arc::clone(&sources));
        sources
    }

    /// Starts every node that can fire, until none can.
    fn fire_ready(&mut self) {
        loop {
            let ready = (0..self.nodes.len()).find(|&n| {
                let node = &self.nodes[n];
                node.state == Fire::Waiting
                    && node.remaining == 0
                    && node
                        .preds
                        .iter()
                        .all(|&p| self.nodes[p].state == Fire::Fired)
            });
            match ready {
                Some(n) => self.fire(n),
                None => return,
            }
        }
    }

    fn fire(&mut self, n: usize) {
        self.nodes[n].state = Fire::Running;
        match &self.nodes[n].kind {
            NodeKind::Project(q) => {
                let q = *q;
                self.spawn_project(n, q);
            }
            NodeKind::Export(name) => {
                let name = name.clone();
                self.send_export(n, name);
            }
        }
    }

    fn spawn_project(&mut self, n: usize, q: HookRef) {
        let decl = self.graph.decl(q);
        let id = decl.id.clone();
        // A hook reading `any` may read what no key covers.
        let cacheable = !decl.reads().iter().any(|d| matches!(d, Data::Any(_)));
        let parts: Vec<&[u8]> = self.nodes[n]
            .preds
            .iter()
            .filter(|&&p| {
                matches!(&self.nodes[p].kind, NodeKind::Export(x) if names_export(decl.reads.as_ref(), x))
            })
            .map(|&p| self.nodes[p].digest.as_slice())
            .collect();
        let phase = format!("hook/project {id}");
        let client = Arc::clone(&self.clients[q.plugin]);
        let key = match &self.cache {
            Some(cache) if cacheable => {
                let mut all: Vec<&[u8]> = vec![phase.as_bytes()];
                all.extend(parts);
                cache.key(&client, "hook/project", &all)
            }
            _ => None,
        };
        let cache = self.cache.clone();
        tracing::debug!("hook {}", self.graph.label(q));
        self.tasks.spawn(async move {
            if let Some(result) = cache::get(&cache, &key) {
                return Ok(Done::Project { node: n, result });
            }
            let result = client.hook_project(HookProjectParams { hook: id }).await?;
            cache::put(&cache, &key, &result, &result.dependencies);
            Ok(Done::Project { node: n, result })
        });
    }

    /// Applies a project hook's result.
    fn project_done(&mut self, n: usize, mut result: HookProjectResult) {
        let NodeKind::Project(q) = self.nodes[n].kind else {
            return;
        };
        let rank = self.rank[&q];
        if self.cache.is_some() {
            self.nodes[n].digest = cache::digest(&(&result.exports, &result.documents));
        }
        for (name, value) in std::mem::take(&mut result.exports) {
            match self.exports.get(&name) {
                Some(&x) if self.nodes[x].project_writer == Some(q) => {
                    self.nodes[x].whole = Some(value);
                }
                _ => tracing::debug!(
                    "hook {} exported `{name}`, which it does not write or no hook reads",
                    self.graph.label(q)
                ),
            }
        }
        self.dependencies
            .extend(std::mem::take(&mut result.dependencies));
        let documents = std::mem::take(&mut result.documents);
        let first_new = self.docs.len();
        if self.assemble {
            if !documents.is_empty() {
                tracing::warn!(
                    "hook {} generated documents after render; they are ignored",
                    self.graph.label(q)
                );
            }
            self.project_results.push((q, result));
        } else {
            if !result.files.is_empty() {
                tracing::warn!(
                    "hook {} returned output files before render; they are ignored",
                    self.graph.label(q)
                );
            }
            if !result.diagnostics.is_empty() {
                self.diagnostics
                    .push(((rank, (usize::MAX, 0), 0), result.diagnostics));
            }
            self.add_generated(q, documents);
        }
        self.fired(n);
        for d in first_new..self.docs.len() {
            self.advance(d);
        }
    }

    /// Checks, marks and normalizes documents the project hook `g`
    /// generated, and adds them.
    fn add_generated(&mut self, g: HookRef, documents: Vec<Document>) {
        if documents.is_empty() {
            return;
        }
        let rank = self.rank[&g];
        let mut problems = Vec::new();
        let mut new = Vec::new();
        for mut document in documents {
            if !is_safe_output_path(&document.source)
                || !self.all_sources.insert(document.source.clone())
            {
                problems.push(Diagnostic {
                    severity: Severity::Error,
                    message: format!(
                        "plugin `{}` generated a document at `{}`, which is taken or not a valid path",
                        self.clients[g.plugin].name(),
                        document.source
                    ),
                    ..Diagnostic::default()
                });
                continue;
            }
            // Marked, so themes can tell it has no source file (no edit
            // link, say).
            document
                .metadata
                .insert("generated".into(), Value::Bool(true));
            new.push(document);
        }
        let mut sources = self.sources_before(g);
        sources.extend(new.iter().map(|d| d.source.clone()));
        let normalized = normalize::normalize_among(&mut new, &sources);
        for (sub, diagnostics) in [(1, problems), (2, normalized)] {
            if !diagnostics.is_empty() {
                self.diagnostics
                    .push(((rank, (usize::MAX, 0), sub), diagnostics));
            }
        }
        for (i, document) in new.into_iter().enumerate() {
            self.generated.push((g, document.source.clone()));
            self.add_document(document, Some(g), (rank + 1, i));
        }
    }

    /// Sends the export of node `n` to every plugin with a hook that
    /// reads it and has not been sent it.
    fn send_export(&mut self, n: usize, name: String) {
        let node = &mut self.nodes[n];
        let value = match node.provided.take() {
            Some(Provided::Sent(digest)) => {
                node.digest = digest;
                self.fired(n);
                return;
            }
            Some(Provided::Send(value)) => value,
            None => Arc::new(match node.project_writer {
                Some(_) => node.whole.take().unwrap_or(Value::Null),
                None => Value::Object(std::mem::take(&mut node.values).into_iter().collect()),
            }),
        };
        if self.cache.is_some() {
            node.digest = cache::digest(&*value);
        }
        let to: Vec<usize> = (0..self.clients.len())
            .filter(|&p| {
                self.graph.order.iter().any(|h| {
                    h.plugin == p && names_export(self.graph.decl(*h).reads.as_ref(), &name)
                })
            })
            .collect();
        if to.is_empty() {
            self.fired(n);
            return;
        }
        let clients: Vec<Arc<PluginClient>> =
            to.iter().map(|&p| Arc::clone(&self.clients[p])).collect();
        tracing::debug!("export `{name}` to {} plugin(s)", to.len());
        self.tasks.spawn(async move {
            futures_util::future::try_join_all(
                clients
                    .iter()
                    .map(|client| client.send_export(&name, Arc::clone(&value))),
            )
            .await?;
            Ok(Done::Delivered { node: n, to })
        });
    }

    /// Marks node `n` fired and moves on the documents waiting for it.
    fn fired(&mut self, n: usize) {
        self.nodes[n].state = Fire::Fired;
        for d in std::mem::take(&mut self.parked) {
            self.advance(d);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, deprecated)]

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use lsdocs_plugin_sdk::doctree::{Custom, Document, Node, Value, text};
    use lsdocs_plugin_sdk::protocol::{
        Diagnostic, RenderTransformEachParams, RenderTransformEachResult, Severity, Stage,
    };
    use lsdocs_plugin_sdk::{
        Context, DocumentOutput, Hook, InspectDocument, PerDocument, Plugin, PluginError,
        PluginResult, ProjectOutput, Rewrite, RewriteDocument, RunProject, Transformer, Whole,
    };
    use lsdocs_runtime::{Builtins, Plugins, initialize_params};
    use tokio::sync::Notify;

    use super::*;
    use crate::BuildReport;

    /// Fails a test that would otherwise hang.
    const LIMIT: Duration = Duration::from_secs(5);

    fn root(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("lsdocs-schedule-{}-{tag}", std::process::id()))
    }

    /// A builtin's name and constructor.
    type Builtin = (&'static str, fn() -> Plugin);

    /// Starts the builtins `plugins`, in this order, for a project of
    /// `sources`.
    async fn start(tag: &str, plugins: &[Builtin], sources: &[&str]) -> Plugins {
        let mut builtins = Builtins::new();
        for (name, make) in plugins {
            builtins = builtins.with(*name, *make);
        }
        let config = lsdocs_config::Config {
            name: None,
            version: None,
            title: None,
            base_url: None,
            source_dir: "docs".into(),
            output_dir: "out".into(),
            plugins: plugins
                .iter()
                .map(|(name, _)| lsdocs_config::Plugin {
                    name: (*name).into(),
                    launch: lsdocs_config::Launch::Builtin {
                        name: (*name).into(),
                    },
                    files: Vec::new(),
                    overrides: Vec::new(),
                })
                .collect(),
        };
        let root = root(tag);
        let files = sources.iter().map(|s| (*s).to_owned()).collect();
        let init = initialize_params(&config, &root, files, crate::host_info());
        Plugins::start(&config, init, &root, &builtins)
            .await
            .unwrap()
    }

    const SOURCES: [&str; 3] = ["a.md", "b.md", "c.md"];

    fn documents() -> Vec<Document> {
        SOURCES
            .iter()
            .map(|source| {
                let mut doc = Document::new(*source);
                doc.children.push(text(*source));
                doc
            })
            .collect()
    }

    /// Runs the pre-render hooks over `docs`, failing the test if it takes
    /// longer than [`LIMIT`].
    async fn run(
        plugins: &Plugins,
        docs: &mut Vec<Document>,
    ) -> (Result<Exported, crate::HostError>, BuildReport) {
        let mut report = BuildReport::default();
        let result = tokio::time::timeout(
            LIMIT,
            run_pre_render(plugins, docs, &None, &mut report, &root("unused")),
        )
        .await
        .expect("the build did not finish in time");
        (result, report)
    }

    fn doc<'a>(docs: &'a [Document], source: &str) -> &'a Document {
        docs.iter().find(|d| d.source == source).unwrap()
    }

    // ---------------------------------------------------------------
    // legacy_order_is_preserved
    // ---------------------------------------------------------------

    /// A legacy transformer appending its name to `metadata.trace`.
    struct Trace(&'static str);

    impl Transformer for Trace {
        async fn apply(
            &self,
            params: RenderTransformEachParams,
            _: &Context,
        ) -> PluginResult<RenderTransformEachResult> {
            let mut document = params.document;
            let trace = document
                .metadata
                .entry("trace".into())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(items) = trace {
                items.push(Value::from(self.0));
            }
            Ok(RenderTransformEachResult {
                document,
                ..RenderTransformEachResult::default()
            })
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn legacy_order_is_preserved() {
        let plugins = start(
            "legacy",
            &[
                ("a", || Plugin::new("a", "0").transformer(Trace("a"))),
                ("b", || Plugin::new("b", "0").transformer(Trace("b"))),
                ("c", || Plugin::new("c", "0").transformer(Trace("c"))),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        for d in &docs {
            assert_eq!(d.metadata["trace"], serde_json::json!(["a", "b", "c"]));
        }
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // no_per_plugin_barrier, output_is_timing_independent
    // ---------------------------------------------------------------

    /// One signal per test using [`Wait`] / [`Signal`].
    static SIGNALS: LazyLock<[Notify; 2]> = LazyLock::new(|| [Notify::new(), Notify::new()]);
    /// Whether [`Wait`] and [`Signal`] sleep a random while per call.
    static JITTER: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

    /// A random delay of up to 5 ms.
    async fn jitter(t: usize) {
        static STATE: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
        if JITTER[t].load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut x = STATE.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        tokio::time::sleep(Duration::from_micros(x % 5000)).await;
    }

    fn note(out: &mut DocumentOutput, what: &str, doc: &Document) {
        out.diagnostic(Diagnostic {
            severity: Severity::Info,
            message: format!("{what} {}", doc.source),
            ..Diagnostic::default()
        });
    }

    /// On `a.md`, waits for [`Signal`] to run on `b.md`.
    struct Wait<const T: usize>;

    impl<const T: usize> InspectDocument for Wait<T> {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            jitter(T).await;
            if doc.source == "a.md" {
                SIGNALS[T].notified().await;
            }
            note(out, "wait", doc);
            out.set_metadata("wait", &doc.source)
        }
    }

    /// On `b.md`, signals [`Wait`].
    struct Signal<const T: usize>;

    impl<const T: usize> InspectDocument for Signal<T> {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            jitter(T).await;
            if doc.source == "b.md" {
                SIGNALS[T].notify_one();
            }
            note(out, "signal", doc);
            out.set_metadata("signal", &doc.source)
        }
    }

    fn waiter<const T: usize>() -> Plugin {
        Plugin::new("waiter", "0").max_concurrency(8).hook(
            Hook::document("wait", Stage::Decorate)
                .reads_metadata(&["title"])
                .writes_metadata(&["wait"]),
            Wait::<T>,
        )
    }

    fn signaller<const T: usize>() -> Plugin {
        Plugin::new("signaller", "0").max_concurrency(8).hook(
            Hook::document("signal", Stage::Decorate)
                .reads_metadata(&["title"])
                .writes_metadata(&["signal"]),
            Signal::<T>,
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_per_plugin_barrier() {
        let plugins = start(
            "barrier",
            &[("waiter", waiter::<0>), ("signaller", signaller::<0>)],
            &SOURCES,
        )
        .await;
        assert!(
            !plugins
                .graph()
                .precedes(plugins.graph().order[0], plugins.graph().order[1])
        );
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        for d in &docs {
            assert_eq!(d.metadata["wait"], serde_json::json!(d.source));
            assert_eq!(d.metadata["signal"], serde_json::json!(d.source));
        }
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn output_is_timing_independent() {
        JITTER[1].store(1, Ordering::Relaxed);
        let plugins = start(
            "timing",
            &[("waiter", waiter::<1>), ("signaller", signaller::<1>)],
            &SOURCES,
        )
        .await;
        let mut first = None;
        for _ in 0..10 {
            let mut docs = documents();
            let (result, report) = run(&plugins, &mut docs).await;
            result.unwrap();
            let messages: Vec<String> = report
                .diagnostics
                .iter()
                .map(|d| format!("{:?} {}", d.source, d.message))
                .collect();
            // Graph order (wait before signal), then source order.
            assert_eq!(
                messages,
                [
                    "Some(\"a.md\") wait a.md",
                    "Some(\"b.md\") wait b.md",
                    "Some(\"c.md\") wait c.md",
                    "Some(\"a.md\") signal a.md",
                    "Some(\"b.md\") signal b.md",
                    "Some(\"c.md\") signal c.md",
                ]
            );
            match &first {
                None => first = Some((docs, messages)),
                Some((d, m)) => {
                    assert_eq!(*d, docs);
                    assert_eq!(*m, messages);
                }
            }
        }
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // project_hook_waits_for_every_document,
    // exports_are_delivered_once_per_plugin, empty_project_runs_project_hooks
    // ---------------------------------------------------------------

    const NAV_ENTRIES: PerDocument<String> = PerDocument::new("nav-entries");
    const NAV_TREE: Whole<Vec<String>> = Whole::new("nav-tree");

    /// What `nav/tree` was given, per test.
    static TREE_RUNS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
    static TREE_INPUT: Mutex<[Option<Value>; 3]> = Mutex::new([None, None, None]);

    struct Entries;

    impl InspectDocument for Entries {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.export(&NAV_ENTRIES, doc.source.clone())
        }
    }

    struct Tree<const T: usize>;

    impl<const T: usize> RunProject for Tree<T> {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            TREE_RUNS[T].fetch_add(1, Ordering::SeqCst);
            let raw = ctx.read_value("nav-entries")?;
            TREE_INPUT.lock().unwrap()[T] = Some((*raw).clone());
            let entries = ctx.read(&NAV_ENTRIES)?;
            out.export(&NAV_TREE, entries.values().cloned().collect())
        }
    }

    struct Apply;

    impl InspectDocument for Apply {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("nav", &*ctx.read(&NAV_TREE)?)
        }
    }

    fn nav<const T: usize>() -> Plugin {
        Plugin::new("nav", "0")
            .hook(
                Hook::document("entries", Stage::Decorate)
                    .reads_metadata(&["title"])
                    .writes_export(&NAV_ENTRIES),
                Entries,
            )
            .hook(
                Hook::project("tree", Stage::Decorate)
                    .reads_export(&NAV_ENTRIES)
                    .writes_export(&NAV_TREE),
                Tree::<T>,
            )
            .hook(
                Hook::document("apply", Stage::Decorate)
                    .reads_export(&NAV_TREE)
                    .writes_metadata(&["nav"]),
                Apply,
            )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn project_hook_waits_for_every_document() {
        let plugins = start("project", &[("nav", nav::<0>)], &SOURCES).await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert_eq!(TREE_RUNS[0].load(Ordering::SeqCst), 1);
        assert_eq!(
            TREE_INPUT.lock().unwrap()[0],
            Some(serde_json::json!({"a.md": "a.md", "b.md": "b.md", "c.md": "c.md"}))
        );
        for d in &docs {
            assert_eq!(d.metadata["nav"], serde_json::json!(SOURCES));
        }
        plugins.stop().await;
    }

    const UNUSED: Whole<()> = Whole::new("unused");

    /// Reads `nav-tree` from two hooks.
    struct Reader;

    impl InspectDocument for Reader {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("other", &*ctx.read(&NAV_TREE)?)
        }
    }

    impl RunProject for Reader {
        async fn run(&self, _: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            ctx.read(&NAV_TREE).map(drop)
        }
    }

    fn reader() -> Plugin {
        Plugin::new("reader", "0")
            .hook(
                Hook::document("doc", Stage::Decorate)
                    .reads_export(&NAV_TREE)
                    .writes_metadata(&["other"]),
                Reader,
            )
            .hook(
                // Writing something keeps it from writing `any`.
                Hook::project("all", Stage::Decorate)
                    .reads_export(&NAV_TREE)
                    .writes_export(&UNUSED),
                Reader,
            )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn exports_are_delivered_once_per_plugin() {
        let plugins = start(
            "exports",
            &[("nav", nav::<1>), ("reader", reader)],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        let mut delivered = result.unwrap().delivered;
        delivered.sort();
        assert_eq!(
            delivered,
            [
                (0, "nav-entries".to_owned()),
                (0, "nav-tree".to_owned()),
                (1, "nav-tree".to_owned()),
            ]
        );
        for d in &docs {
            assert_eq!(d.metadata["other"], serde_json::json!(SOURCES));
        }
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn empty_project_runs_project_hooks() {
        let plugins = start("empty", &[("nav", nav::<2>)], &[]).await;
        let mut docs = Vec::new();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert!(docs.is_empty());
        assert_eq!(TREE_RUNS[2].load(Ordering::SeqCst), 1);
        assert_eq!(TREE_INPUT.lock().unwrap()[2], Some(serde_json::json!({})));
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // generated_documents_flow_downstream
    // ---------------------------------------------------------------

    const SEEN: PerDocument<bool> = PerDocument::new("seen");
    const ALL: Whole<Vec<String>> = Whole::new("all");

    /// Sets the metadata key it writes (its only one) to true.
    struct Mark(&'static str);

    impl InspectDocument for Mark {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.set_metadata(self.0, true)
        }
    }

    struct Generate;

    impl RunProject for Generate {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            let mut doc = Document::new("gen.md");
            doc.children.push(text("generated"));
            out.document(doc);
            Ok(())
        }
    }

    struct Late;

    impl InspectDocument for Late {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("late", true)?;
            out.export(&SEEN, true)
        }
    }

    struct Collect;

    impl RunProject for Collect {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let seen = ctx.read(&SEEN)?;
            out.export(&ALL, seen.keys().cloned().collect())
        }
    }

    struct Show;

    impl InspectDocument for Show {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("all", &*ctx.read(&ALL)?)
        }
    }

    fn generator() -> Plugin {
        Plugin::new("gen", "0")
            .hook(
                Hook::document("early", Stage::Structure)
                    .reads_metadata(&["title"])
                    .writes_metadata(&["early"]),
                Mark("early"),
            )
            .hook(
                Hook::project("gen", Stage::Structure)
                    .reads_metadata(&["early"])
                    .writes_documents(),
                Generate,
            )
            .hook(
                Hook::document("late", Stage::Decorate)
                    .reads_metadata(&["title"])
                    .writes_metadata(&["late"])
                    .writes_export(&SEEN)
                    .after("gen/gen"),
                Late,
            )
            .hook(
                Hook::project("collect", Stage::Decorate)
                    .reads_export(&SEEN)
                    .writes_export(&ALL),
                Collect,
            )
            .hook(
                Hook::document("show", Stage::Decorate)
                    .reads_export(&ALL)
                    .writes_metadata(&["all"]),
                Show,
            )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn generated_documents_flow_downstream() {
        let plugins = start("generated", &[("gen", generator)], &SOURCES).await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let sources: Vec<&str> = docs.iter().map(|d| d.source.as_str()).collect();
        assert_eq!(sources, ["a.md", "b.md", "c.md", "gen.md"]);
        let all = serde_json::json!(["a.md", "b.md", "c.md", "gen.md"]);
        for d in &docs {
            assert_eq!(d.metadata["late"], serde_json::json!(true), "{}", d.source);
            assert_eq!(d.metadata["all"], all, "{}", d.source);
        }
        let generated = doc(&docs, "gen.md");
        assert_eq!(generated.metadata["generated"], serde_json::json!(true));
        assert!(!generated.metadata.contains_key("early"));
        assert_eq!(
            doc(&docs, "a.md").metadata["early"],
            serde_json::json!(true)
        );
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // filter_sees_earlier_hooks_changes
    // ---------------------------------------------------------------

    /// Adds a `custom:x` node to `b.md`.
    struct AddX;

    impl RewriteDocument for AddX {
        async fn run(
            &self,
            doc: &mut Document,
            _: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            if doc.source == "b.md" {
                doc.children.push(Node::Custom(Custom {
                    kind: "x".into(),
                    ..Custom::default()
                }));
            }
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn filter_sees_earlier_hooks_changes() {
        let plugins = start(
            "filter",
            &[
                ("adds", || {
                    Plugin::new("adds", "0").hook(
                        Hook::document("add", Stage::Structure)
                            .reads_metadata(&["title"])
                            .writes_custom(&["x"]),
                        AddX,
                    )
                }),
                ("sees", || {
                    Plugin::new("sees", "0").hook(
                        Hook::document("see", Stage::Decorate)
                            .reads_custom(&["x"])
                            .writes_metadata(&["seen"]),
                        Mark("seen"),
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert_eq!(doc(&docs, "b.md").metadata["seen"], serde_json::json!(true));
        assert!(!doc(&docs, "a.md").metadata.contains_key("seen"));
        assert!(!doc(&docs, "c.md").metadata.contains_key("seen"));
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // failing_hook_stops_build
    // ---------------------------------------------------------------

    /// Fails on `b.md`; takes far longer than [`LIMIT`] on `c.md`.
    struct Fail;

    impl InspectDocument for Fail {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            match doc.source.as_str() {
                "b.md" => Err(PluginError::new("boom")),
                "c.md" => {
                    tokio::time::sleep(LIMIT * 4).await;
                    out.export(&SEEN, true)
                }
                _ => out.export(&SEEN, true),
            }
        }
    }

    struct NeverRuns;

    impl RunProject for NeverRuns {
        async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            panic!("ran after a failed hook");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn failing_hook_stops_build() {
        let plugins = start(
            "failing",
            &[
                ("fails", || {
                    Plugin::new("fails", "0").max_concurrency(8).hook(
                        Hook::document("fail", Stage::Resolve)
                            .reads_metadata(&["title"])
                            .writes_export(&SEEN),
                        Fail,
                    )
                }),
                ("waits", || {
                    Plugin::new("waits", "0").hook(
                        Hook::project("wait", Stage::Decorate).reads_export(&SEEN),
                        NeverRuns,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        let error = result.expect_err("the build should fail").to_string();
        assert!(error.contains("boom"), "{error}");
        plugins.stop().await;
    }
}
