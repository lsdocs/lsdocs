//! The build graph: hooks ordered by stage and priority.
//!
//! [`build_graph`] takes the hooks every configured plugin declared and
//! orders those that run for a format by the rules in the wire spec ("Ordering"): stage, then
//! priority, then config order, then each plugin's own order of its
//! hooks. Reads and writes add no order; they decide which hooks a
//! project hook waits for, and collections are checked to be written
//! before they are read. The result is fixed at startup and does not
//! depend on timing.

use std::collections::BTreeSet;
use std::fmt;

use lsdocs_protocol::{Data, HookDecl, Scope, Stage, kind_matches};

pub use lsdocs_protocol::{FILES, PAGES};

/// The hooks one configured plugin instance declared.
#[derive(Debug, Clone)]
pub struct PluginHooks {
    /// The plugin's own name (`plugin.name` in its `initialize` result).
    pub name: String,
    /// The name in the project configuration; used in diagnostics.
    pub config_name: String,
    /// The declared hooks, in the plugin's own order.
    pub hooks: Vec<HookDecl>,
    /// If the plugin renders: the collections its renderer reads and
    /// writes.
    pub render: Option<(Vec<Data>, Vec<Data>)>,
    /// The names of the formats it renders.
    pub formats: Vec<String>,
}

/// The plugin that renders `format`: the first in config order that does.
pub fn renderer(plugins: &[PluginHooks], format: &str) -> Option<usize> {
    plugins
        .iter()
        .position(|p| p.render.is_some() && p.formats.iter().any(|f| f == format))
}

/// A hook: the plugin's index in the configuration and the hook's index in
/// that plugin's declaration.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct HookRef {
    /// Index of the plugin in config order.
    pub plugin: usize,
    /// Index of the hook in the plugin's declaration.
    pub hook: usize,
}

/// Why the hook graph could not be built. Every one is a startup error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// A hook's priority is above [`lsdocs_protocol::MAX_PRIORITY`].
    PriorityOutOfRange {
        /// The hook.
        hook: String,
        /// Its priority.
        priority: u16,
    },
    /// A hook reads `{"documents": {}}`, which is write-only.
    DocumentsRead {
        /// The hook.
        hook: String,
    },
    /// A hook reads a collection before a hook (or renderer) that writes
    /// it, or at the same priority as a writer of another plugin.
    CollectionReadBeforeWritten {
        /// The collection.
        name: String,
        /// The reading hook.
        reader: String,
        /// The writing hook or renderer.
        writer: String,
    },
    /// A renderer reads a collection a post-render (`index` or `audit`)
    /// hook writes.
    RenderReadsPostRender {
        /// The collection.
        name: String,
        /// The post-render hook writing it.
        hook: String,
    },
    /// A post-render (`index` or `audit`) hook that is not `project` scope.
    PostRenderScope {
        /// The hook.
        hook: String,
        /// Its stage's name.
        stage: &'static str,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PriorityOutOfRange { hook, priority } => write!(
                f,
                "hook {hook} has priority {priority}; a priority is from 0 to {}",
                lsdocs_protocol::MAX_PRIORITY
            ),
            Self::DocumentsRead { hook } => write!(
                f,
                "hook {hook} reads documents, which is write-only: every hook from the draft stage on sees every page"
            ),
            Self::CollectionReadBeforeWritten {
                name,
                reader,
                writer,
            } => write!(
                f,
                "hook {reader} reads collection `{name}` but is not ordered after {writer}, which writes it (a later stage, a higher priority, or for hooks of one plugin, a later hook)"
            ),
            Self::RenderReadsPostRender { name, hook } => write!(
                f,
                "a renderer reads collection `{name}`, which the hook {hook} writes after render"
            ),
            Self::PostRenderScope { hook, stage } => write!(
                f,
                "hook {hook} runs in the {stage} stage, so its scope must be project"
            ),
        }
    }
}

impl std::error::Error for GraphError {}

