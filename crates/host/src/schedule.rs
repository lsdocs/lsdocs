//! Runs the hooks of the build graph (see "Running the graph" in
//! `spec/wire.md`).
//!
//! The graph of a format is fixed when the plugins start
//! ([`FormatPlan::graph`]); this module walks it for one build. It is driven by one coordinator loop that
//! owns every document and all scheduling state; plugin requests run as
//! tasks in a [`JoinSet`] and report back to it. Nothing waits inside a
//! task for another task, so nothing can be left waiting on a barrier.
//!
//! - **Nodes.** Every project hook is a node, and so is every collection
//!   someone reads (a collection barrier), and the start of each stage
//!   before render that has document hooks, but the first (a stage
//!   barrier). A node *fires* once: a project hook by running, a
//!   collection by being sent (`collection`) to every plugin that reads
//!   it, each reader's entries reduced to its shape, a stage barrier when
//!   every document is done with the earlier stages' document hooks and
//!   their project hooks have run. A stage's document hooks wait for its
//!   barrier; its project hooks need none, as they wait for every
//!   document to be past the document hooks before them.
//! - **Project hooks** run once every node they come after has fired: the
//!   collections they read, and the earlier project hooks that write what
//!   they read, that write `documents` and precede them (the documents they
//!   generate must join the latches of later nodes before those fire), or
//!   that belong to the same plugin (which may keep state between its
//!   hooks). Any other two project hooks, such as two plugins' generators,
//!   may run at the same time, whatever their stages.
//! - **Walk.** Each document runs one hook at a time. Next it runs the
//!   first of its hooks, in graph order, that is not done, whose
//!   preceding hooks (those of the document's hooks that precede it in the
//!   graph) are done, and whose gates have fired: every project hook that
//!   precedes it, every collection it reads and its stage's barrier. A
//!   stage's document hooks form a chain in priority order, so on one
//!   document they run one after another; a project hook that a document
//!   hook neither reads from nor writes for does not hold it up. The
//!   chosen hook runs if [`PluginClient::hook_wants`] the document as it
//!   is now, and is skipped (done) if not. A document with nothing it can
//!   run is parked until a node fires.
//! - **Latches.** A node fires once every node it comes after has fired
//!   and every document is done with the document hooks it waits for (for
//!   a project hook, those preceding it; for a collection, its writers;
//!   for a stage barrier, those of the earlier stages). Each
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
//! A collection's writers are the hooks that name it in `writes`. Their
//! entries are stamped and checked as they arrive ([`entries::stamp`]) and
//! ordered by the writing hook's graph position, then document order, then
//! result order. Collections a renderer writes, and `files`, are not sent
//! in the run before render: their entries go back to the caller.
//!
//! The order of the output does not depend on timing: each document only
//! changes on its own walk, its document hooks in graph order (stage,
//! then priority, then config order, then hook order); entries are
//! ordered by keys that do not depend on timing; diagnostics are gathered by (graph position, document) and
//! sorted; generated documents follow the parsed ones in the order of the
//! hooks that made them; and link targets and generated documents'
//! normalization only see the documents of generating hooks that precede
//! the hook in question.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use lsdocs_protocol::doctree::{Document, Value};
use lsdocs_protocol::{
    CollectionParams, Data, Diagnostic, Entries, Entry, FILES, FormatInfo, HookDocumentParams,
    HookDocumentResult, HookProjectParams, HookProjectResult, PAGES, Scope, Severity, Stage,
};
use lsdocs_runtime::collections::{CollectionPlan, HookOrRender};
use lsdocs_runtime::graph::{BuildGraph, HookRef, items_overlap, post_render};
use lsdocs_runtime::{FormatPlan, PluginClient, Plugins, default_concurrency};
use tokio::task::JoinSet;

use crate::cache::{self, Cache};
use crate::entries::{self, Writer};
use crate::{BuildReport, HostError, add_dependencies, is_safe_output_path, normalize, places};

/// What the pre-render hooks wrote, for render and [`run_post_render`].
#[derive(Debug, Default)]
pub(crate) struct Exported {
    /// Every collection sent, by name, with a digest of its entries
    /// (empty without a cache).
    pub(crate) sent: BTreeMap<String, Vec<u8>>,
    /// The entries of collections not sent before render (`files`, and
    /// those a renderer writes), in order.
    pub(crate) held: BTreeMap<String, Vec<Entry>>,
    /// Every `collection` request sent: the plugin's index and the
    /// collection's name.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) delivered: Vec<(usize, String)>,
}

/// Runs the hooks of the stages before render over `documents`, which
/// are normalized. Generated documents are added after the parsed ones.
/// Diagnostics and dependencies go to `report`.
pub(crate) async fn run_pre_render(
    plugins: &Plugins,
    format: &FormatPlan,
    documents: &mut Vec<Document>,
    cache: &Option<Arc<Cache>>,
    report: &mut BuildReport,
    root: &Path,
) -> Result<Exported, HostError> {
    let mut run = Run::new(plugins, format, cache, false, BTreeMap::new());
    for (i, document) in std::mem::take(documents).into_iter().enumerate() {
        run.parsed_sources.insert(document.source.clone());
        run.add_document(document, None, (0, i))?;
    }
    run.all_sources = run.parsed_sources.clone();
    run.drive().await?;

    let mut docs: Vec<DocState> = std::mem::take(&mut run.docs);
    docs.sort_by_key(|d| d.key);
    documents.extend(docs.into_iter().filter_map(|d| d.document));
    run.finish(report, root);
    let (sent, held) = run.collections();
    Ok(Exported {
        sent,
        held,
        delivered: run.delivered,
    })
}

/// Runs the `index` hooks, then the `audit` hooks, after render with the
/// collections the host provides (`pages`, those a renderer wrote, and
/// `files`, as it is before these hooks, if one of them reads it), and
/// returns the entries of the collections the host reads (`files`).
pub(crate) async fn run_post_render(
    plugins: &Plugins,
    format: &FormatPlan,
    provide: BTreeMap<String, Vec<Entry>>,
    exported: &Exported,
    cache: &Option<Arc<Cache>>,
    report: &mut BuildReport,
    root: &Path,
) -> Result<BTreeMap<String, Vec<Entry>>, HostError> {
    let mut provided: BTreeMap<String, Provided> = exported
        .sent
        .iter()
        .map(|(name, digest)| (name.clone(), Provided::Sent(digest.clone())))
        .collect();
    for (name, entries) in provide {
        provided.insert(name, Provided::Send(entries));
    }
    let mut run = Run::new(plugins, format, cache, true, provided);
    run.drive().await?;
    run.finish(report, root);
    Ok(run.collections().1)
}

/// A collection the host already has when a run starts.
enum Provided {
    /// Sent in an earlier run; its digest.
    Sent(Vec<u8>),
    /// To send at the start of this run.
    Send(Vec<Entry>),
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
    Collection(String),
    /// The start of a stage before render: every document done with
    /// every document hook of the earlier stages, after every project
    /// hook of those stages.
    Barrier(Stage),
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
    /// A collection's writers.
    writers: HashSet<HookRef>,
    /// A collection's entries so far, with their sort keys.
    entries: Vec<(Key, Entry)>,
    /// A collection that is not sent in this run: its entries go back to
    /// the caller.
    held: bool,
    /// A collection the host provides.
    provided: Option<Provided>,
    /// With a cache: a collection's digest, or a project hook's result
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
            entries: Vec::new(),
            held: false,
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
    format: FormatInfo,
    clients: &'a [Arc<PluginClient>],
    graph: &'a BuildGraph,
    plan: &'a CollectionPlan,
    cache: Option<Arc<Cache>>,
    /// Whether this is the run after render (`index` and `audit`: no
    /// documents; project results are kept for the caller).
    after_render: bool,
    /// Each hook's position in the graph order.
    rank: HashMap<HookRef, usize>,
    /// This run's document hooks, in graph order.
    doc_hooks: Vec<HookRef>,
    nodes: Vec<NodeState>,
    collections: HashMap<String, usize>,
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
    delivered: Vec<(usize, String)>,
    tasks: JoinSet<Result<Done, HostError>>,
}

