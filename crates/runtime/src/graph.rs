//! The build graph: hooks ordered from their declared reads and writes.
//!
//! [`build_graph`] takes the hooks every configured plugin declared and
//! orders them by the rules in the wire spec (stage, `before` / `after`,
//! data flow, config order). The result is fixed at startup and does not
//! depend on timing.

use std::collections::BTreeSet;
use std::fmt;

use lsdocs_protocol::{Data, HookDecl, Scope, Stage};

/// The export of rendered pages the host provides to `assemble` hooks.
pub const PAGES: &str = "pages";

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
    /// A hook reads an export before a hook that writes it.
    ExportReadBeforeWritten {
        /// The export name.
        export: String,
        /// The reading hook.
        reader: String,
        /// The writing hook.
        writer: String,
    },
    /// A `before` / `after` entry is not `<plugin>/<id>` or `<plugin>/*`.
    BadReference {
        /// The hook that has the entry.
        hook: String,
        /// The entry.
        reference: String,
    },
    /// An `assemble` hook that is not `project` scope.
    ProjectAssembleScope {
        /// The hook.
        hook: String,
    },
    /// A hook writes the export `pages`, which the host provides, or reads
    /// it outside the `assemble` stage, where it does not exist yet.
    ReservedExport {
        /// The hook.
        hook: String,
        /// Whether the hook writes it (else it reads it too early).
        writes: bool,
    },
    /// An export written by a project hook and any other hook.
    ExportWriters {
        /// The export name.
        export: String,
        /// The writing hooks.
        hooks: Vec<String>,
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
            Self::ExportReadBeforeWritten {
                export,
                reader,
                writer,
            } => write!(
                f,
                "hook {reader} reads export {export} but runs before {writer}, which writes it"
            ),
            Self::BadReference { hook, reference } => write!(
                f,
                "hook {hook} has the reference {reference:?}; expected \"<plugin>/<id>\" or \"<plugin>/*\""
            ),
            Self::ProjectAssembleScope { hook } => write!(
                f,
                "hook {hook} runs in the assemble stage, so its scope must be project"
            ),
            Self::ReservedExport { hook, writes: true } => write!(
                f,
                "hook {hook} writes the export {PAGES}, which the host provides"
            ),
            Self::ReservedExport {
                hook,
                writes: false,
            } => write!(
                f,
                "hook {hook} reads the export {PAGES}, which only assemble hooks are given"
            ),
            Self::ExportWriters { export, hooks } => write!(
                f,
                "export {export} must have one project writer or only document writers; written by {}",
                hooks.join(", ")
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
        Stage::Structure => "structure",
        Stage::Resolve => "resolve",
        Stage::Decorate => "decorate",
        Stage::Assemble => "assemble",
    }
}

fn label(plugins: &[PluginHooks], h: HookRef) -> String {
    format!(
        "{}/{}",
        plugins[h.plugin].config_name, plugins[h.plugin].hooks[h.hook].id
    )
}

