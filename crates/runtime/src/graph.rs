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
    /// The plugin's own name (`plugin.name` in its `initialize` result).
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
    let mut sorted: Vec<usize> = (0..n).collect();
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

    let order = sorted.into_iter().map(|i| refs[i]).collect();
    Ok(BuildGraph {
        order,
        plugins: plugins.to_vec(),
        offsets,
        reach: edges.reach,
        direct: edges.direct,
    })
}