/// Whether `list` names the collection `name`.
fn names_collection(list: &[Data], name: &str) -> bool {
    list.iter()
        .any(|d| matches!(d, Data::Collection(c) if c.name == name))
}

impl<'a> Run<'a> {
    fn new(
        plugins: &'a Plugins,
        format: &'a FormatPlan,
        cache: &Option<Arc<Cache>>,
        after_render: bool,
        mut provided: BTreeMap<String, Provided>,
    ) -> Self {
        let graph = &format.graph;
        let in_run = |h: &HookRef| post_render(graph.decl(*h).stage) == after_render;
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

        // Collections: every one someone reads. Those a renderer writes
        // (complete only after render) and `files` are held before render.
        let plan = &format.collections;
        let names: BTreeSet<String> = plan
            .collections
            .keys()
            .filter(|name| plan.is_read(name))
            .cloned()
            .chain(provided.keys().cloned())
            .collect();
        let mut collections = HashMap::new();
        for name in names {
            let mut node = NodeState::new(NodeKind::Collection(name.clone()), doc_hooks.len());
            if let Some(p) = provided.remove(&name) {
                node.provided = Some(p);
                // What these hooks write to it, they do not read.
                if name == FILES {
                    node.writers = hooks
                        .iter()
                        .copied()
                        .filter(|&h| names_collection(&graph.decl(h).writes, FILES))
                        .collect();
                }
            } else {
                let rendered = plan.collections[&name]
                    .writers
                    .iter()
                    .any(|(w, _)| matches!(w, HookOrRender::Render(_)));
                if name == PAGES || (after_render && rendered) {
                    continue;
                }
                node.held = name == FILES || rendered;
                node.writers = hooks
                    .iter()
                    .copied()
                    .filter(|&h| names_collection(&graph.decl(h).writes, &name))
                    .collect();
                for (i, h) in doc_hooks.iter().enumerate() {
                    node.latch[i] = node.writers.contains(h);
                }
                for &(n, q) in &projects {
                    if node.writers.iter().any(|&w| w == q || graph.precedes(q, w)) {
                        node.preds.push(n);
                    }
                }
            }
            collections.insert(name, nodes.len());
            nodes.push(node);
        }

        // Stage barriers: a stage's document hooks start once every
        // document is done with every document hook of the earlier stages,
        // and every project hook of those stages has run (adding the
        // documents it generates to the latch first). Project hooks need
        // none: they wait for every document to be past the document hooks
        // of the earlier stages, and for the project hooks they depend on
        // (below).
        let mut barriers = Vec::new();
        for stage in [Stage::Draft, Stage::Edit, Stage::Layout] {
            if !doc_hooks.iter().any(|&h| graph.decl(h).stage == stage) {
                continue;
            }
            let mut node = NodeState::new(NodeKind::Barrier(stage), doc_hooks.len());
            for (i, &h) in doc_hooks.iter().enumerate() {
                node.latch[i] = graph.decl(h).stage < stage;
            }
            node.preds = projects
                .iter()
                .filter(|&&(_, q)| graph.decl(q).stage < stage)
                .map(|&(n, _)| n)
                .collect();
            barriers.push((nodes.len(), stage));
            nodes.push(node);
        }

        // Project hooks wait for the earlier project hooks that write what
        // they read, write `documents` (what they generate joins the
        // latches of the nodes after them) or belong to the same plugin;
        // for the collections they read; and for every document to be past
        // the document hooks before them. Other project hooks may run at
        // the same time.
        let writes_documents = |h: HookRef| {
            graph
                .decl(h)
                .writes
                .iter()
                .any(|d| matches!(d, Data::Documents(_)))
        };
        for (x, &(n, q)) in projects.iter().enumerate() {
            let reads = &graph.decl(q).reads;
            let mut preds: Vec<usize> = projects[..x]
                .iter()
                .filter(|&&(_, p)| {
                    p.plugin == q.plugin
                        || graph
                            .decl(p)
                            .writes
                            .iter()
                            .filter(|w| !matches!(w, Data::Collection(c) if c.name == FILES))
                            .any(|w| reads.iter().any(|r| items_overlap(w, r)))
                        || (writes_documents(p) && graph.precedes(p, q))
                })
                .map(|&(m, _)| m)
                .collect();
            preds.extend(
                collections
                    .iter()
                    .filter(|(name, _)| names_collection(&graph.decl(q).reads, name))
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
                    collections
                        .iter()
                        .filter(|(name, _)| names_collection(&graph.decl(h).reads, name))
                        .map(|(_, &n)| n),
                );
                gates.extend(
                    barriers
                        .iter()
                        .filter(|&&(_, stage)| graph.decl(h).stage == stage)
                        .map(|&(n, _)| n),
                );
                gates.sort_unstable();
                gates
            })
            .collect();