/// Whether the two lists share an item (`any` overlaps everything).
fn overlap(a: &[Data], b: &[Data]) -> bool {
    a.iter().any(|x| {
        b.iter()
            .any(|y| matches!(x, Data::Any(_)) || matches!(y, Data::Any(_)) || x == y)
    })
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
        if d.stage == Stage::Assemble && d.scope != Scope::Project {
            return Err(GraphError::ProjectAssembleScope { hook: name(i) });
        }
        let is_pages = |data: &Option<Vec<Data>>| {
            data.iter()
                .flatten()
                .any(|x| matches!(x, Data::Export(e) if e == PAGES))
        };
        if is_pages(&d.writes) {
            return Err(GraphError::ReservedExport {
                hook: name(i),
                writes: true,
            });
        }
        if d.stage != Stage::Assemble && is_pages(&d.reads) {
            return Err(GraphError::ReservedExport {
                hook: name(i),
                writes: false,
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

    let reads: Vec<Vec<Data>> = (0..n).map(|i| decl(i).reads()).collect();
    let writes: Vec<Vec<Data>> = (0..n).map(|i| decl(i).writes()).collect();
    let flows = |w: usize, r: usize| overlap(&writes[w], &reads[r]);
    let related = |a: usize, b: usize| {
        flows(a, b) || flows(b, a) || overlap(&writes[a], &writes[b]) || named(a, b)
    };

    let mut edges = Edges::new(n);

    // 1. Stage order between related hooks.
    for a in 0..n {
        for b in (a + 1)..n {
            if decl(a).stage != decl(b).stage && related(a, b) {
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

    // 3. Data flow, where it goes one way only. Flows through an export go
    // first: a wrong export order is a startup error (step 5), while the
    // other flows are tolerated, so a cyclic mix of flows must not let a
    // metadata or node flow decide the order of an export's writer and
    // reader. Each pass visits pairs in (config, hook) order.
    let export_flows = |w: usize, r: usize| {
        writes[w].iter().any(|d| {
            matches!(d, Data::Export(x)
                if reads[r].iter().any(|y| matches!(y, Data::Export(z) if z == x)))
        })
    };
    for exports_only in [true, false] {
        for a in 0..n {
            for b in (a + 1)..n {
                if !related(a, b) || !edges.unordered(a, b) {
                    continue;
                }
                let (ab, ba) = (flows(a, b), flows(b, a));
                if exports_only
                    && !((ab && !ba && export_flows(a, b)) || (ba && !ab && export_flows(b, a)))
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

    // 5 and 6. Exports.
    let mut exports: BTreeSet<&str> = BTreeSet::new();
    for i in 0..n {
        for d in reads[i].iter().chain(&writes[i]) {
            if let Data::Export(x) = d {
                exports.insert(x);
            }
        }
    }
    let names_export =
        |list: &[Data], x: &str| list.iter().any(|d| matches!(d, Data::Export(y) if y == x));
    for &x in &exports {
        let readers: Vec<usize> = (0..n).filter(|&i| names_export(&reads[i], x)).collect();
        let writers: Vec<usize> = (0..n).filter(|&i| names_export(&writes[i], x)).collect();
        for &rd in &readers {
            for &wr in &writers {
                if rd != wr && !edges.path(wr, rd) {
                    return Err(GraphError::ExportReadBeforeWritten {
                        export: x.to_string(),
                        reader: name(rd),
                        writer: name(wr),
                    });
                }
            }
        }
    }
    for &x in &exports {
        let writers: Vec<usize> = (0..n).filter(|&i| names_export(&writes[i], x)).collect();
        if writers.len() > 1 && writers.iter().any(|&w| decl(w).scope == Scope::Project) {
            return Err(GraphError::ExportWriters {
                export: x.to_string(),
                hooks: writers.into_iter().map(name).collect(),
            });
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
        Data::Export(k.into())
    }
    fn h(id: &str, scope: Scope, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        HookDecl {
            id: id.into(),
            scope,
            stage,
            reads: Some(reads.to_vec()),
            writes: Some(writes.to_vec()),
            before: vec![],
            after: vec![],
        }
    }
    fn doc(id: &str, stage: Stage, reads: &[Data], writes: &[Data]) -> HookDecl {
        h(id, Scope::Document, stage, reads, writes)
    }
    fn undeclared(id: &str) -> HookDecl {
        HookDecl {
            reads: None,
            writes: None,
            ..doc(id, Stage::Decorate, &[], &[])
        }
    }
    fn p(name: &str, hooks: Vec<HookDecl>) -> PluginHooks {
        PluginHooks {
            name: name.into(),
            config_name: name.into(),
            hooks,
        }
    }
    fn r(plugin: usize, hook: usize) -> HookRef {
        HookRef { plugin, hook }
    }

    #[test]
    fn stage_orders_related_hooks() {
        let g = build_graph(&[
            p("a", vec![doc("dec", Stage::Decorate, &[], &[n("section")])]),
            p("b", vec![doc("st", Stage::Structure, &[], &[n("section")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
        assert_eq!(g.order, vec![r(1, 0), r(0, 0)]);
    }

    #[test]
    fn unrelated_hooks_are_unordered() {
        let g = build_graph(&[
            p("toc", vec![doc("toc", Stage::Decorate, &[], &[m("toc")])]),
            p(
                "hl",
                vec![doc("hl", Stage::Decorate, &[n("code")], &[n("code")])],
            ),
        ])
        .unwrap();
        assert!(!g.precedes(r(0, 0), r(1, 0)));
        assert!(!g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn writer_before_reader_within_a_stage() {
        let g = build_graph(&[
            p("a", vec![doc("rd", Stage::Decorate, &[m("toc")], &[])]),
            p("b", vec![doc("wr", Stage::Decorate, &[], &[m("toc")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn mutual_writers_fall_back_to_config_order() {
        let both = [n("section")];
        let g = build_graph(&[
            p("a", vec![doc("x", Stage::Resolve, &both, &both)]),
            p("b", vec![doc("y", Stage::Resolve, &both, &both)]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn before_after_overrides_data_flow() {
        let mut reader = doc("rd", Stage::Decorate, &[m("toc")], &[]);
        reader.before = vec!["w/x".into()];
        let g = build_graph(&[
            p("a", vec![reader]),
            p("w", vec![doc("x", Stage::Decorate, &[], &[m("toc")])]),
        ])
        .unwrap();
        assert!(g.precedes(r(0, 0), r(1, 0)));
    }

    #[test]
    fn before_against_stage_is_an_error() {
        let mut late = doc("late", Stage::Decorate, &[], &[]);
        late.before = vec!["b/early".into()];
        let err = build_graph(&[
            p("a", vec![late]),
            p("b", vec![doc("early", Stage::Structure, &[], &[])]),
        ])
        .err()
        .unwrap();
        assert!(matches!(err, GraphError::BeforeAfterAgainstStage { .. }));
        assert!(err.to_string().contains("a/late"));
        assert!(err.to_string().contains("b/early"));
    }

    #[test]
    fn before_after_cycle_is_an_error() {
        let mut x = doc("x", Stage::Decorate, &[], &[]);
        x.before = vec!["b/y".into()];
        let mut y = doc("y", Stage::Decorate, &[], &[]);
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
    fn export_read_before_written_is_an_error() {
        let reader = h("rd", Scope::Project, Stage::Structure, &[e("e")], &[]);
        let writer = h("wr", Scope::Project, Stage::Decorate, &[], &[e("e")]);
        let err = build_graph(&[p("a", vec![reader]), p("b", vec![writer])])
            .err()
            .unwrap();
        match err {
            GraphError::ExportReadBeforeWritten {
                export,
                reader,
                writer,
            } => {
                assert_eq!(export, "e");
                assert_eq!(reader, "a/rd");
                assert_eq!(writer, "b/wr");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pages_is_reserved() {
        let writer = h("wr", Scope::Project, Stage::Decorate, &[], &[e(PAGES)]);
        let err = build_graph(&[p("a", vec![writer])]).err().unwrap();
        assert_eq!(
            err,
            GraphError::ReservedExport {
                hook: "a/wr".into(),
                writes: true
            }
        );
        let early = doc("rd", Stage::Decorate, &[e(PAGES)], &[]);
        let err = build_graph(&[p("a", vec![early])]).err().unwrap();
        assert_eq!(
            err,
            GraphError::ReservedExport {
                hook: "a/rd".into(),
                writes: false
            }
        );
        assert!(err.to_string().contains("only assemble hooks"));
        let assemble = h("files", Scope::Project, Stage::Assemble, &[e(PAGES)], &[]);
        assert!(build_graph(&[p("a", vec![assemble])]).is_ok());
    }

    #[test]
    fn render_lists_only_the_closest_predecessors() {
        let g = build_graph(&[
            p("a", vec![undeclared("x")]),
            p("b", vec![undeclared("y")]),
            p("c", vec![undeclared("z")]),
        ])
        .unwrap();
        assert_eq!(
            g.render(),
            "1. decorate document a/x\n2. decorate document b/y\n  after: a/x\n\
             3. decorate document c/z\n  after: b/y\n"
        );
    }

    #[test]
    fn undeclared_hooks_run_in_config_order() {
        let g = build_graph(&[
            p("a", vec![undeclared("x")]),
            p("b", vec![undeclared("y")]),
            p("c", vec![undeclared("z")]),
        ])
        .unwrap();
        assert_eq!(g.order, vec![r(0, 0), r(1, 0), r(2, 0)]);
        assert!(g.precedes(r(0, 0), r(1, 0)));
        assert!(g.precedes(r(1, 0), r(2, 0)));
        assert!(g.precedes(r(0, 0), r(2, 0)));
    }

    #[test]
    fn missing_reference_is_ignored() {
        let mut x = doc("x", Stage::Decorate, &[], &[]);
        x.after = vec!["absent/*".into()];
        assert!(build_graph(&[p("a", vec![x])]).is_ok());
    }

    #[test]
    fn unknown_hook_of_a_configured_plugin_warns() {
        let mut x = doc("x", Stage::Decorate, &[], &[]);
        x.after = vec!["b/gone".into(), "b/*".into(), "absent/y".into()];
        let y = doc("y", Stage::Decorate, &[], &[]);
        let g = build_graph(&[p("a", vec![x]), p("b", vec![y])]).unwrap();
        assert_eq!(g.warnings.len(), 1, "{:?}", g.warnings);
        assert!(g.warnings[0].contains("a/x") && g.warnings[0].contains("b/gone"));
        assert!(g.precedes(r(1, 0), r(0, 0)));
    }

    #[test]
    fn bad_reference_is_an_error() {
        let mut x = doc("x", Stage::Decorate, &[], &[]);
        x.after = vec!["nope".into()];
        let err = build_graph(&[p("a", vec![x])]).err().unwrap();
        assert!(matches!(err, GraphError::BadReference { .. }));
    }

    #[test]
    fn reference_matches_every_instance() {
        let mut x = doc("x", Stage::Decorate, &[], &[]);
        x.after = vec!["toc/*".into()];
        let toc = || doc("t", Stage::Decorate, &[], &[m("toc")]);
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
                vec![undeclared("x"), doc("y", Stage::Resolve, &[], &[m("k")])],
            ),
            p("b", vec![doc("z", Stage::Structure, &[m("k")], &[])]),
            p("c", vec![doc("w", Stage::Decorate, &[n("q")], &[n("q")])]),
        ];
        let first = build_graph(&ps).unwrap().order;
        for _ in 0..20 {
            assert_eq!(build_graph(&ps).unwrap().order, first);
        }
    }

    #[test]
    fn mixed_export_writers_are_an_error() {
        let d = doc("d", Stage::Decorate, &[], &[e("e")]);
        let pr = h("p", Scope::Project, Stage::Decorate, &[], &[e("e")]);
        let err = build_graph(&[p("a", vec![d]), p("b", vec![pr])])
            .err()
            .unwrap();
        assert!(matches!(err, GraphError::ExportWriters { .. }));
    }

    #[test]
    fn assemble_hooks_must_be_project_scope() {
        let err = build_graph(&[p("a", vec![doc("x", Stage::Assemble, &[], &[])])])
            .err()
            .unwrap();
        assert!(matches!(err, GraphError::ProjectAssembleScope { .. }));
    }

    #[test]
    fn nav_example() {
        let nav = p(
            "nav",
            vec![
                doc(
                    "entries",
                    Stage::Decorate,
                    &[n("section"), m("title")],
                    &[e("nav-entries")],
                ),
                h(
                    "tree",
                    Scope::Project,
                    Stage::Decorate,
                    &[e("nav-entries")],
                    &[e("nav-tree")],
                ),
                doc("apply", Stage::Decorate, &[e("nav-tree")], &[m("nav")]),
            ],
        );
        let hl = p(
            "hl",
            vec![doc("hl", Stage::Decorate, &[n("code")], &[n("code")])],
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
    fn export_flows_are_ordered_before_other_flows() {
        let x = doc("x", Stage::Decorate, &[m("r")], &[m("x")]);
        let rd = doc("r", Stage::Decorate, &[e("e")], &[m("r")]);
        let w = doc("w", Stage::Decorate, &[m("x")], &[e("e")]);
        let g = build_graph(&[p("a", vec![x]), p("b", vec![rd]), p("c", vec![w])]).unwrap();
        assert!(g.precedes(r(2, 0), r(1, 0)));
    }

    #[test]
    fn empty_reference_parts_are_errors() {
        for bad in ["/x", "toc/"] {
            let mut x = doc("x", Stage::Decorate, &[], &[]);
            x.after = vec![bad.into()];
            let err = build_graph(&[p("a", vec![x])]).err().unwrap();
            assert!(matches!(err, GraphError::BadReference { .. }), "{bad}");
        }
    }

    #[test]
    fn two_project_writers_are_an_error() {
        let w = |id| h(id, Scope::Project, Stage::Decorate, &[], &[e("e")]);
        let err = build_graph(&[p("a", vec![w("x")]), p("b", vec![w("y")])])
            .err()
            .unwrap();
        assert!(matches!(err, GraphError::ExportWriters { .. }));
    }
}
