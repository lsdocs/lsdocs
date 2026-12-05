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
//! - **Walk.** Each document runs one hook at a time. Next it runs the
//!   first of its hooks, in graph order, that is not done, whose
//!   preceding hooks (those of the document's hooks that precede it in the
//!   graph) are done, and whose gates have fired: every project hook that
//!   precedes it and every export it reads. So a hook waiting for a gate
//!   holds up only the hooks it precedes, not unrelated later ones. The
//!   chosen hook runs if [`PluginClient::hook_wants`] the document as it
//!   is now, and is skipped (done) if not. A document with nothing it can
//!   run is parked until a node fires.
//! - **Latches.** A node fires once every node it comes after has fired
//!   and every document is done with the document hooks it waits for (for
//!   a project hook, those preceding it; for an export, its writers). Each
//!   document keeps a count per node of those still to do and is counted
//!   off the node when it reaches zero; the node counts the documents not
//!   yet counted off.
//! - **Bounded requests.** At most twice [`default_concurrency`] document
//!   hook requests are started at once; the rest queue in order. A
//!   document is copied for its request only when the request starts, so
//!   at most that many copies exist at a time, as the old transform
//!   passes allowed.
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
//! changes on its own walk, related hooks in graph order (unrelated ones
//! touch different data, so their order does not show); export maps are
//! keyed by source; diagnostics are gathered by (graph position, document) and
//! sorted; generated documents follow the parsed ones in the order of the
//! hooks that made them; and link targets and generated documents'
//! normalization only see the documents of generating hooks that precede
//! the hook in question.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use lsdocs_protocol::doctree::{Document, Value};
use lsdocs_protocol::{
    Data, Diagnostic, HookDocumentParams, HookDocumentResult, HookProjectParams, HookProjectResult,
    OutputFile, RenderedPage, Scope, Severity, Stage,
};
use lsdocs_runtime::graph::{BuildGraph, HookRef, PAGES};
use lsdocs_runtime::{PluginClient, Plugins, default_concurrency};
use tokio::task::JoinSet;

use crate::cache::{self, Cache};
use crate::{BuildReport, HostError, add_dependencies, is_safe_output_path, normalize};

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
        run.add_document(document, None, (0, i))?;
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
    let pages = serde_json::to_value(&pages)
        .map_err(|e| HostError::Internal(format!("cannot encode the pages: {e}")))?;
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
    /// An export's project-hook writers, which give its whole value: the
    /// one that declares it, else (when no hook declares it) the project
    /// hooks that write `any` and precede its readers. Among those, the
    /// last to return it wins; if none does, the document hooks' values
    /// make it.
    project_writers: Vec<HookRef>,
    /// Whether a project hook declares the export (its value is then
    /// `null` if that hook does not return it).
    declared_whole: bool,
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
            project_writers: Vec::new(),
            declared_whole: false,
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
    /// For each position in `hooks`, the earlier positions whose hooks
    /// precede it.
    preds: Vec<Vec<usize>>,
    /// For each position in `hooks`, the nodes whose latch holds its hook.
    latch_at: Vec<Vec<usize>>,
    /// For each node, how many of `hooks` are in its latch.
    in_latch: Vec<usize>,
    /// Every node whose latch the document is in.
    counts: Vec<usize>,
}