/// The ordered hooks. The default is the graph of no hooks.
#[derive(Debug, Clone, Default)]
pub struct BuildGraph {
    /// Every hook, in an order that respects the graph.
    pub order: Vec<HookRef>,
    plugins: Vec<PluginHooks>,
    /// First flat index of each plugin's hooks.
    offsets: Vec<usize>,
    /// `reach[a][b]`: a path from `a` to `b`.
    reach: Vec<Vec<bool>>,
    /// Direct edges, for display.
    direct: Vec<Vec<bool>>,
}

impl BuildGraph {
    fn flat(&self, h: HookRef) -> usize {
        self.offsets[h.plugin] + h.hook
    }

    /// The hook's declaration.
    pub fn decl(&self, h: HookRef) -> &HookDecl {
        &self.plugins[h.plugin].hooks[h.hook]
    }

    /// Whether `a` must run before `b` (a path from `a` to `b`).
    pub fn precedes(&self, a: HookRef, b: HookRef) -> bool {
        self.reach[self.flat(a)][self.flat(b)]
    }

    /// What each plugin declared, in config order.
    pub fn plugins(&self) -> &[PluginHooks] {
        &self.plugins
    }

    /// `"<config name>/<id>"`.
    pub fn label(&self, h: HookRef) -> String {
        label(&self.plugins, h)
    }

    /// The graph as text, for `--graph`: one hook per line in order,
    /// `<n>. <stage> <scope> <config name>/<id> (priority <p>)`, then, if it has
    /// predecessors, a line `  after: <label>, <label>` naming only the
    /// closest ones (the transitive reduction of the order).
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (i, &h) in self.order.iter().enumerate() {
            let d = self.decl(h);
            let scope = match d.scope {
                Scope::Document => "document",
                Scope::Project => "project",
            };
            out.push_str(&format!(
                "{}. {} {} {} (priority {})\n",
                i + 1,
                stage_name(d.stage),
                scope,
                self.label(h),
                d.priority,
            ));
            let me = self.flat(h);
            let after: Vec<String> =
                self.order
                    .iter()
                    .filter(|&&o| {
                        let f = self.flat(o);
                        self.direct[f][me]
                            && !self.order.iter().any(|&q| {
                                self.reach[f][self.flat(q)] && self.reach[self.flat(q)][me]
                            })
                    })
                    .map(|&o| self.label(o))
                    .collect();
            if !after.is_empty() {
                out.push_str(&format!("  after: {}\n", after.join(", ")));
            }
        }
        out
    }
}

fn stage_name(s: Stage) -> &'static str {
    match s {
        Stage::Generate => "generate",
        Stage::Draft => "draft",
        Stage::Edit => "edit",
        Stage::Layout => "layout",
        Stage::Index => "index",
        Stage::Audit => "audit",
    }
}

/// Whether hooks of `s` run after render: `index` and `audit`.
pub fn post_render(s: Stage) -> bool {
    matches!(s, Stage::Index | Stage::Audit)
}

fn label(plugins: &[PluginHooks], h: HookRef) -> String {
    format!(
        "{}/{}",
        plugins[h.plugin].config_name, plugins[h.plugin].hooks[h.hook].id
    )
}

/// Whether two data items overlap: node, directive and role items when
/// one's kind pattern matches the other's (`"*"` matches every one, a role
/// pattern the roles of its domain); metadata and collections by name;
/// documents with documents.
pub fn items_overlap(x: &Data, y: &Data) -> bool {
    match (x, y) {
        (Data::Metadata(a), Data::Metadata(b)) => a == b,
        (Data::Collection(a), Data::Collection(b)) => a.name == b.name,
        (Data::Documents(_), Data::Documents(_)) => true,
        _ => match (x.kind_pattern(), y.kind_pattern()) {
            (Some(a), Some(b)) => kind_matches(&a, &b) || kind_matches(&b, &a),
            _ => false,
        },
    }
}

