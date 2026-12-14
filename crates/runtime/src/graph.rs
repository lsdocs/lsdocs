//! The build graph: hooks ordered from their declared reads and writes.
//!
//! [`build_graph`] takes the hooks every configured plugin declared and
//! orders them by the rules in the wire spec (stage, `before` / `after`,
//! data flow, config order). The result is fixed at startup and does not
//! depend on timing.

use std::collections::BTreeSet;
use std::fmt;

use lsdocs_protocol::{Data, HookDecl, Scope, Stage, kind_matches};

pub use lsdocs_protocol::{FILES, PAGES};

/// The hooks one configured plugin instance declared.
#[derive(Debug, Clone)]
pub struct PluginHooks {
    /// The plugin's own name (`plugin.name` in its `initialize` result);
    /// what `before` / `after` references match.
    pub name: String,
    /// The name in the project configuration; used in diagnostics.
    pub config_name: String,
    /// The declared hooks, in the plugin's own order.
    pub hooks: Vec<HookDecl>,
    /// If the plugin renders: the collections its renderer reads and
    /// writes.
    pub render: Option<(Vec<Data>, Vec<Data>)>,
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
    /// A `before` / `after` contradicts stage order.
    BeforeAfterAgainstStage {
        /// The hook that must run first.
        from: String,
        /// The hook that must run second.
        to: String,
    },
    /// `before` / `after` references form a cycle.
    BeforeAfterCycle {
        /// The hooks on the cycle, in order.
        hooks: Vec<String>,
    },
    /// A hook reads a collection before a hook (or renderer) that writes
    /// it.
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
    /// A `before` / `after` entry is not `<plugin>/<id>` or `<plugin>/*`.
    BadReference {
        /// The hook that has the entry.
        hook: String,
        /// The entry.
        reference: String,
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
            Self::BeforeAfterAgainstStage { from, to } => write!(
                f,
                "hook {from} is ordered before {to}, which runs in an earlier stage"
            ),
            Self::BeforeAfterCycle { hooks } => {
                write!(f, "before/after cycle among hooks: {}", hooks.join(" -> "))
            }
            Self::CollectionReadBeforeWritten {
                name,
                reader,
                writer,
            } => write!(
                f,
                "hook {reader} reads collection `{name}` but runs before {writer}, which writes it"
            ),
            Self::RenderReadsPostRender { name, hook } => write!(
                f,
                "a renderer reads collection `{name}`, which the hook {hook} writes after render"
            ),
            Self::BadReference { hook, reference } => write!(
                f,
                "hook {hook} has the reference {reference:?}; expected \"<plugin>/<id>\" or \"<plugin>/*\""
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
    /// Warnings for the log: `before` / `after` references naming a hook
    /// that a configured plugin does not have.
    pub warnings: Vec<String>,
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
    /// `<n>. <stage> <scope> <config name>/<id>`, then, if it has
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
                "{}. {} {} {}\n",
                i + 1,
                stage_name(d.stage),
                scope,
                self.label(h),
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

/// Whether the two lists share an item (see [`items_overlap`]).
fn overlap(a: &[Data], b: &[Data]) -> bool {
    a.iter().any(|x| b.iter().any(|y| items_overlap(x, y)))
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

    fn path(&self, a: usize, b: usize) -> bool {
        self.reach[a][b]
    }

    fn unordered(&self, a: usize, b: usize) -> bool {
        !self.path(a, b) && !self.path(b, a)
    }

    /// Adds `a -> b`; the caller has checked it closes no cycle.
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

    /// The nodes on a path from `from` to `to`, both included.
    fn find_path(&self, from: usize, to: usize) -> Vec<usize> {
        let n = self.direct.len();
        let mut prev = vec![usize::MAX; n];
        let mut seen = vec![false; n];
        let mut stack = vec![from];
        seen[from] = true;
        while let Some(u) = stack.pop() {
            if u == to {
                break;
            }
            for v in (0..n).rev() {
                if self.direct[u][v] && !seen[v] {
                    seen[v] = true;
                    prev[v] = u;
                    stack.push(v);
                }
            }
        }
        let mut path = vec![to];
        let mut cur = to;
        while cur != from && prev[cur] != usize::MAX {
            cur = prev[cur];
            path.push(cur);
        }
        path.reverse();
        path
    }
}

/// Orders the hooks of every configured plugin.
///
/// # Errors
///
/// A [`GraphError`] for any startup error the wire spec lists.
pub fn build_graph(plugins: &[PluginHooks]) -> Result<BuildGraph, GraphError> {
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

    // Validation, and the explicit edges (from, to) in hook order.
    let mut explicit: Vec<(usize, usize)> = Vec::new();
    let mut warnings = Vec::new();
    for i in 0..n {
        let d = decl(i);
        if post_render(d.stage) && d.scope != Scope::Project {
            return Err(GraphError::PostRenderScope {
                hook: name(i),
                stage: stage_name(d.stage),
            });
        }
        for (list, is_before) in [(&d.before, true), (&d.after, false)] {
            for reference in list {
                let Some((plugin, id)) = reference.rsplit_once('/') else {
                    return Err(GraphError::BadReference {
                        hook: name(i),
                        reference: reference.clone(),
                    });
                };
                if plugin.is_empty() || id.is_empty() {
                    return Err(GraphError::BadReference {
                        hook: name(i),
                        reference: reference.clone(),
                    });
                }
                let mut matched = false;
                for j in 0..n {
                    if plugins[refs[j].plugin].name != plugin {
                        continue;
                    }
                    if id == "*" || decl(j).id == id {
                        matched = true;
                        if j != i {
                            explicit.push(if is_before { (i, j) } else { (j, i) });
                        }
                    }
                }
                // An unconfigured plugin is ignored silently; a configured
                // one without the hook likely renamed it.
                if !matched && plugins.iter().any(|p| p.name == plugin) {
                    warnings.push(format!(
                        "hook {} names {reference} in `{}`, but plugin `{plugin}` has no hook `{id}`; the reference is ignored",
                        name(i),
                        if is_before { "before" } else { "after" },
                    ));
                }
            }
        }
    }
    let named = |a: usize, b: usize| {
        explicit
            .iter()
            .any(|&(x, y)| (x, y) == (a, b) || (x, y) == (b, a))
    };

    let reads: Vec<&[Data]> = (0..n).map(|i| decl(i).reads.as_slice()).collect();
    let writes: Vec<&[Data]> = (0..n).map(|i| decl(i).writes.as_slice()).collect();
    let flows = |w: usize, r: usize| overlap(writes[w], reads[r]);
    let related = |a: usize, b: usize| {
        flows(a, b) || flows(b, a) || overlap(writes[a], writes[b]) || named(a, b)
    };

    let mut edges = Edges::new(n);

    // 1. Stage order: stages are barriers, so every hook of an earlier
    // stage precedes every hook of a later one.
    for a in 0..n {
        for b in (a + 1)..n {
            if decl(a).stage != decl(b).stage {
                if decl(a).stage < decl(b).stage {
                    edges.add(a, b);
                } else {
                    edges.add(b, a);
                }
            }
        }
    }

    // 2. before / after.
    for &(from, to) in &explicit {
        if decl(from).stage > decl(to).stage {
            return Err(GraphError::BeforeAfterAgainstStage {
                from: name(from),
                to: name(to),
            });
        }
        if edges.path(to, from) {
            let mut hooks: Vec<String> = edges.find_path(to, from).into_iter().map(name).collect();
            hooks.insert(0, name(from));
            return Err(GraphError::BeforeAfterCycle { hooks });
        }
        edges.add(from, to);
    }

    // 3. Data flow, where it goes one way only. Flows through a collection
    // go first: a wrong collection order is a startup error (step 5),
    // while the other flows are tolerated, so a cyclic mix of flows must
    // not let a metadata or node flow decide the order of a collection's
    // writer and reader. Each pass visits pairs in (config, hook) order.
    let collection_flows = |w: usize, r: usize| {
        writes[w]
            .iter()
            .any(|d| matches!(d, Data::Collection(c) if names_collection(reads[r], &c.name)))
    };
    for collections_only in [true, false] {
        for a in 0..n {
            for b in (a + 1)..n {
                if !related(a, b) || !edges.unordered(a, b) {
                    continue;
                }
                let (ab, ba) = (flows(a, b), flows(b, a));
                if collections_only
                    && !((ab && !ba && collection_flows(a, b))
                        || (ba && !ab && collection_flows(b, a)))
                {
                    continue;
                }
                match (ab, ba) {
                    (true, false) => edges.add(a, b),
                    (false, true) => edges.add(b, a),
                    _ => {}
                }
            }
        }
    }

    // 4. Config order.
    for a in 0..n {
        for b in (a + 1)..n {
            if related(a, b) && edges.unordered(a, b) {
                edges.add(a, b);
            }
        }
    }

    // 5. Collections: every writer before every reader; renderers run
    // after every hook but the post-render ones.
    let mut collections: BTreeSet<&str> = BTreeSet::new();
    for i in 0..n {
        for d in reads[i].iter().chain(writes[i]) {
            if let Data::Collection(c) = d {
                collections.insert(&c.name);
            }
        }
    }
    for &x in &collections {
        let readers: Vec<usize> = (0..n).filter(|&i| names_collection(reads[i], x)).collect();
        let writers: Vec<usize> = (0..n).filter(|&i| names_collection(writes[i], x)).collect();
        for &rd in &readers {
            for &wr in &writers {
                if rd != wr && !edges.path(wr, rd) {
                    return Err(GraphError::CollectionReadBeforeWritten {
                        name: x.to_string(),
                        reader: name(rd),
                        writer: name(wr),
                    });
                }
            }
        }
    }
    for pl in plugins {
        let Some((render_reads, render_writes)) = &pl.render else {
            continue;
        };
        for i in 0..n {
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

    // Kahn, smallest (stage, config index, hook index) first.
    let mut indegree: Vec<usize> = (0..n)
        .map(|v| (0..n).filter(|&u| edges.reach[u][v]).count())
        .collect();
    let key = |i: usize| (decl(i).stage, refs[i].plugin, refs[i].hook, i);
    let mut ready: BTreeSet<_> = (0..n).filter(|&i| indegree[i] == 0).map(key).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(first) = ready.pop_first() {
        let u = first.3;
        order.push(refs[u]);
        for v in 0..n {
            if edges.reach[u][v] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    ready.insert(key(v));
                }
            }
        }
    }

    Ok(BuildGraph {
        order,
        plugins: plugins.to_vec(),
        offsets,
        reach: edges.reach,
        direct: edges.direct,
        warnings,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use lsdocs_protocol::{Data, HookDecl, Scope, Stage};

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
    fn h(id: &str, scope: Scope, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        HookDecl {
            id: id.into(),
            scope,
            stage,
            reads: reads.to_vec(),
            writes: writes.to_vec(),
            before: vec![],
            after: vec![],
        }
    }
    fn doc(id: &str, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        h(id, Scope::Document, stage, reads, writes)
    }
    fn all_nodes(id: &str) -> HookDecl {
        doc(id, Stage::Layout, &[n("*")], &[n("*")])
    }
    fn p(name: &str, hooks: Vec<HookDecl>) -> PluginHooks {
        PluginHooks {
            name: name.into(),
            config_name: name.into(),
            hooks,
            render: None,
        }
    }
    fn r(plugin: usize, hook: usize) -> HookRef {
        HookRef { plugin, hook }
    }

    #[test]
    fn stage_orders_related_hooks() {
        let g = build_graph(&[
            p("a", vec![doc("dec", Stage::Layout, &[], &[n("section")])]),
            p("b", vec![doc("st", Stage::Draft, &[], &[n("section")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
        assert_eq!(g.order, vec![r(1, 0), r(0, 0)]);
    }

    #[test]
    fn stage_orders_unrelated_hooks() {
        let g = build_graph(&[
            p("a", vec![doc("lay", Stage::Layout, &[], &[m("x")])]),
            p("b", vec![doc("dr", Stage::Draft, &[], &[m("y")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn audit_after_index() {
        let g = build_graph(&[p(
            "a",
            vec![
                h("au", Scope::Project, Stage::Audit, &[], &[]),
                h("ix", Scope::Project, Stage::Index, &[], &[]),
            ],
        )])
        .unwrap();
        assert!(g.precedes(r(0, 1), r(0, 0)));
    }

    #[test]
    fn audit_must_be_project_scope() {
        let err = build_graph(&[p("a", vec![doc("x", Stage::Audit, &[], &[])])])
            .err()
            .unwrap();
        assert_eq!(
            err.to_string(),
            "hook a/x runs in the audit stage, so its scope must be project"
        );
    }

    #[test]
    fn unrelated_hooks_are_unordered() {
        let g = build_graph(&[
            p("toc", vec![doc("toc", Stage::Layout, &[], &[m("toc")])]),
            p(
                "hl",
                vec![doc("hl", Stage::Layout, &[n("code")], &[n("code")])],
            ),
        ])
        .unwrap();
        assert!(!g.precedes(r(0, 0), r(1, 0)));
        assert!(!g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn writer_before_reader_within_a_stage() {
        let g = build_graph(&[
            p("a", vec![doc("rd", Stage::Layout, &[m("toc")], &[])]),
            p("b", vec![doc("wr", Stage::Layout, &[], &[m("toc")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn mutual_writers_fall_back_to_config_order() {
        let both = [n("section")];
        let g = build_graph(&[
            p("a", vec![doc("x", Stage::Edit, &both, &both)]),
            p("b", vec![doc("y", Stage::Edit, &both, &both)]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn before_after_overrides_data_flow() {
        let mut reader = doc("rd", Stage::Layout, &[m("toc")], &[]);
        reader.before = vec!["w/x".into()];
        let g = build_graph(&[
            p("a", vec![reader]),
            p("w", vec![doc("x", Stage::Layout, &[], &[m("toc")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn before_against_stage_is_an_error() {
        let mut late = doc("late", Stage::Layout, &[], &[]);
        late.before = vec!["b/early".into()];
        let err = build_graph(&[
            p("a", vec![late]),
            p("b", vec![doc("early", Stage::Draft, &[], &[])]),
        ])
        .err()
        .unwrap();
        assert!(matches!(err, GraphError::BeforeAfterAgainstStage { .. }));
        assert!(err.to_string().contains("a/late"));
        assert!(err.to_string().contains("b/early"));
    }

    #[test]
    fn before_after_cycle_is_an_error() {
        let mut x = doc("x", Stage::Layout, &[], &[]);
        x.before = vec!["b/y".into()];
        let mut y = doc("y", Stage::Layout, &[], &[]);
        y.before = vec!["a/x".into()];
        let err = build_graph(&[p("a", vec![x]), p("b", vec![y])])
            .err()
            .unwrap();
        match err {
            GraphError::BeforeAfterCycle { hooks } => {
                assert!(hooks.contains(&"a/x".to_string()));
                assert!(hooks.contains(&"b/y".to_string()));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn collection_read_before_written_is_an_error() {
        let reader = h("rd", Scope::Project, Stage::Draft, &[e("e")], &[]);
        let writer = h("wr", Scope::Project, Stage::Layout, &[], &[e("e")]);
        let err = build_graph(&[p("a", vec![reader]), p("b", vec![writer])])
            .err()
            .unwrap();
        match err {
            GraphError::CollectionReadBeforeWritten {
                name,
                reader,
                writer,
            } => {
                assert_eq!(name, "e");
                assert_eq!(reader, "a/rd");
                assert_eq!(writer, "b/wr");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn render_lists_only_the_closest_predecessors() {
        let g = build_graph(&[
            p("a", vec![all_nodes("x")]),
            p("b", vec![all_nodes("y")]),
            p("c", vec![all_nodes("z")]),
        ])
        .unwrap();
        assert_eq!(
            g.render(),
            "1. layout document a/x\n2. layout document b/y\n  after: a/x\n\
             3. layout document c/z\n  after: b/y\n"
        );
    }

    #[test]
    fn missing_reference_is_ignored() {
        let mut x = doc("x", Stage::Layout, &[], &[]);
        x.after = vec!["absent/*".into()];
        assert!(build_graph(&[p("a", vec![x])]).is_ok());
    }

    #[test]
    fn unknown_hook_of_a_configured_plugin_warns() {
        let mut x = doc("x", Stage::Layout, &[], &[]);
        x.after = vec!["b/gone".into(), "b/*".into(), "absent/y".into()];
        let y = doc("y", Stage::Layout, &[], &[]);
        let g = build_graph(&[p("a", vec![x]), p("b", vec![y])]).unwrap();
        assert_eq!(g.warnings.len(), 1, "{:?}", g.warnings);
        assert!(g.warnings[0].contains("a/x") && g.warnings[0].contains("b/gone"));
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn bad_reference_is_an_error() {
        let mut x = doc("x", Stage::Layout, &[], &[]);
        x.after = vec!["nope".into()];
        let err = build_graph(&[p("a", vec![x])]).err().unwrap();
        assert!(matches!(err, GraphError::BadReference { .. }));
    }

    #[test]
    fn reference_matches_every_instance() {
        let mut x = doc("x", Stage::Layout, &[], &[]);
        x.after = vec!["toc/*".into()];
        let toc = || doc("t", Stage::Layout, &[], &[m("toc")]);
        let g = build_graph(&[
            p("toc", vec![toc()]),
            p("other", vec![x]),
            p("toc", vec![toc()]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
        assert!(g.precedes(r(2, 0), r(1, 0)));
    }

    #[test]
    fn order_is_deterministic() {
        let ps = vec![
            p(
                "a",
                vec![all_nodes("x"), doc("y", Stage::Edit, &[], &[m("k")])],
            ),
            p("b", vec![doc("z", Stage::Draft, &[m("k")], &[])]),
            p("c", vec![doc("w", Stage::Layout, &[n("q")], &[n("q")])]),
        ];
        let first = build_graph(&ps).unwrap().order;
        for _ in 0..20 {
            assert_eq!(build_graph(&ps).unwrap().order, first);
        }
    }

    #[test]
    fn index_hooks_must_be_project_scope() {
        let err = build_graph(&[p("a", vec![doc("x", Stage::Index, &[], &[])])])
            .err()
            .unwrap();
        assert!(matches!(err, GraphError::PostRenderScope { .. }));
    }

    #[test]
    fn nav_example() {
        let nav = p(
            "nav",
            vec![
                doc(
                    "entries",
                    Stage::Layout,
                    &[n("section"), m("title")],
                    &[e("nav-entries")],
                ),
                h(
                    "tree",
                    Scope::Project,
                    Stage::Layout,
                    &[e("nav-entries")],
                    &[e("nav-tree")],
                ),
                doc("apply", Stage::Layout, &[e("nav-tree")], &[m("nav")]),
            ],
        );
        let hl = p(
            "hl",
            vec![doc("hl", Stage::Layout, &[n("code")], &[n("code")])],
        );
        let g = build_graph(&[nav, hl]).unwrap();
        assert!(g.precedes(r(0, 0), r(0, 1)));
        assert!(g.precedes(r(0, 1), r(0, 2)));
        for i in 0..3 {
            assert!(!g.precedes(r(0, i), r(1, 0)));
            assert!(!g.precedes(r(1, 0), r(0, i)));
        }
        for i in 0..g.order.len() {
            for j in (i + 1)..g.order.len() {
                assert!(!g.precedes(g.order[j], g.order[i]));
            }
        }
        assert_eq!(g.label(r(0, 1)), "nav/tree");
        assert!(g.render().contains("nav/tree"));
    }

    #[test]
    fn collection_flows_are_ordered_before_other_flows() {
        let x = doc("x", Stage::Layout, &[m("r")], &[m("x")]);
        let rd = doc("r", Stage::Layout, &[e("e")], &[m("r")]);
        let w = doc("w", Stage::Layout, &[m("x")], &[e("e")]);
        let g = build_graph(&[p("a", vec![x]), p("b", vec![rd]), p("c", vec![w])]).unwrap();
        assert!(g.precedes(r(2, 0), r(1, 0)));
    }

    #[test]
    fn empty_reference_parts_are_errors() {
        for bad in ["/x", "toc/"] {
            let mut x = doc("x", Stage::Layout, &[], &[]);
            x.after = vec![bad.into()];
            let err = build_graph(&[p("a", vec![x])]).err().unwrap();
            assert!(matches!(err, GraphError::BadReference { .. }), "{bad}");
        }
    }

    #[test]
    fn star_relates_to_every_node_writer() {
        let g = build_graph(&[
            p("a", vec![doc("all", Stage::Layout, &[], &[n("*")])]),
            p("b", vec![doc("py", Stage::Layout, &[ro("py:func")], &[])]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn role_pattern_relates_to_named_role() {
        let g = build_graph(&[
            p("a", vec![doc("py", Stage::Layout, &[ro("py:*")], &[])]),
            p("b", vec![doc("func", Stage::Layout, &[], &[ro("py:func")])]),
            p("c", vec![doc("cpp", Stage::Layout, &[], &[ro("cpp:x")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
        assert!(!g.precedes(r(2, 0), r(0, 0)) && !g.precedes(r(0, 0), r(2, 0)));
        // A directive item is not a role item.
        let g = build_graph(&[
            p("a", vec![doc("x", Stage::Layout, &[d("note")], &[])]),
            p("b", vec![doc("y", Stage::Layout, &[], &[ro("note")])]),
        ])
        .unwrap();
        assert!(!g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn collection_writer_before_reader() {
        let g = build_graph(&[
            p(
                "rd",
                vec![h("rd", Scope::Project, Stage::Layout, &[e("c")], &[])],
            ),
            p("w1", vec![doc("w", Stage::Layout, &[], &[e("c")])]),
            p(
                "w2",
                vec![h("w", Scope::Project, Stage::Layout, &[], &[e("c")])],
            ),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
        assert!(g.precedes(r(2, 0), r(0, 0)));
    }

    #[test]
    fn render_reading_a_post_render_collection_is_an_error() {
        let mut renderer = p("html", vec![]);
        renderer.render = Some((vec![e("c")], vec![]));
        let writer = p(
            "late",
            vec![h("w", Scope::Project, Stage::Index, &[], &[e("c")])],
        );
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
            matches!(err, GraphError::CollectionReadBeforeWritten { .. }),
            "{err}"
        );
        let reader = p(
            "rd",
            vec![h("r", Scope::Project, Stage::Index, &[e("c")], &[])],
        );
        build_graph(&[renderer, reader]).unwrap();
    }
}