        Self {
            format: format.format.info(),
            clients: plugins.clients(),
            graph,
            plan,
            cache: cache.clone(),
            after_render,
            rank,
            doc_hooks,
            nodes,
            collections,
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
                    if let NodeKind::Collection(name) = &self.nodes[node].kind {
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
                NodeKind::Collection(x) => format!("collection `{x}`"),
                NodeKind::Barrier(stage) => format!("the start of stage {stage:?}"),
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
    /// document: the format, if the hook's result depends on it, each collection it reads, and each earlier project hook of
    /// its own plugin (whose result the plugin may keep and use, such as
    /// the documents it generated).
    fn key_extra(&self, h: HookRef, hi: usize) -> Vec<u8> {
        if self.cache.is_none() {
            return Vec::new();
        }
        let mut extra = self.format_key(h);
        for &n in &self.gates[hi] {
            let node = &self.nodes[n];
            let counts = match node.kind {
                NodeKind::Collection(_) => true,
                NodeKind::Project(q) => q.plugin == h.plugin,
                NodeKind::Barrier(_) => false,
            };
            if counts {
                extra.extend_from_slice(&node.digest);
            }
        }
        extra
    }

    /// The part of the cache key of hook `h` that is for the format: empty
    /// if its result serves every format.
    fn format_key(&self, h: HookRef) -> Vec<u8> {
        if self.graph.decl(h).reads_format() {
            cache::digest(&self.format)
        } else {
            Vec::new()
        }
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
        let format = self.format.clone();
        tracing::trace!("hook {}: {}", self.graph.label(h), document.source);
        self.tasks.spawn(async move {
            let phase = format!("hook/document {id}");
            let key = cache::document_key(&cache, &client, &phase, &document, &extra);
            let name = format.name.clone();
            let result = cache::get_or_make(&cache, &name, &key, async {
                // A copy: a result without `document` leaves it unchanged.
                let params = HookDocumentParams {
                    hook: id,
                    document: document.clone(),
                    format,
                };
                Ok(client.hook_document(params).await?)
            })
            .await?;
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
        let writes = |kinds: &[&str]| {
            self.graph
                .decl(h)
                .writes
                .iter()
                .any(|d| matches!(d, Data::Node(k) if k == "*" || kinds.contains(&k.as_str())))
        };
        let (writes_sections, writes_links) = (writes(&["section", "heading"]), writes(&["link"]));
        let mut duplicates = Vec::new();
        // No `document` means the tree is unchanged (a hook that only
        // inspects).
        if let Some(mut changed) = result.document {
            changed.source = source.clone();
            if writes_sections {
                let known = normalize::duplicate_ids(&document);
                duplicates = normalize::new_ids(&mut changed, &known);
            }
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
        let key = (self.rank[&h], self.docs[d].key);
        self.gather(h, Some(&source), key, result.entries);
        if writes_links {
            let sources = self.link_sources(hi);
            normalize::link_targets(&mut document, &sources);
        }
        let diagnostics: Vec<Diagnostic> = result
            .diagnostics
            .into_iter()
            .map(|mut diag| {
                places::locate(&mut diag, &document.sources);
                diag.source.get_or_insert_with(|| source.clone());
                diag
            })
            .chain(duplicates)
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
            NodeKind::Collection(name) => {
                let name = name.clone();
                self.send_collection(n, name)
            }
            NodeKind::Barrier(_) => self.fired(n),
        }
    }

    fn spawn_project(&mut self, n: usize, q: HookRef) {
        let decl = self.graph.decl(q);
        let id = decl.id.clone();
        let parts: Vec<&[u8]> = self.nodes[n]
            .preds
            .iter()
            .filter(|&&p| {
                matches!(&self.nodes[p].kind, NodeKind::Collection(x) if names_collection(&decl.reads, x))
            })
            .map(|&p| self.nodes[p].digest.as_slice())
            .collect();
        let phase = format!("hook/project {id}");
        let format_key = self.format_key(q);
        let client = Arc::clone(&self.clients[q.plugin]);
        let key = match &self.cache {
            Some(cache) => {
                let mut all: Vec<&[u8]> = vec![phase.as_bytes()];
                all.push(&format_key);
                all.extend(parts);
                let key = cache.key(&client, "hook/project", &all);
                // A project hook may read any document, overlays included.
                if let Some(key) = &key
                    && cache.is_volatile(None)
                {
                    cache.mark_volatile(key);
                }
                key
            }
            _ => None,
        };
        let cache = self.cache.clone();
        let format = self.format.clone();
        tracing::debug!("hook {}", self.graph.label(q));
        self.tasks.spawn(async move {
            let name = format.name.clone();
            let result = cache::get_or_make(&cache, &name, &key, async {
                let params = HookProjectParams { hook: id, format };
                Ok(client.hook_project(params).await?)
            })
            .await?;
            Ok(Done::Project { node: n, result })
        });
    }

    /// Applies a project hook's result.
    fn project_done(&mut self, n: usize, mut result: HookProjectResult) -> Result<(), HostError> {
        let NodeKind::Project(q) = self.nodes[n].kind else {
            return Err(HostError::Internal(
                "a collection answered as a project hook".into(),
            ));
        };
        let rank = self.rank[&q];
        if self.cache.is_some() {
            self.nodes[n].digest = cache::digest(&(&result.entries, &result.documents));
        }
        let entries = std::mem::take(&mut result.entries);
        self.gather(q, None, (rank, (0, 0)), entries);
        self.dependencies
            .extend(std::mem::take(&mut result.dependencies));
        let documents = std::mem::take(&mut result.documents);
        let first_new = self.docs.len();
        for diag in &mut result.diagnostics {
            places::locate(diag, &[]);
        }
        if !result.diagnostics.is_empty() {
            self.diagnostics
                .push(((rank, (usize::MAX, 0), 0), result.diagnostics));
        }
        if self.after_render {
            if !documents.is_empty() {
                tracing::warn!(
                    "hook {} generated documents after render; they are ignored",
                    self.graph.label(q)
                );
            }
        } else {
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
            let source = &document.source;
            let wrong = if !is_safe_output_path(source) {
                Some("is not a valid path".to_owned())
            } else if self.all_sources.insert(source.clone()) {
                None
            } else {
                let earlier = self.generated.iter().find(|(_, s)| s == source);
                Some(match earlier {
                    Some((by, _)) if by.plugin != g.plugin => {
                        format!("plugin `{}` generated too", self.clients[by.plugin].name())
                    }
                    Some(_) => "it generated before".to_owned(),
                    None if new.iter().any(|d: &Document| d.source == *source) => {
                        "it generated twice".to_owned()
                    }
                    None => "is taken".to_owned(),
                })
            };
            if let Some(wrong) = wrong {
                problems.push(Diagnostic {
                    severity: Severity::Error,
                    message: format!(
                        "plugin `{}` generated a document at `{source}`, which {wrong}",
                        self.clients[g.plugin].name(),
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

    /// Stamps the entries hook `h` wrote (on the document `source`, for a
    /// document hook) and adds them to their collections, sorting by
    /// `key` and then result order.
    fn gather(
        &mut self,
        h: HookRef,
        source: Option<&str>,
        key: (usize, (usize, usize)),
        written: Entries,
    ) {
        if written.is_empty() {
            return;
        }
        let client = &self.clients[h.plugin];
        let label = self.graph.label(h);
        let writer = Writer {
            who: HookOrRender::Hook(h),
            label: &label,
            from: client.plugin_name(),
            stash: client.stash(),
            source,
        };
        let mut problems = Vec::new();
        let stamped = entries::stamp(self.plan, &writer, written, &mut problems);
        if !problems.is_empty() {
            self.diagnostics.push(((key.0, key.1, 1), problems));
        }
        for (i, (name, entry)) in stamped.into_iter().enumerate() {
            if let Some(&n) = self.collections.get(&name)
                && self.nodes[n].writers.contains(&h)
            {
                self.nodes[n].entries.push(((key.0, key.1, i), entry));
            }
        }
    }

    /// Sends the collection of node `n` to every plugin that reads it and
    /// has not been sent it, each reduced to the shape its plugin's first
    /// reader declared. A held collection is not sent.
    fn send_collection(&mut self, n: usize, name: String) -> Result<(), HostError> {
        let node = &mut self.nodes[n];
        let entries = match node.provided.take() {
            Some(Provided::Sent(digest)) => {
                node.digest = digest;
                return self.fired(n);
            }
            Some(Provided::Send(entries)) => entries,
            None => {
                node.entries.sort_by_key(|(key, _)| *key);
                node.entries.iter().map(|(_, e)| e.clone()).collect()
            }
        };
        if self.cache.is_some() {
            node.digest = entries::digest(&entries);
        }
        if node.held {
            return self.fired(n);
        }
        let mut to: Vec<(usize, &lsdocs_protocol::Shape)> = Vec::new();
        if let Some(info) = self.plan.collections.get(&name) {
            for (who, shape) in &info.readers {
                let p = match who {
                    HookOrRender::Hook(h) => h.plugin,
                    HookOrRender::Render(p) => *p,
                };
                if !to.iter().any(|(q, _)| *q == p) {
                    to.push((p, shape));
                }
            }
        }
        if to.is_empty() {
            return self.fired(n);
        }
        let sends: Vec<(Arc<PluginClient>, Vec<Entry>)> = to
            .iter()
            .map(|&(p, shape)| {
                (
                    Arc::clone(&self.clients[p]),
                    entries::project(&entries, shape),
                )
            })
            .collect();
        let to: Vec<usize> = to.into_iter().map(|(p, _)| p).collect();
        tracing::debug!("collection `{name}` to {} plugin(s)", to.len());
        let format = self.format.clone();
        self.tasks.spawn(async move {
            futures_util::future::try_join_all(sends.into_iter().map(|(client, entries)| {
                let params = CollectionParams {
                    name: name.clone(),
                    entries,
                    format: format.clone(),
                };
                async move { client.send_collection(params).await }
            }))
            .await?;
            Ok(Done::Delivered { node: n, to })
        });
        Ok(())
    }

    /// Reports the run's diagnostics (sorted) and dependencies.
    fn finish(&mut self, report: &mut BuildReport, root: &Path) {
        self.diagnostics.sort_by_key(|(key, _)| *key);
        for (_, diagnostics) in std::mem::take(&mut self.diagnostics) {
            report.diagnostics.extend(diagnostics);
        }
        add_dependencies(report, root, &self.dependencies);
    }

    /// The digests of the collections sent in this run, and the entries
    /// of those held, in order.
    fn collections(&mut self) -> (BTreeMap<String, Vec<u8>>, BTreeMap<String, Vec<Entry>>) {
        let mut sent = BTreeMap::new();
        let mut held = BTreeMap::new();
        for node in &mut self.nodes {
            let NodeKind::Collection(name) = &node.kind else {
                continue;
            };
            if node.held || (self.after_render && name == FILES) {
                node.entries.sort_by_key(|(key, _)| *key);
                let entries = std::mem::take(&mut node.entries);
                held.insert(name.clone(), entries.into_iter().map(|(_, e)| e).collect());
            } else {
                sent.insert(name.clone(), node.digest.clone());
            }
        }
        (sent, held)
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
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    use lsdocs_plugin_sdk::doctree::{Custom, Document, Node, Value, text};
    use lsdocs_plugin_sdk::protocol::{
        Diagnostic, FileContent, FileEntry, RenderFormat, RenderParams, RenderResult, RenderedPage,
        Severity, Stage,
    };
    use lsdocs_plugin_sdk::{
        Collection, Context, DocumentOutput, Hook, InspectDocument, Plugin, PluginError,
        PluginResult, ProjectOutput, Renderer, Rewrite, RewriteDocument, RunProject,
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
            versioning: None,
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
        let mut init = initialize_params(&config, &root, files, crate::host_info());
        let stash = root.join("stash");
        let _ = std::fs::remove_dir_all(&stash);
        init.stash = std::path::absolute(stash)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        Plugins::start(&config, init, &root, &builtins, &["html".to_owned()], false)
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
            run_pre_render(
                plugins,
                &plugins.plans()[0],
                docs,
                cache,
                &mut report,
                &root("unused"),
            ),
        )
        .await
        .expect("the build did not finish in time");
        (result, report)
    }

    fn doc<'a>(docs: &'a [Document], source: &str) -> &'a Document {
        docs.iter().find(|d| d.source == source).unwrap()
    }

    // ---------------------------------------------------------------
    // config_order_is_kept
    // ---------------------------------------------------------------

    /// Appends its name to `metadata.trace`.
    struct Trace(&'static str);

    impl InspectDocument for Trace {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            let mut trace = match doc.metadata.get("trace") {
                Some(Value::Array(items)) => items.clone(),
                _ => Vec::new(),
            };
            trace.push(Value::from(self.0));
            out.set_metadata("trace", trace)
        }
    }

    /// A plugin `name` whose one hook applies [`Trace`]`(name)`.
    fn trace(name: &'static str) -> Plugin {
        Plugin::new(name, "0").hook(
            Hook::document("apply", Stage::Edit)
                .reads_metadata(&["trace"])
                .writes_metadata(&["trace"]),
            Trace(name),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn config_order_is_kept() {
        let plugins = start(
            "config-order",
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
    static SIGNALS: LazyLock<[Notify; 3]> =
        LazyLock::new(|| [Notify::new(), Notify::new(), Notify::new()]);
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
            Hook::document("wait", Stage::Layout)
                .reads_metadata(&["title"])
                .writes_metadata(&["wait"]),
            Wait::<T>,
        )
    }

    fn signaller<const T: usize>() -> Plugin {
        Plugin::new("signaller", "0").max_concurrency(8).hook(
            Hook::document("signal", Stage::Layout)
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
        // Ordered on each document, but no document waits for another.
        assert!({
            let graph = &plugins.plans()[0].graph;
            graph.precedes(graph.order[0], graph.order[1])
        });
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
    // collections_are_delivered_once_per_plugin, empty_project_runs_project_hooks
    // ---------------------------------------------------------------

    const NAV_ENTRIES: Collection<String> = Collection::new("nav-entries");
    const NAV_TREE: Collection<Vec<String>> = Collection::new("nav-tree");

    /// The one entry of a collection a project hook wrote.
    fn whole<T: serde::de::DeserializeOwned + Clone + Send + Sync + 'static>(
        ctx: &Context,
        c: &Collection<T>,
    ) -> PluginResult<T> {
        let entries = ctx.entries(c)?;
        match &entries[..] {
            [one] => Ok(one.value.clone()),
            other => Err(PluginError::new(format!("{} entries", other.len()))),
        }
    }

    /// `[[source, value], ...]` of a collection's entries.
    fn pairs(ctx: &Context, name: &str) -> PluginResult<Value> {
        let raw = ctx.entries_value(name)?;
        Ok(Value::Array(
            raw.iter()
                .map(|e| serde_json::json!([e.source, e.value]))
                .collect(),
        ))
    }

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
            out.add(&NAV_ENTRIES, doc.source.clone())
        }
    }

    struct Tree<const T: usize>;

    impl<const T: usize> RunProject for Tree<T> {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            TREE_RUNS[T].fetch_add(1, Ordering::SeqCst);
            TREE_INPUT.lock().unwrap()[T] = Some(pairs(ctx, "nav-entries")?);
            let entries = ctx.entries(&NAV_ENTRIES)?;
            out.add(&NAV_TREE, entries.iter().map(|e| e.value.clone()).collect())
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
            out.set_metadata("nav", whole(ctx, &NAV_TREE)?)
        }
    }

    fn nav<const T: usize>() -> Plugin {
        Plugin::new("nav", "0")
            .hook(
                Hook::document("entries", Stage::Layout)
                    .reads_metadata(&["title"])
                    .writes(&NAV_ENTRIES),
                Entries,
            )
            .hook(
                Hook::project("tree", Stage::Layout)
                    .reads(&NAV_ENTRIES)
                    .writes(&NAV_TREE),
                Tree::<T>,
            )
            .hook(
                Hook::document("apply", Stage::Layout)
                    .reads(&NAV_TREE)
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
            Some(serde_json::json!([
                ["a.md", "a.md"],
                ["b.md", "b.md"],
                ["c.md", "c.md"]
            ]))
        );
        for d in &docs {
            assert_eq!(d.metadata["nav"], serde_json::json!(SOURCES));
        }
        plugins.stop().await;
    }

    const UNUSED: Collection<Value> = Collection::new("unused");

    /// Reads `nav-tree` from two hooks.
    struct Reader;

    impl InspectDocument for Reader {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("other", whole(ctx, &NAV_TREE)?)
        }
    }

    impl RunProject for Reader {
        async fn run(&self, _: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            whole(ctx, &NAV_TREE).map(drop)
        }
    }

    fn reader() -> Plugin {
        Plugin::new("reader", "0")
            .hook(
                Hook::document("doc", Stage::Layout)
                    .priority(lsdocs_plugin_sdk::Priority::LAST)
                    .reads(&NAV_TREE)
                    .writes_metadata(&["other"]),
                Reader,
            )
            .hook(
                Hook::project("all", Stage::Layout)
                    .priority(lsdocs_plugin_sdk::Priority::LAST)
                    .reads(&NAV_TREE)
                    .writes(&UNUSED),
                Reader,
            )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn collections_are_delivered_once_per_plugin() {
        let plugins = start(
            "collections",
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
        assert_eq!(TREE_INPUT.lock().unwrap()[2], Some(serde_json::json!([])));
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // generated_documents_flow_downstream
    // ---------------------------------------------------------------

    const SEEN: Collection<bool> = Collection::new("seen");
    const ALL: Collection<Vec<String>> = Collection::new("all");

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
            out.add(&SEEN, true)
        }
    }

    struct Collect;

    impl RunProject for Collect {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let seen = ctx.entries(&SEEN)?;
            out.add(&ALL, seen.iter().filter_map(|e| e.source.clone()).collect())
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
            out.set_metadata("all", whole(ctx, &ALL)?)
        }
    }

    fn generator() -> Plugin {
        Plugin::new("gen", "0")
            .hook(
                Hook::document("early", Stage::Draft)
                    .reads_metadata(&["title"])
                    .writes_metadata(&["early"]),
                Mark("early"),
            )
            .hook(
                Hook::project("gen", Stage::Draft)
                    .reads_metadata(&["early"])
                    .writes_documents(),
                Generate,
            )
            .hook(
                Hook::document("late", Stage::Layout)
                    .reads_metadata(&["title"])
                    .writes_metadata(&["late"])
                    .writes(&SEEN),
                Late,
            )
            .hook(
                Hook::project("collect", Stage::Layout)
                    .reads(&SEEN)
                    .writes(&ALL),
                Collect,
            )
            .hook(
                Hook::document("show", Stage::Layout)
                    .reads(&ALL)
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
                        Hook::document("add", Stage::Draft)
                            .reads_metadata(&["title"])
                            .writes_custom(&["x"]),
                        AddX,
                    )
                }),
                ("sees", || {
                    Plugin::new("sees", "0").hook(
                        Hook::document("see", Stage::Layout)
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
                    out.add(&SEEN, true)
                }
                _ => out.add(&SEEN, true),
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
                        Hook::document("fail", Stage::Edit)
                            .reads_metadata(&["title"])
                            .writes(&SEEN),
                        Fail,
                    )
                }),
                ("waits", || {
                    Plugin::new("waits", "0")
                        .hook(Hook::project("wait", Stage::Layout).reads(&SEEN), NeverRuns)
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

    // ---------------------------------------------------------------
    // project_hooks_of_other_plugins_overlap, project_reader_waits_for_writer,
    // project_hook_waits_for_generator, project_hooks_of_one_plugin_keep_order
    // ---------------------------------------------------------------

    /// Waits for [`ProjectSignal`].
    struct ProjectWait<const T: usize>;

    impl<const T: usize> RunProject for ProjectWait<T> {
        async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            SIGNALS[T].notified().await;
            Ok(())
        }
    }

    /// Signals [`ProjectWait`].
    struct ProjectSignal<const T: usize>;

    impl<const T: usize> RunProject for ProjectSignal<T> {
        async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            SIGNALS[T].notify_one();
            Ok(())
        }
    }

    const WAITED: Collection<Value> = Collection::new("waited");
    const SIGNALLED: Collection<Value> = Collection::new("signalled");

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn project_hooks_of_other_plugins_overlap() {
        let plugins = start(
            "project-overlap",
            &[
                ("waits", || {
                    Plugin::new("waits", "0").hook(
                        Hook::project("wait", Stage::Draft).writes(&WAITED),
                        ProjectWait::<2>,
                    )
                }),
                ("signals", || {
                    Plugin::new("signals", "0").hook(
                        Hook::project("signal", Stage::Edit).writes(&SIGNALLED),
                        ProjectSignal::<2>,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        // Ordered in the graph (an earlier stage), but sharing no data:
        // `signal` runs while `wait` waits for it.
        let graph = &plugins.plans()[0].graph;
        assert!(graph.precedes(graph.order[0], graph.order[1]));
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        plugins.stop().await;
    }

    /// Sleeps, then runs `then`.
    async fn slowly<T>(then: impl FnOnce() -> T) -> T {
        tokio::time::sleep(Duration::from_millis(100)).await;
        then()
    }

    const WRITTEN: Collection<String> = Collection::new("written");
    static READ: Mutex<Option<String>> = Mutex::new(None);

    struct WriteSlowly;

    impl RunProject for WriteSlowly {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            slowly(|| out.add(&WRITTEN, "written".to_owned())).await
        }
    }

    struct ReadWritten;

    impl RunProject for ReadWritten {
        async fn run(&self, _: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            *READ.lock().unwrap() = Some(whole(ctx, &WRITTEN)?);
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn project_reader_waits_for_writer() {
        let plugins = start(
            "project-reader",
            &[
                ("writes", || {
                    Plugin::new("writes", "0").hook(
                        Hook::project("write", Stage::Draft).writes(&WRITTEN),
                        WriteSlowly,
                    )
                }),
                ("reads", || {
                    Plugin::new("reads", "0").hook(
                        Hook::project("read", Stage::Edit)
                            .reads(&WRITTEN)
                            .writes(&UNUSED),
                        ReadWritten,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(*READ.lock().unwrap(), Some("written".to_owned()));
        plugins.stop().await;
    }

    static GENERATED: AtomicBool = AtomicBool::new(false);
    static SAW_GENERATED: Mutex<Option<bool>> = Mutex::new(None);

    struct GenerateSlowly;

    impl RunProject for GenerateSlowly {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            slowly(|| GENERATED.store(true, Ordering::SeqCst)).await;
            let mut doc = Document::new("gen.md");
            doc.children.push(text("generated"));
            out.document(doc);
            Ok(())
        }
    }

    struct SeeGenerated;

    impl RunProject for SeeGenerated {
        async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            *SAW_GENERATED.lock().unwrap() = Some(GENERATED.load(Ordering::SeqCst));
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn project_hook_waits_for_generator() {
        let plugins = start(
            "project-generator",
            &[
                ("gen", || {
                    Plugin::new("gen", "0").hook(
                        Hook::project("gen", Stage::Draft).writes_documents(),
                        GenerateSlowly,
                    )
                }),
                // `after` shares no data with `gen`, but every document
                // must be past `mark`, which `gen.md` still walks. With no
                // parsed documents, only waiting for `gen` holds it back.
                ("after", || {
                    Plugin::new("after", "0")
                        .hook(
                            Hook::document("mark", Stage::Draft)
                                .priority(lsdocs_plugin_sdk::Priority::LAST)
                                .reads_metadata(&["title"])
                                .writes_metadata(&["marked"]),
                            Mark("marked"),
                        )
                        .hook(
                            Hook::project("after", Stage::Edit).writes(&UNUSED),
                            SeeGenerated,
                        )
                }),
            ],
            &[],
        )
        .await;
        let mut docs = Vec::new();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(*SAW_GENERATED.lock().unwrap(), Some(true));
        assert_eq!(
            doc(&docs, "gen.md").metadata["marked"],
            serde_json::json!(true)
        );
        plugins.stop().await;
    }

    static FIRST_RAN: AtomicBool = AtomicBool::new(false);
    static SAW_FIRST: Mutex<Option<bool>> = Mutex::new(None);

    struct First;

    impl RunProject for First {
        async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            slowly(|| FIRST_RAN.store(true, Ordering::SeqCst)).await;
            Ok(())
        }
    }

    struct Second;

    impl RunProject for Second {
        async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            *SAW_FIRST.lock().unwrap() = Some(FIRST_RAN.load(Ordering::SeqCst));
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn project_hooks_of_one_plugin_keep_order() {
        let plugins = start(
            "project-one-plugin",
            &[("one", || {
                Plugin::new("one", "0")
                    .hook(Hook::project("first", Stage::Layout).writes(&WAITED), First)
                    .hook(
                        Hook::project("second", Stage::Layout).writes(&SIGNALLED),
                        Second,
                    )
            })],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(*SAW_FIRST.lock().unwrap(), Some(true));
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

    /// A collecting plugin, as an instance `<name>` declares it: `read`
    /// writes each document's source to `<name>.collected`, and
    /// `conclude` generates `<config name>.md` holding everything
    /// collected in its metadata, so a second instance's `read` gets the
    /// very requests the first's did. Each instance is the plugin
    /// `collector`; only the collection it names differs (a builtin cannot
    /// see its config name).
    struct CollectSource(Collection<Value>);

    impl InspectDocument for CollectSource {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.add(&self.0, Value::from(doc.source.clone()))
        }
    }

    struct Conclude(Collection<Value>);

    impl RunProject for Conclude {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let mut doc = Document::new(format!("{}.md", ctx.config().name));
            doc.metadata
                .insert("collected".into(), pairs(ctx, self.0.name())?);
            out.document(doc);
            Ok(())
        }
    }

    fn collector(name: &'static str) -> Plugin {
        let collected = Collection::<Value>::new(name);
        Plugin::new("collector", "0")
            .cacheable()
            .hook(
                Hook::document("read", Stage::Edit)
                    .reads_metadata(&["title"])
                    .writes(&collected),
                CollectSource(collected),
            )
            .hook(
                // In a later stage, so the other instance's `read` does
                // not see this instance's generated page.
                Hook::project("conclude", Stage::Layout)
                    .reads(&collected)
                    .writes_documents(),
                Conclude(collected),
            )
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
        let three = serde_json::json!([["a.md", "a.md"], ["b.md", "b.md"], ["c.md", "c.md"]]);
        for round in ["cold", "warm"] {
            begin(&cache);
            let mut docs = documents();
            let (result, _) = run_cached(&plugins, &mut docs, &cache).await;
            result.unwrap();
            assert_eq!(doc(&docs, "one.md").metadata["collected"], three, "{round}");
            assert_eq!(doc(&docs, "two.md").metadata["collected"], three, "{round}");
        }
        assert!(hits(&cache) > 0);
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // index_hooks_write_files
    // ---------------------------------------------------------------

    /// The pages rendered, which the `files` hook reads.
    const PAGES_READ: Collection<RenderedPage> = Collection::new("pages");
    /// The files the host writes.
    const FILES_OUT: Collection<FileEntry> = Collection::new("files");

    /// Output files: each `(path, content)`.
    struct Out(&'static [(&'static str, &'static str)]);

    impl RunProject for Out {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            for (path, text) in self.0 {
                out.add(
                    &FILES_OUT,
                    FileEntry::new(*path, FileContent::Bytes(text.as_bytes().to_vec())),
                )?;
            }
            Ok(())
        }
    }

    /// A plugin `name` writing `files` after rendering, as the hook
    /// `files`.
    fn files(name: &str, files: &'static [(&'static str, &'static str)]) -> Plugin {
        Plugin::new(name, "0").hook(
            Hook::project("files", Stage::Index)
                .reads(&PAGES_READ)
                .writes(&FILES_OUT),
            Out(files),
        )
    }

    /// A renderer of nothing.
    struct Rend;

    impl Renderer for Rend {
        fn formats(&self) -> Vec<RenderFormat> {
            vec!["html".into()]
        }

        async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
            Ok(RenderResult::default())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn index_hooks_write_files_in_graph_order() {
        let plugins = start(
            "index",
            &[
                ("one", || {
                    files("one", &[("x.txt", "one"), ("page.html", "one")])
                }),
                ("rend", || {
                    files("rend", &[("x.txt", "rend")]).renderer(Rend)
                }),
                ("two", || files("two", &[("y.txt", "two")])),
            ],
            &[],
        )
        .await;
        let mut report = BuildReport::default();
        let provide = BTreeMap::from([(PAGES.to_owned(), Vec::new())]);
        let mut files = run_post_render(
            &plugins,
            &plugins.plans()[0],
            provide,
            &Exported::default(),
            &None,
            &mut report,
            &root("unused"),
        )
        .await
        .unwrap();
        let files: Vec<(String, String)> = files
            .remove(FILES)
            .unwrap()
            .into_iter()
            .map(|e| (e.from, e.value["path"].as_str().unwrap().to_owned()))
            .collect();
        let want = [
            ("one", "x.txt"),
            ("one", "page.html"),
            ("rend", "x.txt"),
            ("two", "y.txt"),
        ];
        assert_eq!(files, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // cached_hooks_are_keyed_on_the_collections_they_read
    // ---------------------------------------------------------------

    const TITLES: Collection<String> = Collection::new("titles");
    const TITLE_LIST: Collection<Vec<String>> = Collection::new("title-list");

    struct TitleEntries;

    impl InspectDocument for TitleEntries {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.add(&TITLES, doc.title().unwrap_or_default())
        }
    }

    struct TitleTree;

    impl RunProject for TitleTree {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let titles = ctx.entries(&TITLES)?;
            out.add(
                &TITLE_LIST,
                titles.iter().map(|e| e.value.clone()).collect(),
            )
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
            out.set_metadata("titles", whole(ctx, &TITLE_LIST)?)
        }
    }

    fn titles() -> Plugin {
        Plugin::new("titles", "0")
            .cacheable()
            .hook(
                Hook::document("entries", Stage::Layout)
                    .reads_metadata(&["title"])
                    .writes(&TITLES),
                TitleEntries,
            )
            .hook(
                Hook::project("tree", Stage::Layout)
                    .reads(&TITLES)
                    .writes(&TITLE_LIST),
                TitleTree,
            )
            .hook(
                Hook::document("apply", Stage::Layout)
                    .reads(&TITLE_LIST)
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
    async fn cached_hooks_are_keyed_on_the_collections_they_read() {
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
        // new title misses its entry, the tree (its collection changed) and
        // every apply (theirs did): only b.md's and c.md's entries hit.
        assert_eq!(hit_counts, [0, 7, 2]);
        assert_eq!(outputs[1], serde_json::json!(["A", "b.md", "c.md"]));
        assert_eq!(outputs[2], serde_json::json!(["Z", "b.md", "c.md"]));
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // Collections: delivery, projection, order, the stash
    // ---------------------------------------------------------------

    /// A hook declaration with collection items `reads` and `writes`, each
    /// `(name, shape)`; it also reads `title` and writes `meta`, if given.
    fn decl(
        id: &str,
        scope: lsdocs_plugin_sdk::protocol::Scope,
        reads: &[(&str, Value)],
        writes: &[(&str, Value)],
        meta: Option<&str>,
    ) -> lsdocs_plugin_sdk::protocol::HookDecl {
        use lsdocs_plugin_sdk::protocol::{CollectionItem, Data};
        let item = |(name, shape): &(&str, Value)| {
            Data::Collection(CollectionItem {
                name: (*name).into(),
                shape: serde_json::from_value(shape.clone()).unwrap(),
            })
        };
        let mut r: Vec<Data> = reads.iter().map(item).collect();
        r.push(Data::Metadata("title".into()));
        let mut w: Vec<Data> = writes.iter().map(item).collect();
        w.extend(meta.map(|m| Data::Metadata(m.into())));
        lsdocs_plugin_sdk::protocol::HookDecl {
            id: id.into(),
            scope,
            stage: Stage::Layout,
            // A reader of a collection runs after its writers.
            priority: if reads.is_empty() {
                lsdocs_plugin_sdk::Priority::NORMAL
            } else {
                lsdocs_plugin_sdk::Priority::LATE
            },
            reads: r,
            writes: w,
            formats: Vec::new(),
        }
    }

    /// Lets a document hook handler be given to [`Plugin::dynamic_hook`],
    /// which takes handlers for every scope.
    macro_rules! document_only {
        ($($t:ty),*) => {$(
            impl RewriteDocument for $t {
                async fn run(
                    &self,
                    _: &mut Document,
                    _: &mut DocumentOutput<Rewrite>,
                    _: &Context,
                ) -> PluginResult<()> {
                    Err(PluginError::new("an inspecting hook"))
                }
            }

            impl RunProject for $t {
                async fn run(&self, _: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
                    Err(PluginError::new("a document hook"))
                }
            }
        )*};
    }

    document_only!(WriteValue, Show2, Blob, ReadBlobs);

    /// Writes the value made from the document's source to `name`.
    struct WriteValue(&'static str, fn(&str) -> Value);

    impl InspectDocument for WriteValue {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.add_value(self.0, (self.1)(&doc.source))
        }
    }

    /// Sets metadata `key` to the `[[from, source, value], ...]` of the
    /// collection `name`.
    struct Show2(&'static str, &'static str);

    impl InspectDocument for Show2 {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            let raw = ctx.entries_value(self.0)?;
            let all: Vec<Value> = raw
                .iter()
                .map(|e| serde_json::json!([e.from, e.source, e.value]))
                .collect();
            out.set_metadata(self.1, all)
        }
    }

    fn record(fields: &[(&str, &str)]) -> Value {
        let map: serde_json::Map<String, Value> = fields
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Value::from(*v)))
            .collect();
        serde_json::json!({ "record": map })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn entries_are_projected_per_reader() {
        use lsdocs_plugin_sdk::protocol::Scope::Document as Doc;
        let plugins = start(
            "projected",
            &[
                ("w", || {
                    let full =
                        record(&[("path", "string"), ("kind", "string"), ("order", "integer")]);
                    Plugin::new("w", "0").dynamic_hook(
                        decl("w", Doc, &[], &[("assets", full)], None),
                        WriteValue(
                            "assets",
                            |s| serde_json::json!({"path": s, "kind": "css", "order": 1}),
                        ),
                    )
                }),
                ("a", || {
                    Plugin::new("a", "0").dynamic_hook(
                        decl(
                            "a",
                            Doc,
                            &[("assets", record(&[("path", "string")]))],
                            &[],
                            Some("a"),
                        ),
                        Show2("assets", "a"),
                    )
                }),
                ("b", || {
                    let shape = record(&[("path", "string"), ("kind", "string")]);
                    Plugin::new("b", "0").dynamic_hook(
                        decl("b", Doc, &[("assets", shape)], &[], Some("b")),
                        Show2("assets", "b"),
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let d = doc(&docs, "b.md");
        assert_eq!(
            d.metadata["a"][1],
            serde_json::json!(["w", "b.md", {"path": "b.md"}])
        );
        assert_eq!(
            d.metadata["b"][1],
            serde_json::json!(["w", "b.md", {"path": "b.md", "kind": "css"}])
        );
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn unwritten_collection_is_empty() {
        use lsdocs_plugin_sdk::protocol::Scope::Document as Doc;
        let plugins = start(
            "unwritten",
            &[("r", || {
                Plugin::new("r", "0").dynamic_hook(
                    decl(
                        "r",
                        Doc,
                        &[("nobody", serde_json::json!("any"))],
                        &[],
                        Some("seen"),
                    ),
                    Show2("nobody", "seen"),
                )
            })],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        for d in &docs {
            assert_eq!(d.metadata["seen"], serde_json::json!([]));
        }
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn entries_are_stamped_and_ordered() {
        use lsdocs_plugin_sdk::protocol::Scope::{Document as Doc, Project};
        let plugins = start(
            "stamped",
            &[
                ("w1", || {
                    Plugin::new("one", "0").dynamic_hook(
                        decl("d", Doc, &[], &[("c", serde_json::json!("string"))], None),
                        WriteValue("c", |s| Value::from(s)),
                    )
                }),
                ("w2", || {
                    Plugin::new("two", "0").dynamic_hook(
                        decl("d", Doc, &[], &[("c", serde_json::json!("string"))], None),
                        WriteValue("c", |s| Value::from(format!("x-{s}"))),
                    )
                }),
                ("r", || {
                    Plugin::new("r", "0").dynamic_hook(
                        decl(
                            "r",
                            Project,
                            &[("c", serde_json::json!("string"))],
                            &[],
                            None,
                        ),
                        Record,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, report) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(
            RECORDED.lock().unwrap().clone(),
            Some(serde_json::json!([
                ["one", "a.md", "a.md"],
                ["one", "b.md", "b.md"],
                ["one", "c.md", "c.md"],
                ["two", "a.md", "x-a.md"],
                ["two", "b.md", "x-b.md"],
                ["two", "c.md", "x-c.md"],
            ]))
        );
        plugins.stop().await;
    }

    static RECORDED: Mutex<Option<Value>> = Mutex::new(None);

    /// Records `[[from, source, value], ...]` of `c`.
    struct Record;

    impl RunProject for Record {
        async fn run(&self, _: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let raw = ctx.entries_value("c")?;
            let all: Vec<Value> = raw
                .iter()
                .map(|e| serde_json::json!([e.from, e.source, e.value]))
                .collect();
            *RECORDED.lock().unwrap() = Some(Value::Array(all));
            Ok(())
        }
    }

    impl InspectDocument for Record {
        async fn run(&self, _: &Document, _: &mut DocumentOutput, _: &Context) -> PluginResult<()> {
            Err(PluginError::new("a project hook"))
        }
    }

    impl RewriteDocument for Record {
        async fn run(
            &self,
            _: &mut Document,
            _: &mut DocumentOutput<Rewrite>,
            _: &Context,
        ) -> PluginResult<()> {
            Err(PluginError::new("a project hook"))
        }
    }

    /// Writes `<source>.bin` (holding the source) to its stash and the
    /// file to `blobs`.
    struct Blob;

    impl InspectDocument for Blob {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            let file = ctx
                .stash()
                .write(&format!("{}.bin", doc.source), doc.source.as_bytes())?;
            out.add_value("blobs", serde_json::to_value(file)?)
        }
    }

    /// Sets `bytes` to the contents of every `blobs` file, joined.
    struct ReadBlobs;

    impl InspectDocument for ReadBlobs {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            ctx: &Context,
        ) -> PluginResult<()> {
            let mut all = String::new();
            for e in ctx.entries_value("blobs")?.iter() {
                let file: lsdocs_plugin_sdk::shape::File = serde_json::from_value(e.value.clone())?;
                all.push_str(&String::from_utf8_lossy(&ctx.stash().read(&file)?));
            }
            out.set_metadata("bytes", all)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stash_files_survive_cached_results() {
        use lsdocs_plugin_sdk::protocol::Scope::Document as Doc;
        let plugins = start(
            "stash",
            &[
                ("blob", || {
                    Plugin::new("blob", "0").cacheable().dynamic_hook(
                        decl("w", Doc, &[], &[("blobs", serde_json::json!("file"))], None),
                        Blob,
                    )
                }),
                ("reads", || {
                    Plugin::new("reads", "0").cacheable().dynamic_hook(
                        decl(
                            "r",
                            Doc,
                            &[("blobs", serde_json::json!("file"))],
                            &[],
                            Some("bytes"),
                        ),
                        ReadBlobs,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let cache = new_cache("stash-cache", &plugins);
        let stash = plugins.clients()[0].stash().to_path_buf();
        let mut hit_counts = Vec::new();
        for round in 0..3 {
            if round == 2 {
                std::fs::write(stash.join("a.md.bin"), "A!").unwrap();
            }
            begin(&cache);
            let mut docs = documents();
            let (result, report) = run_cached(&plugins, &mut docs, &cache).await;
            result.unwrap();
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            hit_counts.push(hits(&cache));
            let want = if round == 2 {
                "A!b.mdc.md"
            } else {
                "a.mdb.mdc.md"
            };
            assert_eq!(
                doc(&docs, "c.md").metadata["bytes"],
                serde_json::json!(want),
                "{round}"
            );
        }
        // Cold; then every result; then the writer's (its documents did
        // not change) but no reader's: a file it reads changed.
        assert_eq!(hit_counts, [0, 6, 3]);
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // stage barriers
    // ---------------------------------------------------------------

    /// One log per barrier test.
    static LOGS: [Mutex<Vec<String>>; 7] = [const { Mutex::new(Vec::new()) }; 7];

    /// Logs `"<name> <source>"` to `LOGS[L]` when done, after sleeping
    /// first on the document `slow`.
    struct Logged<const L: usize> {
        name: &'static str,
        slow: &'static str,
    }

    impl<const L: usize> InspectDocument for Logged<L> {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            if doc.source == self.slow {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            LOGS[L]
                .lock()
                .unwrap()
                .push(format!("{} {}", self.name, doc.source));
            out.set_metadata(self.name, true)
        }
    }

    /// A plugin whose document hook `name` in `stage`, at `priority`, is
    /// [`Logged`].
    fn logged_at<const L: usize>(
        name: &'static str,
        stage: Stage,
        slow: &'static str,
        priority: u16,
    ) -> Plugin {
        let hook = Hook::document(name, stage)
            .priority(priority)
            .reads_metadata(&["title"])
            .writes_metadata(&[name]);
        Plugin::new(name, "0")
            .max_concurrency(8)
            .hook(hook, Logged::<L> { name, slow })
    }

    /// [`logged_at`] the default priority.
    fn logged<const L: usize>(name: &'static str, stage: Stage, slow: &'static str) -> Plugin {
        logged_at::<L>(name, stage, slow, lsdocs_plugin_sdk::Priority::NORMAL)
    }

    /// Where `entry` is in `LOGS[l]`.
    fn log_at(l: usize, entry: &str) -> usize {
        let log = LOGS[l].lock().unwrap();
        log.iter()
            .position(|e| e == entry)
            .unwrap_or_else(|| panic!("{entry} is not in {log:?}"))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn barrier_waits_for_every_document() {
        let plugins = start(
            "barrier-every",
            &[
                ("late", || logged::<0>("edit", Stage::Edit, "")),
                ("slow", || logged::<0>("draft", Stage::Draft, "a.md")),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(log_at(0, "draft a.md") < log_at(0, "edit b.md"));
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn generated_document_counted_in_barrier() {
        let plugins = start(
            "barrier-generated",
            &[
                ("gen", || {
                    Plugin::new("gen", "0").hook(
                        Hook::project("gen", Stage::Draft).writes_documents(),
                        Generate,
                    )
                }),
                ("slow", || logged::<1>("draft", Stage::Draft, "gen.md")),
                ("late", || logged::<1>("edit", Stage::Edit, "")),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        assert!(log_at(1, "draft gen.md") < log_at(1, "edit a.md"));
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn layout_sees_page_generated_in_edit() {
        let plugins = start(
            "barrier-edit-generated",
            &[
                ("gen", || {
                    Plugin::new("gen", "0").hook(
                        Hook::project("gen", Stage::Edit).writes_documents(),
                        Generate,
                    )
                }),
                ("look", || logged::<2>("layout", Stage::Layout, "")),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        log_at(2, "layout gen.md");
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn empty_stage_does_not_hang() {
        let plugins = start(
            "barrier-empty",
            &[("only", || logged::<3>("layout", Stage::Layout, ""))],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        plugins.stop().await;

        let plugins = start(
            "barrier-no-documents",
            &[
                ("one", || logged::<3>("draft", Stage::Draft, "")),
                ("two", || logged::<3>("layout", Stage::Layout, "")),
            ],
            &[],
        )
        .await;
        let mut docs = Vec::new();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn error_before_barrier_stops_build() {
        let plugins = start(
            "barrier-error",
            &[
                ("fails", || {
                    Plugin::new("fails", "0").max_concurrency(8).hook(
                        Hook::document("fail", Stage::Draft)
                            .reads_metadata(&["title"])
                            .writes(&SEEN),
                        Fail,
                    )
                }),
                ("late", || logged::<4>("edit", Stage::Edit, "")),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        let error = result.expect_err("the build should fail").to_string();
        assert!(error.contains("boom"), "{error}");
        assert!(LOGS[4].lock().unwrap().is_empty());
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cached_documents_count_off_barriers() {
        let plugins = start(
            "barrier-cached",
            &[
                ("late", || logged::<5>("edit", Stage::Edit, "").cacheable()),
                ("slow", || {
                    logged::<5>("draft", Stage::Draft, "a.md").cacheable()
                }),
            ],
            &SOURCES,
        )
        .await;
        let cache = new_cache("barrier-cached-cache", &plugins);
        begin(&cache);
        let mut docs = documents();
        let (result, _) = run_cached(&plugins, &mut docs, &cache).await;
        result.unwrap();

        LOGS[5].lock().unwrap().clear();
        begin(&cache);
        let mut docs = documents();
        docs[2].children.push(text("changed"));
        let (result, _) = run_cached(&plugins, &mut docs, &cache).await;
        result.unwrap();
        assert!(hits(&cache) > 0);
        assert_eq!(*LOGS[5].lock().unwrap(), ["draft c.md", "edit c.md"]);
        plugins.stop().await;
    }

    fn audit_files(name: &str, files: &'static [(&'static str, &'static str)]) -> Plugin {
        Plugin::new(name, "0").hook(
            Hook::project("files", Stage::Audit)
                .reads(&PAGES_READ)
                .writes(&FILES_OUT),
            Out(files),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn audit_runs_after_index() {
        let plugins = start(
            "audit",
            &[
                ("chk", || audit_files("chk", &[("z.txt", "chk")])),
                ("one", || files("one", &[("x.txt", "one")])),
            ],
            &[],
        )
        .await;
        let mut report = BuildReport::default();
        let provide = BTreeMap::from([(PAGES.to_owned(), Vec::new())]);
        let mut files = run_post_render(
            &plugins,
            &plugins.plans()[0],
            provide,
            &Exported::default(),
            &None,
            &mut report,
            &root("unused"),
        )
        .await
        .unwrap();
        let files: Vec<String> = files
            .remove(FILES)
            .unwrap()
            .into_iter()
            .map(|e| e.from)
            .collect();
        assert_eq!(files, ["one", "chk"]);
        plugins.stop().await;
    }

    // ---------------------------------------------------------------
    // priorities and the generate stage
    // ---------------------------------------------------------------

    /// Sets `saw` to whether the document has the `written` key.
    struct Saw;

    impl InspectDocument for Saw {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.set_metadata("saw", doc.metadata.contains_key("written"))
        }
    }

    /// Sets `written`, after a while on `a.md`.
    struct Write;

    impl InspectDocument for Write {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            if doc.source == "a.md" {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            out.set_metadata("written", true)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn unrelated_hooks_run_in_priority_order_on_a_page() {
        // The reader is configured first and declares no read of what the
        // writer writes; only priority orders them.
        let plugins = start(
            "priority-order",
            &[
                ("reader", || {
                    Plugin::new("reader", "0").max_concurrency(8).hook(
                        Hook::document("read", Stage::Edit)
                            .priority(lsdocs_plugin_sdk::Priority::LATE)
                            .reads_metadata(&["title"])
                            .writes_metadata(&["saw"]),
                        Saw,
                    )
                }),
                ("writer", || {
                    Plugin::new("writer", "0").max_concurrency(8).hook(
                        Hook::document("write", Stage::Edit)
                            .priority(lsdocs_plugin_sdk::Priority::EARLY)
                            .writes_metadata(&["written"]),
                        Write,
                    )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        for d in &docs {
            assert_eq!(d.metadata["saw"], serde_json::json!(true), "{}", d.source);
        }
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn every_draft_hook_sees_generated_pages() {
        let plugins = start(
            "generate-stage",
            &[
                ("gen", || {
                    Plugin::new("gen", "0").hook(
                        Hook::project("gen", Stage::Generate).writes_documents(),
                        Generate,
                    )
                }),
                ("scan", || logged::<6>("scan", Stage::Generate, "a.md")),
                ("draft", || logged::<6>("draft", Stage::Draft, "")),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        for d in &docs {
            assert_eq!(d.metadata["draft"], serde_json::json!(true), "{}", d.source);
        }
        // No draft hook starts before `generate` is done on every page.
        assert!(log_at(6, "scan a.md") < log_at(6, "draft b.md"));
        assert!(log_at(6, "scan a.md") < log_at(6, "draft gen.md"));
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn late_page_walks_only_later_hooks() {
        let plugins = start(
            "late-page",
            &[
                ("gen", || {
                    Plugin::new("gen", "0").hook(
                        Hook::project("gen", Stage::Edit).writes_documents(),
                        Generate,
                    )
                }),
                ("marks", || {
                    Plugin::new("marks", "0")
                        .hook(
                            Hook::document("e300", Stage::Edit)
                                .priority(300)
                                .writes_metadata(&["e300"]),
                            Mark("e300"),
                        )
                        .hook(
                            Hook::document("e700", Stage::Edit)
                                .priority(700)
                                .writes_metadata(&["e700"]),
                            Mark("e700"),
                        )
                        .hook(
                            Hook::document("lay", Stage::Layout).writes_metadata(&["lay"]),
                            Mark("lay"),
                        )
                }),
            ],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        let generated = doc(&docs, "gen.md");
        assert!(!generated.metadata.contains_key("e300"));
        assert_eq!(generated.metadata["e700"], serde_json::json!(true));
        assert_eq!(generated.metadata["lay"], serde_json::json!(true));
        assert_eq!(doc(&docs, "a.md").metadata["e300"], serde_json::json!(true));
        plugins.stop().await;
    }

    static PASSED: Notify = Notify::const_new();
    const UNREAD: Collection<bool> = Collection::new("unread");

    /// A project hook that waits for [`Release`].
    struct Held;

    impl RunProject for Held {
        async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
            PASSED.notified().await;
            out.add(&UNREAD, true)
        }
    }

    /// Releases [`Held`].
    struct Release;

    impl InspectDocument for Release {
        async fn run(
            &self,
            _: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            PASSED.notify_one();
            out.set_metadata("released", true)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn unrelated_project_hook_is_passed() {
        let plugins = start(
            "project-passed",
            &[("held", || {
                Plugin::new("held", "0")
                    .hook(Hook::project("held", Stage::Edit).writes(&UNREAD), Held)
                    .hook(
                        Hook::document("release", Stage::Edit)
                            .priority(lsdocs_plugin_sdk::Priority::LATE)
                            .writes_metadata(&["released"]),
                        Release,
                    )
            })],
            &SOURCES,
        )
        .await;
        let mut docs = documents();
        let (result, _) = run(&plugins, &mut docs).await;
        result.unwrap();
        plugins.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn empty_stages_do_not_hang() {
        let plugins = start(
            "empty-stages",
            &[("marks", || {
                Plugin::new("marks", "0")
                    .hook(
                        Hook::document("g", Stage::Generate).writes_metadata(&["g"]),
                        Mark("g"),
                    )
                    .hook(
                        Hook::document("l", Stage::Layout).writes_metadata(&["l"]),
                        Mark("l"),
                    )
            })],
            &[],
        )
        .await;
        let (result, _) = run(&plugins, &mut Vec::new()).await;
        result.unwrap();
        plugins.stop().await;
    }
}