/// Whether a hook that reads `b` waits for one that writes `a`: they share
/// an item (see [`items_overlap`]) other than `files`, of which a hook
/// reads the entries written before render.
fn overlap(a: &[Data], b: &[Data]) -> bool {
    a.iter()
        .filter(|x| !matches!(x, Data::Collection(c) if c.name == FILES))
        .any(|x| b.iter().any(|y| items_overlap(x, y)))
}

/// Whether `list` names the collection `name`.
fn names_collection(list: &[Data], name: &str) -> bool {
    list.iter()
        .any(|d| matches!(d, Data::Collection(c) if c.name == name))
}

/// Edges with a maintained transitive closure.
struct Edges {
    reach: Vec<Vec<bool>>,
    direct: Vec<Vec<bool>>,
}

impl Edges {
    fn new(n: usize) -> Self {
        Self {
            reach: vec![vec![false; n]; n],
            direct: vec![vec![false; n]; n],
        }
    }

    /// Adds `a -> b`; every edge follows the order, so none closes a cycle.
    fn add(&mut self, a: usize, b: usize) {
        self.direct[a][b] = true;
        if self.reach[a][b] {
            return;
        }
        let n = self.reach.len();
        let from: Vec<usize> = (0..n).filter(|&u| u == a || self.reach[u][a]).collect();
        let to: Vec<usize> = (0..n).filter(|&v| v == b || self.reach[b][v]).collect();
        for &u in &from {
            for &v in &to {
                self.reach[u][v] = true;
            }
        }
    }
}