struct DocState {
    /// `None` while a hook has it.
    document: Option<Document>,
    template: usize,
    /// Which of the template's hooks are done (run or skipped).
    done: Vec<bool>,
    /// For each node, how many of its latch hooks are still to do.
    left: Vec<usize>,
    /// The position whose hook has the document (queued or running).
    current: Option<usize>,
    /// Sort key (see [`Key`]).
    key: (usize, usize),
    finished: bool,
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
    /// Documents whose next hook is chosen but not started, waiting for a
    /// slot (see `max_running`).
    queued: VecDeque<usize>,
    /// Document hook requests started and not done.
    running: usize,
    /// Most document hook requests started at once.
    max_running: usize,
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
                let any_writers: Vec<HookRef> = hooks
                    .iter()
                    .copied()
                    .filter(|&h| {
                        !readers.is_empty()
                            && !readers.contains(&h)
                            && graph
                                .decl(h)
                                .writes()
                                .iter()
                                .any(|d| matches!(d, Data::Any(_)))
                            && readers.iter().all(|&r| graph.precedes(h, r))
                    })
                    .collect();
                let is_project = |h: &HookRef| graph.decl(*h).scope == Scope::Project;
                // A declared writer decides the export's shape; else a
                // project hook writing `any` (an undeclared `conclude`)
                // gives the whole value if it returns one, and document
                // hooks writing `any` one per document.
                node.declared_whole = explicit.iter().any(is_project);
                node.project_writers = if explicit.is_empty() {
                    any_writers.iter().copied().filter(is_project).collect()
                } else {
                    explicit.iter().copied().filter(is_project).collect()
                };
                node.writers = explicit.iter().copied().chain(any_writers).collect();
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
            queued: VecDeque::new(),
            running: 0,
            max_running: default_concurrency() * 2,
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
        let graph = self.graph;
        let hooks: Vec<usize> = (0..self.doc_hooks.len())
            .filter(|&i| start.is_none_or(|g| graph.precedes(g, self.doc_hooks[i])))
            .collect();
        let preds = (0..hooks.len())
            .map(|p| {
                (0..p)
                    .filter(|&q| graph.precedes(self.doc_hooks[hooks[q]], self.doc_hooks[hooks[p]]))
                    .collect()
            })
            .collect();
        let mut latch_at = vec![Vec::new(); hooks.len()];
        let mut in_latch = vec![0; self.nodes.len()];
        let mut counts = Vec::new();
        for (n, node) in self.nodes.iter().enumerate() {
            for (p, &i) in hooks.iter().enumerate() {
                if node.latch[i] {
                    latch_at[p].push(n);
                    in_latch[n] += 1;
                }
            }
            if in_latch[n] > 0 {
                counts.push(n);
            }
        }
        self.templates.push(Template {
            hooks,
            preds,
            latch_at,
            in_latch,
            counts,
        });
        self.template_of.insert(start, self.templates.len() - 1);
        self.templates.len() - 1
    }

    /// Adds a document that walks the hooks after `start`, counting it in
    /// the latches it is part of.
    fn add_document(
        &mut self,
        document: Document,
        start: Option<HookRef>,
        key: (usize, usize),
    ) -> Result<(), HostError> {
        let template = self.template(start);
        for &n in &self.templates[template].counts {
            let node = &mut self.nodes[n];
            if node.state != Fire::Waiting {
                return Err(HostError::Internal(format!(
                    "{:?} ran before the document {} it waits for",
                    node.kind, document.source
                )));
            }
            node.remaining += 1;
        }
        let t = &self.templates[template];
        self.docs.push(DocState {
            document: Some(document),
            template,
            done: vec![false; t.hooks.len()],
            left: t.in_latch.clone(),
            current: None,
            key,
            finished: false,
        });
        Ok(())
    }

    /// Runs the graph to the end, or to the first error.
    async fn drive(&mut self) -> Result<(), HostError> {
        for d in 0..self.docs.len() {
            self.advance(d)?;
        }
        self.fire_ready()?;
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
                } => {
                    self.running -= 1;
                    self.document_done(doc, document, result)?;
                }
                Done::Project { node, result } => self.project_done(node, result)?,
                Done::Delivered { node, to } => {
                    if let NodeKind::Export(name) = &self.nodes[node].kind {
                        self.delivered
                            .extend(to.into_iter().map(|p| (p, name.clone())));
                    }
                    self.fired(node)?;
                }
            }
            self.fire_ready()?;
            self.start_queued();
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
        let waiting = self.docs.iter().filter(|d| !d.finished).count();
        if !stuck.is_empty() || waiting > 0 {
            return Err(HostError::Internal(format!(
                "the build graph stalled with {waiting} document(s) waiting and these not run: {}",
                stuck.join(", ")
            )));
        }
        Ok(())
    }

    /// Moves document `d` on: picks the first of its hooks, in graph
    /// order, that is not done, whose preceding hooks (for this document)
    /// are done and whose gates have fired, and runs it, or skips it if it
    /// does not want the document as it is now and picks again. A hook
    /// waiting for a gate does not hold up later hooks it does not
    /// precede. The document is parked if all it has left waits for
    /// gates, and finished when nothing is left.
    fn advance(&mut self, d: usize) -> Result<(), HostError> {
        loop {
            let doc = &self.docs[d];
            if doc.current.is_some() || doc.finished {
                return Ok(());
            }
            let template = &self.templates[doc.template];
            let mut left = false;
            let mut pick = None;
            for (p, &hi) in template.hooks.iter().enumerate() {
                if doc.done[p] {
                    continue;
                }
                left = true;
                if template.preds[p].iter().all(|&q| doc.done[q])
                    && self.gates[hi]
                        .iter()
                        .all(|&n| self.nodes[n].state == Fire::Fired)
                {
                    pick = Some(p);
                    break;
                }
            }
            let Some(p) = pick else {
                if left {
                    self.parked.push(d);
                } else {
                    self.docs[d].finished = true;
                }
                return Ok(());
            };
            let h = self.doc_hooks[template.hooks[p]];
            let id = &self.graph.decl(h).id;
            let wants = doc
                .document
                .as_ref()
                .is_some_and(|document| self.clients[h.plugin].hook_wants(id, document));
            if wants {
                self.docs[d].current = Some(p);
                self.queued.push_back(d);
                self.start_queued();
                return Ok(());
            }
            self.mark_done(d, p)?;
        }
    }

    /// Marks hook position `p` of document `d` done, counting the document
    /// off the latches it was the last of.
    fn mark_done(&mut self, d: usize, p: usize) -> Result<(), HostError> {
        let doc = &mut self.docs[d];
        doc.done[p] = true;
        for &n in &self.templates[doc.template].latch_at[p] {
            doc.left[n] -= 1;
            if doc.left[n] == 0 {
                let node = &mut self.nodes[n];
                node.remaining = node.remaining.checked_sub(1).ok_or_else(|| {
                    HostError::Internal(format!("{:?} counted a document off twice", node.kind))
                })?;
            }
        }
        Ok(())
    }

    /// Starts queued document hooks while fewer than `max_running` run.
    /// Bounding them bounds the documents copied for requests at once.
    fn start_queued(&mut self) {
        while self.running < self.max_running {
            let Some(d) = self.queued.pop_front() else {
                return;
            };
            self.spawn_document(d);
        }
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

    fn spawn_document(&mut self, d: usize) {
        let doc = &self.docs[d];
        let Some(p) = doc.current else {
            return;
        };
        let hi = self.templates[doc.template].hooks[p];
        let h = self.doc_hooks[hi];
        let extra = self.key_extra(h, hi);
        let Some(document) = self.docs[d].document.take() else {
            return;
        };
        self.running += 1;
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
            // A copy: a result without `document` leaves it unchanged.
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
    fn document_done(
        &mut self,
        d: usize,
        mut document: Document,
        result: HookDocumentResult,
    ) -> Result<(), HostError> {
        let Some(p) = self.docs[d].current.take() else {
            return Err(HostError::Internal(format!(
                "a hook answered for {}, which no hook had",
                document.source
            )));
        };
        let hi = self.templates[self.docs[d].template].hooks[p];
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
        self.docs[d].document = Some(document);
        self.mark_done(d, p)?;
        self.advance(d)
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
    fn fire_ready(&mut self) -> Result<(), HostError> {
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
                Some(n) => self.fire(n)?,
                None => return Ok(()),
            }
        }
    }

    fn fire(&mut self, n: usize) -> Result<(), HostError> {
        self.nodes[n].state = Fire::Running;
        match &self.nodes[n].kind {
            NodeKind::Project(q) => {
                let q = *q;
                self.spawn_project(n, q);
                Ok(())
            }
            NodeKind::Export(name) => {
                let name = name.clone();
                self.send_export(n, name)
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
    fn project_done(&mut self, n: usize, mut result: HookProjectResult) -> Result<(), HostError> {
        let NodeKind::Project(q) = self.nodes[n].kind else {
            return Err(HostError::Internal(
                "an export answered as a project hook".into(),
            ));
        };
        let rank = self.rank[&q];
        if self.cache.is_some() {
            self.nodes[n].digest = cache::digest(&(&result.exports, &result.documents));
        }
        for (name, value) in std::mem::take(&mut result.exports) {
            match self.exports.get(&name) {
                Some(&x) if self.nodes[x].project_writers.contains(&q) => {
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
            self.add_generated(q, documents)?;
        }
        self.fired(n)?;
        for d in first_new..self.docs.len() {
            self.advance(d)?;
        }
        Ok(())
    }

    /// Checks, marks and normalizes documents the project hook `g`
    /// generated, and adds them.
    fn add_generated(&mut self, g: HookRef, documents: Vec<Document>) -> Result<(), HostError> {
        if documents.is_empty() {
            return Ok(());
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
            self.add_document(document, Some(g), (rank + 1, i))?;
        }
        Ok(())
    }

    /// Sends the export of node `n` to every plugin with a hook that
    /// reads it and has not been sent it.
    fn send_export(&mut self, n: usize, name: String) -> Result<(), HostError> {
        let node = &mut self.nodes[n];
        let value = match node.provided.take() {
            Some(Provided::Sent(digest)) => {
                node.digest = digest;
                return self.fired(n);
            }
            Some(Provided::Send(value)) => value,
            None => Arc::new(match node.whole.take() {
                Some(whole) => whole,
                None if node.declared_whole => Value::Null,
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
            return self.fired(n);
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
        Ok(())
    }

    /// Marks node `n` fired and moves on the documents waiting for it.
    fn fired(&mut self, n: usize) -> Result<(), HostError> {
        self.nodes[n].state = Fire::Fired;
        for d in std::mem::take(&mut self.parked) {
            self.advance(d)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use lsdocs_plugin_sdk::doctree::{Custom, Document, Node, Value, text};
    use lsdocs_plugin_sdk::protocol::{
        Data, Diagnostic, Empty, HookDecl, OutputFile, RenderParams, RenderResult, RenderedPage,
        Scope, Severity, Stage,
    };
    use lsdocs_plugin_sdk::{
        Context, DocumentOutput, Hook, InspectDocument, PerDocument, Plugin, PluginError,
        PluginResult, ProjectOutput, Renderer, Rewrite, RewriteDocument, RunProject, Whole,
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
        run_cached(plugins, docs, &None).await
    }

    /// [`run`] with `cache`.
    async fn run_cached(
        plugins: &Plugins,
        docs: &mut Vec<Document>,
        cache: &Option<Arc<Cache>>,
    ) -> (Result<Exported, crate::HostError>, BuildReport) {
        let mut report = BuildReport::default();
        let result = tokio::time::timeout(
            LIMIT,
            run_pre_render(plugins, docs, cache, &mut report, &root("unused")),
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

    // The hooks below are declared as the SDK's former legacy transform
    // API declared a transformer's passes (protocol 1.0-rc.1 plugins still
    // run this way): in `resolve`, reading and writing `any`, so they are
    // undeclared as far as ordering goes.

    /// Appends its name to `metadata.trace`, as a transformer's `apply`.
    struct Trace(&'static str);

    impl RewriteDocument for Trace {
        async fn run(
            &self,
            doc: &mut Document,
            _: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            let trace = doc
                .metadata
                .entry("trace".into())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(items) = trace {
                items.push(Value::from(self.0));
            }
            Ok(())
        }
    }

    /// A transformer's `apply`: reads and writes `any`, and reads the
    /// export of what it collected, `collected`, if any.
    fn apply_hook(collected: Option<&PerDocument<Value>>) -> Hook<Rewrite> {
        let hook = Hook::document("apply", Stage::Resolve).reads_any();
        match collected {
            Some(export) => hook.reads_export(export),
            None => hook,
        }
        .writes_any()
    }

    /// A transformer's `read`: reads and writes `any` (the export it
    /// writes is undeclared).
    fn read_hook() -> Hook<Rewrite> {
        Hook::document("read", Stage::Resolve)
            .reads_any()
            .writes_any()
    }

    /// A transformer's `conclude`: reads `any` and the export `read`
    /// writes, writes `any` (which the hook builder only says by leaving
    /// `writes` out, so it is declared by hand).
    fn conclude_decl(collected: &PerDocument<Value>) -> HookDecl {
        let any = || Data::Any(Empty {});
        HookDecl {
            id: "conclude".into(),
            scope: Scope::Project,
            stage: Stage::Resolve,
            reads: Some(vec![any(), Data::Export(collected.name().into())]),
            writes: Some(vec![any()]),
            before: Vec::new(),
            after: Vec::new(),
        }
    }

    /// A project hook's handler as a [`Plugin::dynamic_hook`] takes it;
    /// it is never run as a document hook.
    struct ProjectOnly<H>(H);

    impl<H: RunProject> RunProject for ProjectOnly<H> {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            self.0.run(out, ctx).await
        }
    }

    impl<H: Send + Sync + 'static> InspectDocument for ProjectOnly<H> {
        async fn run(&self, _: &Document, _: &mut DocumentOutput, _: &Context) -> PluginResult<()> {
            Err(PluginError::new("a project hook"))
        }
    }

    impl<H: Send + Sync + 'static> RewriteDocument for ProjectOnly<H> {
        async fn run(
            &self,
            _: &mut Document,
            _: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            Err(PluginError::new("a project hook"))
        }
    }

    /// A plugin `name` whose transformer only applies [`Trace`]`(name)`.
    fn trace(name: &'static str) -> Plugin {
        Plugin::new(name, "0").hook(apply_hook(None), Trace(name))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn legacy_order_is_preserved() {
        let plugins = start(
            "legacy",
            &[
                ("a", || trace("a")),
                ("b", || trace("b")),
                ("c", || trace("c")),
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

    /// A fresh cache in its own directory.
    fn new_cache(tag: &str, plugins: &Plugins) -> Option<Arc<Cache>> {
        let dir = root(tag);
        let _ = std::fs::remove_dir_all(&dir);
        Some(Arc::new(Cache::new(dir, plugins.init())))
    }

    fn hits(cache: &Option<Arc<Cache>>) -> usize {
        cache.as_ref().unwrap().hits()
    }

    fn begin(cache: &Option<Arc<Cache>>) {
        cache.as_ref().unwrap().begin_build();
    }

    // ---------------------------------------------------------------
    // two_instances_do_not_share_cached_results
    // ---------------------------------------------------------------

    /// A collecting transformer, as an instance `<name>` declares it:
    /// `read` exports each document's source as `<name>.collected`,
    /// `conclude` generates `<name>.md` holding everything collected in
    /// its metadata, and `apply` leaves documents as they are, so a second
    /// instance's `read` gets the very requests the first's did. Each
    /// instance is the plugin `collector`; only the export it names
    /// differs (a builtin cannot see its config name).
    ///
    /// `read`: exports the document's source.
    struct CollectSource(PerDocument<Value>);

    impl RewriteDocument for CollectSource {
        async fn run(
            &self,
            doc: &mut Document,
            out: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            out.export(&self.0, Value::from(doc.source.clone()))
        }
    }

    /// `conclude`: generates `<config name>.md` (or `name`, if given)
    /// with what `read` collected as `metadata.collected`, and `text` as
    /// its content if given.
    struct Conclude {
        collected: PerDocument<Value>,
        name: Option<&'static str>,
        text: Option<&'static str>,
    }

    impl RunProject for Conclude {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let source = match self.name {
                Some(name) => name.to_owned(),
                None => format!("{}.md", ctx.config().name),
            };
            let mut doc = Document::new(source);
            if let Some(content) = self.text {
                doc.children.push(text(content));
            }
            let collected = ctx.read_value(self.collected.name())?;
            doc.metadata
                .insert("collected".into(), (*collected).clone());
            out.document(doc);
            Ok(())
        }
    }

    /// `apply`: leaves the document as it is.
    struct Unchanged;

    impl RewriteDocument for Unchanged {
        async fn run(
            &self,
            _: &mut Document,
            _: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            Ok(())
        }
    }

    fn collector(export: &'static str) -> Plugin {
        let collected = PerDocument::new(export);
        let generate = Conclude {
            collected,
            name: None,
            text: None,
        };
        Plugin::new("collector", "0")
            .cacheable()
            .hook(read_hook(), CollectSource(collected))
            .dynamic_hook(conclude_decl(&collected), ProjectOnly(generate))
            .hook(apply_hook(Some(&collected)), Unchanged)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_instances_do_not_share_cached_results() {
        let plugins = start(
            "instances",
            &[
                ("one", || collector("one.collected")),
                ("two", || collector("two.collected")),
            ],
            &SOURCES,
        )
        .await;
        let cache = new_cache("instances-cache", &plugins);
        let three = serde_json::json!({"a.md": "a.md", "b.md": "b.md", "c.md": "c.md"});
        let four =
            serde_json::json!({"a.md": "a.md", "b.md": "b.md", "c.md": "c.md", "one.md": "one.md"});
        for round in ["cold", "warm"] {
            begin(&cache);
            let mut docs = documents();
            let (result, _) = run_cached(&plugins, &mut docs, &cache).await;
            result.unwrap();
            assert_eq!(doc(&docs, "one.md").metadata["collected"], three, "{round}");
            assert_eq!(doc(&docs, "two.md").metadata["collected"], four, "{round}");
        }
        assert!(hits(&cache) > 0);
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // unrelated_hook_passes_a_waiting_one
    // ---------------------------------------------------------------

    const E_VALUES: PerDocument<bool> = PerDocument::new("e");
    const T_VALUE: Whole<usize> = Whole::new("t");
    static FREE_SIGNAL: LazyLock<Notify> = LazyLock::new(Notify::new);

    /// On `b.md`, waits until `free/u` has run on `a.md`.
    struct E;

    impl InspectDocument for E {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            if doc.source == "b.md" {
                FREE_SIGNAL.notified().await;
            }
            out.export(&E_VALUES, true)
        }
    }

    struct P;

    impl RunProject for P {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            out.export(&T_VALUE, ctx.read(&E_VALUES)?.len())
        }
    }

    struct G;

    impl InspectDocument for G {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("g", *ctx.read(&T_VALUE)?)
        }
    }

    /// On `a.md`, lets `gated/e` finish on `b.md`.
    struct U;

    impl InspectDocument for U {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            if doc.source == "a.md" {
                FREE_SIGNAL.notify_one();
            }
            out.set_metadata("u", true)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn unrelated_hook_passes_a_waiting_one() {
        let plugins = start(
            "passes",
            &[
                ("gated", || {
                    Plugin::new("gated", "0")
                        .max_concurrency(8)
                        .hook(
                            Hook::document("e", Stage::Decorate)
                                .reads_metadata(&["title"])
                                .writes_export(&E_VALUES),
                            E,
                        )
                        .hook(
                            Hook::project("p", Stage::Decorate)
                                .reads_export(&E_VALUES)
                                .writes_export(&T_VALUE),
                            P,
                        )
                        .hook(
                            Hook::document("g", Stage::Decorate)
                                .reads_export(&T_VALUE)
                                .writes_metadata(&["g"]),
                            G,
                        )
                }),
                ("free", || {
                    Plugin::new("free", "0").hook(
                        Hook::document("u", Stage::Decorate)
                            .reads_metadata(&["title"])
                            .writes_metadata(&["u"]),
                        U,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let graph = plugins.graph();
        let labels: Vec<String> = graph.order.iter().map(|&h| graph.label(h)).collect();
        assert_eq!(labels, ["gated/e", "gated/p", "gated/g", "free/u"]);
        assert!(!graph.precedes(graph.order[2], graph.order[3]));
        // On a.md, `g` waits for `p`, which waits for `e` on b.md, which
        // waits for `u` on a.md: only done if `u` may pass `g`.
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        for d in &docs {
            assert_eq!(d.metadata["g"], serde_json::json!(3));
            assert_eq!(d.metadata["u"], serde_json::json!(true));
        }
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // legacy_conclude_generates_documents
    // ---------------------------------------------------------------

    /// What `gen` collects: nothing (null) per document.
    const GEN_COLLECTED: PerDocument<Value> = PerDocument::new("gen.collected");

    /// `read` collecting nothing (null) per document.
    struct CollectNull;

    impl RewriteDocument for CollectNull {
        async fn run(
            &self,
            _: &mut Document,
            out: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            out.export(&GEN_COLLECTED, Value::Null)
        }
    }

    /// A transformer collecting null per document in `read`, generating
    /// `gen.md` in `conclude` and tracing `gen` in `apply`.
    fn gen_plugin() -> Plugin {
        let generate = Conclude {
            collected: GEN_COLLECTED,
            name: Some("gen.md"),
            text: Some("generated"),
        };
        Plugin::new("gen", "0")
            .hook(read_hook(), CollectNull)
            .dynamic_hook(conclude_decl(&GEN_COLLECTED), ProjectOnly(generate))
            .hook(apply_hook(Some(&GEN_COLLECTED)), Trace("gen"))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn legacy_conclude_generates_documents() {
        let plugins = start(
            "conclude",
            &[
                ("a", || trace("a")),
                ("gen", gen_plugin),
                ("b", || trace("b")),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let sources: Vec<&str> = docs.iter().map(|d| d.source.as_str()).collect();
        assert_eq!(sources, ["a.md", "b.md", "c.md", "gen.md"]);
        for d in &docs[..3] {
            assert_eq!(d.metadata["trace"], serde_json::json!(["a", "gen", "b"]));
        }
        let generated = doc(&docs, "gen.md");
        // Generated after `a`; seen by `gen`'s apply and by `b`.
        assert_eq!(generated.metadata["trace"], serde_json::json!(["gen", "b"]));
        assert_eq!(generated.metadata["generated"], serde_json::json!(true));
        // What `read` collected (null per document: it collects nothing).
        assert_eq!(
            generated.metadata["collected"],
            serde_json::json!({"a.md": null, "b.md": null, "c.md": null})
        );
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // assemble_takes_the_renderers_files_first
    // ---------------------------------------------------------------

    /// The pages rendered, which the `files` hook reads.
    const PAGES: Whole<Vec<RenderedPage>> = Whole::new("pages");

    /// Output files: each `(path, content)`.
    struct Out(&'static [(&'static str, &'static str)]);

    impl RunProject for Out {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            for (path, text) in self.0 {
                out.file(OutputFile {
                    path: (*path).into(),
                    output: text.as_bytes().to_vec(),
                });
            }
            Ok(())
        }
    }

    /// A plugin `name` writing `files` after rendering, as the hook
    /// `files` (as the SDK's former `OutputFiles` declared it).
    fn files(name: &str, files: &'static [(&'static str, &'static str)]) -> Plugin {
        Plugin::new(name, "0").hook(
            Hook::project("files", Stage::Assemble)
                .reads_export(&PAGES)
                .writes_nothing(),
            Out(files),
        )
    }

    /// A renderer whose `files` hook writes `x.txt`.
    struct Rend;

    impl Renderer for Rend {
        fn formats(&self) -> Vec<String> {
            vec!["txt".into()]
        }

        async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
            Ok(RenderResult::default())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn assemble_takes_the_renderers_files_first() {
        let plugins = start(
            "assemble",
            &[
                ("one", || {
                    files("one", &[("x.txt", "one"), ("page.html", "one")])
                }),
                ("rend", || {
                    files("rend", &[("x.txt", "rend")]).renderer(Rend)
                }),
                ("two", || {
                    files("two", &[("y.txt", "two"), ("x.txt", "two")])
                }),
            ],
            &[],
        )
        .await;
        let mut report = BuildReport::default();
        let mut taken: HashSet<String> = ["page.html".to_owned()].into();
        let files = run_assemble(
            &plugins,
            Vec::new(),
            &Exported::default(),
            Some(1),
            &mut taken,
            &None,
            &mut report,
            &root("unused"),
        )
        .await
        .unwrap();
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|f| (f.path.as_str(), f.output.as_slice()))
            .collect();
        assert_eq!(files, [("x.txt", &b"rend"[..]), ("y.txt", &b"two"[..])]);
        let errors: Vec<&str> = report
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            errors,
            [
                "plugin `one` returned an output file with an invalid or taken path `x.txt`",
                "plugin `one` returned an output file with an invalid or taken path `page.html`",
                "plugin `two` returned an output file with an invalid or taken path `x.txt`",
            ]
        );
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // cached_hooks_are_keyed_on_the_exports_they_read
    // ---------------------------------------------------------------

    const TITLES: PerDocument<String> = PerDocument::new("titles");
    const TITLE_LIST: Whole<Vec<String>> = Whole::new("title-list");

    struct TitleEntries;

    impl InspectDocument for TitleEntries {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.export(&TITLES, doc.title().unwrap_or_default())
        }
    }

    struct TitleTree;

    impl RunProject for TitleTree {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            out.export(&TITLE_LIST, ctx.read(&TITLES)?.values().cloned().collect())
        }
    }

    struct TitleApply;

    impl InspectDocument for TitleApply {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("titles", &*ctx.read(&TITLE_LIST)?)
        }
    }

    fn titles() -> Plugin {
        Plugin::new("titles", "0")
            .cacheable()
            .hook(
                Hook::document("entries", Stage::Decorate)
                    .reads_metadata(&["title"])
                    .writes_export(&TITLES),
                TitleEntries,
            )
            .hook(
                Hook::project("tree", Stage::Decorate)
                    .reads_export(&TITLES)
                    .writes_export(&TITLE_LIST),
                TitleTree,
            )
            .hook(
                Hook::document("apply", Stage::Decorate)
                    .reads_export(&TITLE_LIST)
                    .writes_metadata(&["titles"]),
                TitleApply,
            )
    }

    fn titled(first: &str) -> Vec<Document> {
        let mut docs = documents();
        for d in &mut docs {
            let title = if d.source == "a.md" { first } else { &d.source };
            d.metadata.insert("title".into(), Value::from(title));
        }
        docs
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cached_hooks_are_keyed_on_the_exports_they_read() {
        let plugins = start("cached", &[("titles", titles)], &SOURCES).await;
        let cache = new_cache("cached-cache", &plugins);
        let mut hit_counts = Vec::new();
        let mut outputs = Vec::new();
        for first in ["A", "A", "Z"] {
            begin(&cache);
            let mut docs = titled(first);
            let (result, _) = run_cached(&plugins, &mut docs, &cache).await;
            result.unwrap();
            hit_counts.push(hits(&cache));
            outputs.push(docs[1].metadata["titles"].clone());
        }
        // Cold; then all 7 results (3 entries, tree, 3 applies); then a.md's
        // new title misses its entry, the tree (its export changed) and
        // every apply (theirs did): only b.md's and c.md's entries hit.
        assert_eq!(hit_counts, [0, 7, 2]);
        assert_eq!(outputs[1], serde_json::json!(["A", "b.md", "c.md"]));
        assert_eq!(outputs[2], serde_json::json!(["Z", "b.md", "c.md"]));
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // Undeclared hooks (wire-only plugins, as 1.0-rc.1 ones are)
    // ---------------------------------------------------------------

    /// A hook declared with no `reads` / `writes`: it reads and writes
    /// `any`.
    fn undeclared(id: &str, scope: Scope) -> lsdocs_protocol::HookDecl {
        lsdocs_protocol::HookDecl {
            id: id.into(),
            scope,
            stage: Stage::Structure,
            reads: None,
            writes: None,
            before: Vec::new(),
            after: Vec::new(),
        }
    }

    const TOTALS: Whole<Value> = Whole::new("totals");
    const WORDS: PerDocument<String> = PerDocument::new("words");
    static WORDS_READ: Mutex<Option<Value>> = Mutex::new(None);

    /// Undeclared hooks: `conclude` exports `totals` whole; the document
    /// hook exports each document's source as `words`, and (for the host
    /// to ignore) marks the tree.
    struct Wire;

    impl InspectDocument for Wire {
        async fn run(&self, _: &Document, _: &mut DocumentOutput, _: &Context) -> PluginResult<()> {
            Ok(())
        }
    }

    impl RewriteDocument for Wire {
        async fn run(
            &self,
            doc: &mut Document,
            out: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            out.export_value("words", Value::from(doc.source.clone()))?;
            doc.children.push(text("changed"));
            Ok(())
        }
    }

    impl RunProject for Wire {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            out.export_value("totals", serde_json::json!({"documents": 3}))
        }
    }

    fn wire_conclude() -> Plugin {
        Plugin::new("wire", "0").dynamic_hook(undeclared("conclude", Scope::Project), Wire)
    }

    fn wire_read() -> Plugin {
        Plugin::new("wire", "0").dynamic_hook(undeclared("read", Scope::Document), Wire)
    }

    /// Reads `totals` per document and `words` once.
    struct Uses;

    impl InspectDocument for Uses {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("totals", &*ctx.read(&TOTALS)?)
        }
    }

    impl RunProject for Uses {
        async fn run(&self, _: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            *WORDS_READ.lock().unwrap() = Some((*ctx.read_value("words")?).clone());
            Ok(())
        }
    }

    fn uses() -> Plugin {
        Plugin::new("uses", "0")
            .hook(
                Hook::document("totals", Stage::Resolve)
                    .reads_export(&TOTALS)
                    .writes_metadata(&["totals"]),
                Uses,
            )
            .hook(
                Hook::project("words", Stage::Resolve)
                    .reads_export(&WORDS)
                    .writes_nothing(),
                Uses,
            )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_undeclared_project_hook_writes_a_whole_export() {
        let plugins = start(
            "undeclared-project",
            &[("wire", wire_conclude), ("uses", uses)],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        for d in &docs {
            assert_eq!(
                d.metadata["totals"],
                serde_json::json!({"documents": 3}),
                "{}",
                d.source
            );
        }
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_undeclared_hook_answering_without_a_document_keeps_it() {
        let plugins = start(
            "undeclared-absent",
            &[("wire", wire_read), ("uses", uses)],
            &SOURCES,
        )
        .await;
        let mut run = Run::new(&plugins, &None, false, BTreeMap::new());
        for (i, document) in documents().into_iter().enumerate() {
            run.parsed_sources.insert(document.source.clone());
            run.add_document(document, None, (0, i)).unwrap();
        }
        run.all_sources = run.parsed_sources.clone();
        for d in 0..run.docs.len() {
            run.advance(d).unwrap();
        }
        run.fire_ready().unwrap();
        // Answer as a 1.0-rc.1 `read` hook does: exports, no `document`.
        for _ in &SOURCES {
            let joined = tokio::time::timeout(LIMIT, run.tasks.join_next())
                .await
                .unwrap()
                .unwrap();
            let Done::Document {
                doc,
                document,
                mut result,
            } = joined.unwrap().unwrap()
            else {
                panic!("expected a document hook's answer");
            };
            assert!(result.document.take().is_some());
            run.running -= 1;
            run.document_done(doc, document, result).unwrap();
            run.fire_ready().unwrap();
            run.start_queued();
        }
        tokio::time::timeout(LIMIT, run.drive())
            .await
            .unwrap()
            .unwrap();
        let mut docs: Vec<DocState> = std::mem::take(&mut run.docs);
        docs.sort_by_key(|d| d.key);
        for (d, source) in docs.iter().zip(SOURCES) {
            let document = d.document.as_ref().unwrap();
            assert_eq!(document.children, [text(source)], "{source}");
        }
        assert_eq!(
            *WORDS_READ.lock().unwrap(),
            Some(serde_json::json!({"a.md": "a.md", "b.md": "b.md", "c.md": "c.md"}))
        );
        plugins.stop().await;
    }
}