/// Orders the hooks of every configured plugin that run for `format`, whose
/// renderer is [`renderer`]'s. A [`HookRef`] is an index into all the hooks
/// its plugin declared.
///
/// # Errors
///
/// A [`GraphError`] for any startup error the wire spec lists.
pub fn build_graph(plugins: &[PluginHooks], format: &str) -> Result<BuildGraph, GraphError> {
    let mut offsets = Vec::with_capacity(plugins.len());
    let mut refs = Vec::new();
    for (pi, pl) in plugins.iter().enumerate() {
        offsets.push(refs.len());
        for hi in 0..pl.hooks.len() {
            refs.push(HookRef {
                plugin: pi,
                hook: hi,
            });
        }
    }
    let n = refs.len();
    let decl = |i: usize| &plugins[refs[i].plugin].hooks[refs[i].hook];
    let name = |i: usize| label(plugins, refs[i]);

    for i in 0..n {
        let d = decl(i);
        if post_render(d.stage) && d.scope != Scope::Project {
            return Err(GraphError::PostRenderScope {
                hook: name(i),
                stage: stage_name(d.stage),
            });
        }
        if d.priority > lsdocs_protocol::MAX_PRIORITY {
            return Err(GraphError::PriorityOutOfRange {
                hook: name(i),
                priority: d.priority,
            });
        }
        if d.reads.iter().any(|x| matches!(x, Data::Documents(_))) {
            return Err(GraphError::DocumentsRead { hook: name(i) });
        }
    }

    let reads: Vec<&[Data]> = (0..n).map(|i| decl(i).reads.as_slice()).collect();
    let writes: Vec<&[Data]> = (0..n).map(|i| decl(i).writes.as_slice()).collect();
    let flows = |w: usize, r: usize| overlap(writes[w], reads[r]);
    let generates = |i: usize| writes[i].iter().any(|x| matches!(x, Data::Documents(_)));
    let is_doc = |i: usize| decl(i).scope == Scope::Document;

    // The order: stage, priority, config order, the plugin's own order.
    let key = |i: usize| {
        (
            decl(i).stage,
            decl(i).priority,
            refs[i].plugin,
            refs[i].hook,
        )
    };
    let active: Vec<usize> = (0..n).filter(|&i| decl(i).runs_for(format)).collect();
    let mut sorted = active.clone();
    sorted.sort_by_key(|&i| key(i));

    // Edges, all in that order: every pair of hooks in different stages
    // (stages are barriers); every pair of document hooks of a stage (a
    // document walks them one at a time, in order); and, in a stage, a
    // project hook after what it reads and before what reads it, and a
    // generator before every later document hook.
    let mut edges = Edges::new(n);
    for (x, &a) in sorted.iter().enumerate() {
        for &b in &sorted[x + 1..] {
            let linked = decl(a).stage != decl(b).stage
                || (is_doc(a) && is_doc(b))
                || flows(a, b)
                || (generates(a) && is_doc(b));
            if linked {
                edges.add(a, b);
            }
        }
    }

    // Collections: every writer ordered before every reader. At the same
    // stage and priority, only hooks of one plugin are ordered by their
    // declaration; config order never decides it.
    let mut collections: BTreeSet<&str> = BTreeSet::new();
    for &i in &active {
        for d in reads[i].iter().chain(writes[i]) {
            if let Data::Collection(c) = d
                && c.name != FILES
            {
                collections.insert(&c.name);
            }
        }
    }
    for &x in &collections {
        let naming = |lists: &[&[Data]]| -> Vec<usize> {
            let names = |&i: &usize| names_collection(lists[i], x);
            active.iter().copied().filter(names).collect()
        };
        let (readers, writers) = (naming(&reads), naming(&writes));
        for &rd in &readers {
            for &wr in &writers {
                let (kw, kr) = (key(wr), key(rd));
                let tie_across_plugins = kw.0 == kr.0 && kw.1 == kr.1 && kw.2 != kr.2;
                if rd != wr && (kw > kr || tie_across_plugins) {
                    return Err(GraphError::CollectionReadBeforeWritten {
                        name: x.to_string(),
                        reader: name(rd),
                        writer: name(wr),
                    });
                }
            }
        }
    }
    if let Some(pl) = renderer(plugins, format).map(|p| &plugins[p])
        && let Some((render_reads, render_writes)) = &pl.render
    {
        for &i in &active {
            let post = post_render(decl(i).stage);
            for d in render_reads {
                if let Data::Collection(c) = d
                    && post
                    && names_collection(writes[i], &c.name)
                {
                    return Err(GraphError::RenderReadsPostRender {
                        name: c.name.clone(),
                        hook: name(i),
                    });
                }
            }
            for d in render_writes {
                if let Data::Collection(c) = d
                    && !post
                    && names_collection(reads[i], &c.name)
                {
                    return Err(GraphError::CollectionReadBeforeWritten {
                        name: c.name.clone(),
                        reader: name(i),
                        writer: format!("{}/render", pl.config_name),
                    });
                }
            }
        }
    }

    let order = sorted.into_iter().map(|i| refs[i]).collect();
    Ok(BuildGraph {
        order,
        plugins: plugins.to_vec(),
        offsets,
        reach: edges.reach,
        direct: edges.direct,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use lsdocs_protocol::{DEFAULT_PRIORITY, Empty, HookDecl, Scope, Stage};

    fn n(k: &str) -> Data {
        Data::Node(k.into())
    }
    fn m(k: &str) -> Data {
        Data::Metadata(k.into())
    }
    fn e(k: &str) -> Data {
        Data::Collection(lsdocs_protocol::CollectionItem {
            name: k.into(),
            shape: lsdocs_protocol::Shape::Named(lsdocs_protocol::NamedShape::Any),
        })
    }
    fn d(k: &str) -> Data {
        Data::Directive(k.into())
    }
    fn ro(k: &str) -> Data {
        Data::Role(k.into())
    }
    fn docs() -> Data {
        Data::Documents(Empty {})
    }
    fn h(id: &str, scope: Scope, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        HookDecl {
            id: id.into(),
            scope,
            stage,
            priority: DEFAULT_PRIORITY,
            formats: Vec::new(),
            reads: reads.to_vec(),
            writes: writes.to_vec(),
        }
    }
    fn doc(id: &str, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        h(id, Scope::Document, stage, reads, writes)
    }
    fn proj(id: &str, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        h(id, Scope::Project, stage, reads, writes)
    }
    /// `decl` at `priority`.
    fn at(mut decl: HookDecl, priority: u16) -> HookDecl {
        decl.priority = priority;
        decl
    }
    fn p(name: &str, hooks: Vec<HookDecl>) -> PluginHooks {
        PluginHooks {
            name: name.into(),
            config_name: name.into(),
            hooks,
            render: None,
            formats: vec!["html".into()],
        }
    }
    fn r(plugin: usize, hook: usize) -> HookRef {
        HookRef { plugin, hook }
    }
    fn build_graph(plugins: &[PluginHooks]) -> Result<BuildGraph, GraphError> {
        super::build_graph(plugins, "html")
    }
    /// `decl`, for `format` alone.
    fn only(format: &str, mut decl: HookDecl) -> HookDecl {
        decl.formats = vec![format.into()];
        decl
    }
    /// Every pair of the order is consistent with `precedes`.
    fn order_respects_edges(g: &BuildGraph) {
        for i in 0..g.order.len() {
            for j in (i + 1)..g.order.len() {
                assert!(!g.precedes(g.order[j], g.order[i]));
            }
        }
    }

    #[test]
    fn hooks_of_other_formats_are_left_out() {
        let plugins = [
            p(
                "a",
                vec![
                    only("html", proj("h", Stage::Layout, &[], &[e("c")])),
                    doc("all", Stage::Edit, &[], &[]),
                    only("pdf", proj("p", Stage::Draft, &[], &[])),
                ],
            ),
            // Reads `c` too early, which only a build of HTML writes.
            p(
                "b",
                vec![only("pdf", doc("r", Stage::Draft, &[e("c")], &[]))],
            ),
        ];
        let html = super::build_graph(&plugins, "html").unwrap();
        assert_eq!(html.order, [r(0, 1), r(0, 0)]);
        assert!(html.precedes(r(0, 1), r(0, 0)));
        let pdf = super::build_graph(&plugins, "pdf").unwrap();
        assert_eq!(pdf.order, [r(0, 2), r(1, 0), r(0, 1)]);
        assert_eq!(pdf.label(pdf.order[1]), "b/r");
        assert!(
            pdf.render()
                .starts_with("1. draft project a/p (priority 500)")
        );
        assert_eq!(super::build_graph(&plugins, "x").unwrap().order, [r(0, 1)]);
    }

    /// `files` holds what was written before render: no hook that writes it
    /// later is waited for.
    #[test]
    fn index_reads_files() {
        let g = build_graph(&[
            p(
                "a",
                vec![proj("rw", Stage::Index, &[e(FILES)], &[e(FILES)])],
            ),
            p("b", vec![proj("w", Stage::Index, &[], &[e(FILES)])]),
            p("c", vec![proj("r", Stage::Index, &[e(FILES)], &[])]),
        ])
        .unwrap();
        assert!(!g.precedes(r(0, 0), r(2, 0)) && !g.precedes(r(1, 0), r(2, 0)));
        assert!(!g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn stage_orders_hooks() {
        let g = build_graph(&[
            p("a", vec![doc("lay", Stage::Layout, &[], &[m("x")])]),
            p("b", vec![at(doc("ed", Stage::Edit, &[], &[m("y")]), 900)]),
            p(
                "c",
                vec![at(proj("gen", Stage::Generate, &[], &[docs()]), 999)],
            ),
            p("d", vec![at(doc("dr", Stage::Draft, &[], &[m("z")]), 0)]),
        ])
        .unwrap();
        assert_eq!(g.order, vec![r(2, 0), r(3, 0), r(1, 0), r(0, 0)]);
        assert!(g.precedes(r(2, 0), r(3, 0)));
        assert!(g.precedes(r(3, 0), r(1, 0)));
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn audit_after_index() {
        let g = build_graph(&[p(
            "a",
            vec![
                proj("au", Stage::Audit, &[], &[]),
                proj("ix", Stage::Index, &[], &[]),
            ],
        )])
        .unwrap();
        assert!(g.precedes(r(0, 1), r(0, 0)));
    }

    #[test]
    fn post_render_hooks_must_be_project_scope() {
        for (stage, name) in [(Stage::Index, "index"), (Stage::Audit, "audit")] {
            let err = build_graph(&[p("a", vec![doc("x", stage, &[], &[])])])
                .err()
                .unwrap();
            assert_eq!(
                err.to_string(),
                format!("hook a/x runs in the {name} stage, so its scope must be project")
            );
        }
    }

    #[test]
    fn priority_orders_within_a_stage() {
        let g = build_graph(&[
            p("a", vec![at(doc("late", Stage::Edit, &[], &[m("x")]), 700)]),
            p(
                "b",
                vec![at(doc("early", Stage::Edit, &[], &[m("y")]), 300)],
            ),
        ])
        .unwrap();
        assert_eq!(g.order, vec![r(1, 0), r(0, 0)]);
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn reads_do_not_order() {
        // The reader is configured, and so runs, before the writer.
        let g = build_graph(&[
            p("a", vec![doc("rd", Stage::Layout, &[m("toc")], &[])]),
            p("b", vec![doc("wr", Stage::Layout, &[], &[m("toc")])]),
        ])
        .unwrap();
        assert_eq!(g.order, vec![r(0, 0), r(1, 0)]);
    }

    #[test]
    fn equal_priority_goes_to_config_order_then_hook_order() {
        let g = build_graph(&[
            p(
                "a",
                vec![
                    doc("two", Stage::Edit, &[], &[]),
                    doc("one", Stage::Edit, &[], &[]),
                ],
            ),
            p("b", vec![doc("x", Stage::Edit, &[], &[])]),
        ])
        .unwrap();
        assert_eq!(g.order, vec![r(0, 0), r(0, 1), r(1, 0)]);
    }

    #[test]
    fn document_hooks_of_a_stage_form_a_chain() {
        let g = build_graph(&[
            p("toc", vec![doc("toc", Stage::Layout, &[], &[m("toc")])]),
            p(
                "hl",
                vec![doc("hl", Stage::Layout, &[n("code")], &[n("code")])],
            ),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn project_hook_waits_only_for_what_it_reads() {
        let g = build_graph(&[
            p("a", vec![doc("w", Stage::Edit, &[], &[e("c")])]),
            p("b", vec![doc("other", Stage::Edit, &[], &[m("x")])]),
            p("c", vec![at(proj("rd", Stage::Edit, &[e("c")], &[]), 600)]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(2, 0)));
        // A document hook it does not read from, and a project hook, do
        // not hold it up.
        assert!(!g.precedes(r(1, 0), r(2, 0)));
        let g = build_graph(&[
            p("a", vec![proj("unrelated", Stage::Edit, &[], &[m("y")])]),
            p("b", vec![at(proj("rd", Stage::Edit, &[m("x")], &[]), 600)]),
        ])
        .unwrap();
        assert!(!g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn document_hook_after_project_hook_waits_only_if_it_reads_it() {
        let g = build_graph(&[
            p("a", vec![proj("p", Stage::Edit, &[], &[e("c")])]),
            p("b", vec![at(doc("rd", Stage::Edit, &[e("c")], &[]), 600)]),
            p("c", vec![at(doc("free", Stage::Edit, &[], &[m("x")]), 600)]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
        // `free` follows `rd` in the chain, so it waits through it.
        assert!(g.precedes(r(0, 0), r(2, 0)));
        let g = build_graph(&[
            p("a", vec![proj("p", Stage::Edit, &[], &[e("c")])]),
            p("c", vec![at(doc("free", Stage::Edit, &[], &[m("x")]), 600)]),
        ])
        .unwrap();
        assert!(!g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn generator_precedes_every_later_document_hook() {
        let g = build_graph(&[
            p(
                "a",
                vec![at(doc("before", Stage::Edit, &[], &[m("x")]), 100)],
            ),
            p("b", vec![at(proj("gen", Stage::Edit, &[], &[docs()]), 300)]),
            p("c", vec![doc("after", Stage::Edit, &[], &[m("y")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(2, 0)));
        assert!(!g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn collection_writer_before_reader() {
        let g = build_graph(&[
            p(
                "rd",
                vec![at(proj("rd", Stage::Layout, &[e("c")], &[]), 600)],
            ),
            p("w1", vec![doc("w", Stage::Layout, &[], &[e("c")])]),
            p("w2", vec![proj("w", Stage::Edit, &[], &[e("c")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
        assert!(g.precedes(r(2, 0), r(0, 0)));
    }

    #[test]
    fn collection_reader_before_writer_is_an_error() {
        // By priority, and by stage.
        for (reader, writer) in [
            (
                doc("rd", Stage::Edit, &[e("c")], &[]),
                at(proj("w", Stage::Edit, &[], &[e("c")]), 600),
            ),
            (
                at(doc("rd", Stage::Draft, &[e("c")], &[]), 900),
                at(proj("w", Stage::Edit, &[], &[e("c")]), 100),
            ),
        ] {
            let err = build_graph(&[p("a", vec![writer]), p("b", vec![reader])])
                .err()
                .unwrap();
            assert_eq!(
                err,
                GraphError::CollectionReadBeforeWritten {
                    name: "c".into(),
                    reader: "b/rd".into(),
                    writer: "a/w".into(),
                }
            );
        }
    }

    #[test]
    fn collection_tie_across_plugins_is_an_error() {
        // Config order would put the writer first; it does not count.
        let err = build_graph(&[
            p("a", vec![proj("w", Stage::Edit, &[], &[e("c")])]),
            p("b", vec![proj("rd", Stage::Edit, &[e("c")], &[])]),
        ])
        .err()
        .unwrap();
        assert!(
            matches!(&err, GraphError::CollectionReadBeforeWritten { reader, writer, .. }
                if reader == "b/rd" && writer == "a/w"),
            "{err}"
        );
    }

    #[test]
    fn collection_tie_within_a_plugin_uses_hook_order() {
        let g = build_graph(&[p(
            "a",
            vec![
                doc("w", Stage::Edit, &[], &[e("c")]),
                proj("rd", Stage::Edit, &[e("c")], &[]),
            ],
        )])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(0, 1)));
        let err = build_graph(&[p(
            "a",
            vec![
                proj("rd", Stage::Edit, &[e("c")], &[]),
                doc("w", Stage::Edit, &[], &[e("c")]),
            ],
        )])
        .err()
        .unwrap();
        assert!(
            matches!(err, GraphError::CollectionReadBeforeWritten { .. }),
            "{err}"
        );
    }

    #[test]
    fn priority_out_of_range_is_an_error() {
        build_graph(&[p("a", vec![at(doc("x", Stage::Edit, &[], &[]), 999)])]).unwrap();
        let err = build_graph(&[p("a", vec![at(doc("x", Stage::Edit, &[], &[]), 1000)])])
            .err()
            .unwrap();
        assert_eq!(
            err,
            GraphError::PriorityOutOfRange {
                hook: "a/x".into(),
                priority: 1000,
            }
        );
    }

    #[test]
    fn documents_in_reads_is_an_error() {
        let err = build_graph(&[p("a", vec![doc("x", Stage::Edit, &[docs()], &[])])])
            .err()
            .unwrap();
        assert_eq!(err, GraphError::DocumentsRead { hook: "a/x".into() });
    }

    #[test]
    fn render_reading_a_post_render_collection_is_an_error() {
        let mut renderer = p("html", vec![]);
        renderer.render = Some((vec![e("c")], vec![]));
        let writer = p("late", vec![proj("w", Stage::Index, &[], &[e("c")])]);
        let err = build_graph(&[renderer.clone(), writer]).err().unwrap();
        assert!(
            matches!(err, GraphError::RenderReadsPostRender { .. }),
            "{err}"
        );
        // A renderer writing what a layout hook reads is read too early.
        renderer.render = Some((vec![], vec![e("c")]));
        let reader = p("rd", vec![doc("r", Stage::Layout, &[e("c")], &[])]);
        let err = build_graph(&[renderer.clone(), reader]).err().unwrap();
        assert!(
            matches!(&err, GraphError::CollectionReadBeforeWritten { writer, .. }
                if writer == "html/render"),
            "{err}"
        );
        let reader = p("rd", vec![proj("r", Stage::Index, &[e("c")], &[])]);
        build_graph(&[renderer, reader]).unwrap();
    }

    #[test]
    fn star_flows_to_a_project_hook() {
        let g = build_graph(&[
            p("a", vec![proj("all", Stage::Layout, &[], &[n("*")])]),
            p(
                "b",
                vec![at(proj("py", Stage::Layout, &[ro("py:func")], &[]), 600)],
            ),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn role_pattern_flows_from_named_role() {
        let g = build_graph(&[
            p(
                "b",
                vec![proj("func", Stage::Layout, &[], &[ro("py:func")])],
            ),
            p("c", vec![proj("cpp", Stage::Layout, &[], &[ro("cpp:x")])]),
            p(
                "a",
                vec![at(proj("py", Stage::Layout, &[ro("py:*")], &[]), 600)],
            ),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(2, 0)));
        assert!(!g.precedes(r(1, 0), r(2, 0)));
        // A directive item is not a role item.
        let g = build_graph(&[
            p("b", vec![proj("y", Stage::Layout, &[], &[ro("note")])]),
            p(
                "a",
                vec![at(proj("x", Stage::Layout, &[d("note")], &[]), 600)],
            ),
        ])
        .unwrap();
        assert!(!g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn nav_example() {
        let nav = p(
            "nav",
            vec![
                doc("entries", Stage::Layout, &[m("title")], &[e("nav-entries")]),
                at(
                    proj("tree", Stage::Layout, &[e("nav-entries")], &[e("nav-tree")]),
                    600,
                ),
                at(
                    doc("apply", Stage::Layout, &[e("nav-tree")], &[m("nav")]),
                    700,
                ),
            ],
        );
        let hl = p(
            "hl",
            vec![doc("hl", Stage::Layout, &[n("code")], &[n("code")])],
        );
        let g = build_graph(&[nav, hl]).unwrap();
        assert_eq!(g.order, vec![r(0, 0), r(1, 0), r(0, 1), r(0, 2)]);
        assert!(g.precedes(r(0, 0), r(0, 1)));
        assert!(g.precedes(r(0, 1), r(0, 2)));
        // `hl` is in the stage's chain of document hooks, so it runs
        // before `apply` on a page; `tree` reads nothing it writes, so
        // `tree` does not wait for it.
        assert!(g.precedes(r(1, 0), r(0, 2)));
        assert!(!g.precedes(r(1, 0), r(0, 1)));
        order_respects_edges(&g);
        assert_eq!(g.label(r(0, 1)), "nav/tree");
    }

    #[test]
    fn render_lists_only_the_closest_predecessors() {
        let g = build_graph(&[
            p("a", vec![doc("x", Stage::Layout, &[], &[])]),
            p("b", vec![at(doc("y", Stage::Layout, &[], &[]), 600)]),
            p("c", vec![proj("z", Stage::Index, &[], &[])]),
        ])
        .unwrap();
        assert_eq!(
            g.render(),
            "1. layout document a/x (priority 500)\n\
             2. layout document b/y (priority 600)\n  after: a/x\n\
             3. index project c/z (priority 500)\n  after: b/y\n"
        );
    }

    #[test]
    fn order_is_deterministic() {
        let plugins = [
            p("a", vec![doc("x", Stage::Edit, &[], &[m("t")])]),
            p("b", vec![at(proj("y", Stage::Edit, &[m("t")], &[]), 300)]),
            p("c", vec![doc("z", Stage::Generate, &[], &[])]),
        ];
        let first = build_graph(&plugins).unwrap().order;
        for _ in 0..10 {
            assert_eq!(build_graph(&plugins).unwrap().order, first);
        }
    }
}
