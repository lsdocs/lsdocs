//! Planning collections: who reads and writes each one, with which shape.
//!
//! [`plan_collections`] checks at startup that every writer's shape
//! provides every reader's (see "Shapes" in the wire spec), that no hook
//! misuses the host's collections, and warns of collections nobody reads.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use lsdocs_protocol::shape::{self, Mismatch};
use lsdocs_protocol::{Data, FILES, PAGES, Shape, Stage, files_shape, pages_shape};

use crate::graph::{HookRef, PluginHooks, post_render, renderer};

/// A hook, or a plugin's renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HookOrRender {
    /// A hook.
    Hook(HookRef),
    /// The renderer of the plugin at this config index.
    Render(usize),
}

/// The readers and writers of one collection, each with its shape.
#[derive(Debug, Clone, Default)]
pub struct CollectionInfo {
    /// Who reads it, in config order.
    pub readers: Vec<(HookOrRender, Shape)>,
    /// Who writes it, in config order.
    pub writers: Vec<(HookOrRender, Shape)>,
}

/// Every collection a configured plugin reads or writes in the builds of a
/// format.
#[derive(Debug, Clone, Default)]
pub struct CollectionPlan {
    /// By name. The host's `pages` and `files` appear only if a plugin
    /// names them; the host's own side is not listed.
    pub collections: BTreeMap<String, CollectionInfo>,
    /// Warnings for the log: collections with writers and no reader in any
    /// format.
    pub warnings: Vec<String>,
    /// The collections that a hook or a renderer of any format reads.
    read: BTreeSet<String>,
}

impl CollectionPlan {
    /// Whether anyone reads `name` (`files` always counts as read).
    pub fn is_read(&self, name: &str) -> bool {
        name == FILES
            || self
                .collections
                .get(name)
                .is_some_and(|c| !c.readers.is_empty())
    }

    /// The shape `who` declared for writing `name`, if it did.
    pub fn writer_shape(&self, name: &str, who: HookOrRender) -> Option<&Shape> {
        let info = self.collections.get(name)?;
        info.writers.iter().find(|(w, _)| *w == who).map(|(_, s)| s)
    }
}

/// Why the collections cannot be planned. Every one is a startup error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionError {
    /// A writer's shape does not provide a reader's.
    Mismatch {
        /// The collection.
        name: String,
        /// The writing hook or renderer.
        writer: String,
        /// The reading hook or renderer.
        reader: String,
        /// Where and why.
        mismatch: Mismatch,
    },
    /// A hook or renderer writes `pages`, reads it outside `index` and
    /// `audit`, or reads `files` outside `index`.
    Reserved {
        /// The collection.
        name: String,
        /// The hook or renderer.
        hook: String,
    },
}

impl fmt::Display for CollectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mismatch {
                name,
                writer,
                reader,
                mismatch,
            } => write!(
                f,
                "{writer} writes collection `{name}` in a shape that does not provide what \
                 {reader} reads: {mismatch}"
            ),
            Self::Reserved { name, hook } if name == PAGES => write!(
                f,
                "{hook} uses collection `{PAGES}` wrongly: the host writes it after render, \
                 and only index and audit hooks read it"
            ),
            Self::Reserved { name, hook } => write!(
                f,
                "{hook} reads collection `{name}`, which only index hooks and the host read"
            ),
        }
    }
}

impl std::error::Error for CollectionError {}

/// `"<config name>/<hook id>"` or `"<config name>/render"`.
pub fn label(plugins: &[PluginHooks], who: HookOrRender) -> String {
    match who {
        HookOrRender::Hook(h) => format!(
            "{}/{}",
            plugins[h.plugin].config_name, plugins[h.plugin].hooks[h.hook].id
        ),
        HookOrRender::Render(p) => format!("{}/render", plugins[p].config_name),
    }
}

/// Plans the collections of every configured plugin (in config order) in
/// the builds of `format`.
///
/// # Errors
///
/// [`CollectionError`] for a shape mismatch or a misuse of `pages` or
/// `files`.
pub fn plan_collections(
    plugins: &[PluginHooks],
    format: &str,
) -> Result<CollectionPlan, CollectionError> {
    let mut plan = CollectionPlan {
        read: read_in_some_format(plugins),
        ..CollectionPlan::default()
    };
    let mut add = |name: &str, who: HookOrRender, shape: &Shape, writes: bool| {
        let info = plan.collections.entry(name.to_owned()).or_default();
        let list = if writes {
            &mut info.writers
        } else {
            &mut info.readers
        };
        list.push((who, shape.clone()));
    };
    for (pi, pl) in plugins.iter().enumerate() {
        let hooks = pl.hooks.iter().enumerate();
        for (hi, decl) in hooks.filter(|(_, decl)| decl.runs_for(format)) {
            let who = HookOrRender::Hook(HookRef {
                plugin: pi,
                hook: hi,
            });
            for (list, writes) in [(&decl.reads, false), (&decl.writes, true)] {
                for item in list {
                    if let Data::Collection(c) = item {
                        let misuse = if c.name == PAGES {
                            writes || !post_render(decl.stage)
                        } else {
                            c.name == FILES && !writes && decl.stage != Stage::Index
                        };
                        if misuse {
                            return Err(CollectionError::Reserved {
                                name: c.name.clone(),
                                hook: label(plugins, who),
                            });
                        }
                        add(&c.name, who, &c.shape, writes);
                    }
                }
            }
        }
        if let Some((reads, writes)) = &pl.render
            && renderer(plugins, format) == Some(pi)
        {
            let who = HookOrRender::Render(pi);
            for (list, is_write) in [(reads, false), (writes, true)] {
                for item in list {
                    if let Data::Collection(c) = item {
                        if c.name == PAGES || (c.name == FILES && !is_write) {
                            return Err(CollectionError::Reserved {
                                name: c.name.clone(),
                                hook: label(plugins, who),
                            });
                        }
                        add(&c.name, who, &c.shape, is_write);
                    }
                }
            }
        }
    }

    for (name, info) in &plan.collections {
        let host_writer = (name == PAGES).then(pages_shape);
        let host_reader = (name == FILES).then(files_shape);
        let writers = info
            .writers
            .iter()
            .map(|(w, s)| (label(plugins, *w), s))
            .chain(host_writer.as_ref().map(|s| ("the host".to_owned(), s)));
        for (writer, w_shape) in writers {
            let readers = info
                .readers
                .iter()
                .map(|(r, s)| (label(plugins, *r), s))
                .chain(host_reader.as_ref().map(|s| ("the host".to_owned(), s)));
            for (reader, r_shape) in readers {
                if let Err(mismatch) = shape::provides(w_shape, r_shape) {
                    return Err(CollectionError::Mismatch {
                        name: name.clone(),
                        writer,
                        reader,
                        mismatch,
                    });
                }
            }
        }
        if name != FILES && info.readers.is_empty() && !plan.read.contains(name) {
            let mut plugins_writing: Vec<&str> = info
                .writers
                .iter()
                .map(|(w, _)| match w {
                    HookOrRender::Hook(h) => plugins[h.plugin].config_name.as_str(),
                    HookOrRender::Render(p) => plugins[*p].config_name.as_str(),
                })
                .collect();
            plugins_writing.dedup();
            plan.warnings.push(format!(
                "{} writes `{name}`, which no configured plugin reads; its entries are dropped",
                plugins_writing.join(", ")
            ));
        }
    }
    Ok(plan)
}

/// The collections that a hook or a renderer of any format reads.
fn read_in_some_format(plugins: &[PluginHooks]) -> BTreeSet<String> {
    let hooks = plugins.iter().flat_map(|p| &p.hooks).map(|h| &h.reads);
    let renderers = plugins.iter().filter_map(|p| Some(&p.render.as_ref()?.0));
    hooks
        .chain(renderers)
        .flatten()
        .filter_map(|d| match d {
            Data::Collection(c) => Some(c.name.clone()),
            _ => None,
        })
        .collect()
}

/// The collections plugin `plugin` (a config index) writes that no
/// configured plugin reads, for its `initialized` notification. `plans` has
/// one for each format of the session. A collection read in a format that
/// is not among them is not unread: a result made now may be used there.
pub fn unread_for(plans: &[&CollectionPlan], plugin: usize) -> Vec<String> {
    let mut unread: Vec<String> = plans
        .iter()
        .flat_map(|plan| &plan.collections)
        .filter(|(name, info)| {
            name.as_str() != FILES
                && !plans.iter().any(|plan| plan.read.contains(*name))
                && info.writers.iter().any(|(w, _)| match w {
                    HookOrRender::Hook(h) => h.plugin == plugin,
                    HookOrRender::Render(p) => *p == plugin,
                })
        })
        .map(|(name, _)| name.clone())
        .collect();
    unread.sort();
    unread.dedup();
    unread
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use lsdocs_protocol::{
        CollectionItem, CompoundShape, Field, HookDecl, NamedShape, Scope, Stage,
    };

    use super::*;

    fn record(fields: &[&str]) -> Shape {
        Shape::Compound(CompoundShape::Record(
            fields
                .iter()
                .map(|&f| {
                    (
                        f.to_owned(),
                        Field::Required(Shape::Named(NamedShape::String)),
                    )
                })
                .collect(),
        ))
    }

    fn c(name: &str, shape: Shape) -> Data {
        Data::Collection(CollectionItem {
            name: name.into(),
            shape,
        })
    }

    fn hook(id: &str, stage: Stage, reads: Vec<Data>, writes: Vec<Data>) -> HookDecl {
        HookDecl {
            id: id.into(),
            scope: Scope::Project,
            stage,
            reads,
            writes,
            priority: lsdocs_protocol::DEFAULT_PRIORITY,
            formats: Vec::new(),
        }
    }

    fn plan_collections(plugins: &[PluginHooks]) -> Result<CollectionPlan, CollectionError> {
        super::plan_collections(plugins, "html")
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

    #[test]
    fn mismatch_names_both_plugins_and_the_field() {
        let w = hook("w", Stage::Layout, vec![], vec![c("a", record(&["path"]))]);
        let mut html = p("html", vec![]);
        html.render = Some((vec![c("a", record(&["path", "kind"]))], vec![]));
        let err = plan_collections(&[p("icons", vec![w]), html]).unwrap_err();
        let CollectionError::Mismatch {
            writer,
            reader,
            mismatch,
            ..
        } = &err
        else {
            unreachable!("{err}")
        };
        assert_eq!(
            (writer.as_str(), reader.as_str()),
            ("icons/w", "html/render")
        );
        assert_eq!(mismatch.path, "record.kind");
    }

    #[test]
    fn unread_collection_warns_once() {
        let w = |id| {
            hook(
                id,
                Stage::Layout,
                vec![],
                vec![c("html-assets", record(&["path"]))],
            )
        };
        let plan = plan_collections(&[p("icons", vec![w("a"), w("b")])]).unwrap();
        assert_eq!(
            plan.warnings,
            [
                "icons writes `html-assets`, which no configured plugin reads; its entries are dropped"
            ]
        );
        assert_eq!(unread_for(&[&plan], 0), ["html-assets"]);
    }

    /// `decl`, for `format` alone.
    fn only(format: &str, decl: HookDecl) -> HookDecl {
        HookDecl {
            formats: vec![format.into()],
            ..decl
        }
    }

    #[test]
    fn their_collections_are_not_unread() {
        let shape = || record(&["path"]);
        let write = hook("w", Stage::Layout, vec![], vec![c("icons", shape())]);
        let read = only(
            "html",
            hook("r", Stage::Index, vec![c("icons", shape())], vec![]),
        );
        let plugins = [p("icons", vec![write]), p("css", vec![read])];
        let pdf = super::plan_collections(&plugins, "pdf").unwrap();
        assert!(pdf.warnings.is_empty(), "{:?}", pdf.warnings);
        assert!(!pdf.is_read("icons"));
    }

    #[test]
    fn unread_does_not_depend_on_the_formats_built() {
        let shape = || record(&["path"]);
        let write = |id, name| hook(id, Stage::Layout, vec![], vec![c(name, shape())]);
        let read = only(
            "html",
            hook("r", Stage::Index, vec![c("a", shape())], vec![]),
        );
        let plugins = [
            p("x", vec![write("a", "a"), only("pdf", write("b", "b"))]),
            p("y", vec![read]),
        ];
        let plan = |format| super::plan_collections(&plugins, format).unwrap();
        let (html, pdf) = (plan("html"), plan("pdf"));
        assert_eq!(unread_for(&[&html], 0), [""; 0]);
        // `a` is read in HTML: what is made of it may be used there later.
        assert_eq!(unread_for(&[&pdf], 0), ["b"]);
        assert_eq!(unread_for(&[&html, &pdf], 0), ["b"]);
        assert_eq!(unread_for(&[&html, &pdf], 1), [""; 0]);
    }

    /// Only the renderer of the format counts.
    #[test]
    fn other_renderers_read_nothing() {
        let w = hook("w", Stage::Layout, vec![], vec![c("a", record(&["path"]))]);
        let renders = |name: &str, format: &str, field: &str| PluginHooks {
            render: Some((vec![c("a", record(&[field]))], vec![])),
            formats: vec![format.into()],
            ..p(name, vec![])
        };
        let plugins = [
            p("w", vec![w]),
            renders("one", "html", "path"),
            renders("two", "html", "other"),
            renders("three", "pdf", "other"),
        ];
        let html = super::plan_collections(&plugins, "html").unwrap();
        assert_eq!(html.collections["a"].readers.len(), 1);
        super::plan_collections(&plugins, "pdf").unwrap_err();
    }

    #[test]
    fn files_is_always_read() {
        let w = hook("w", Stage::Layout, vec![], vec![c(FILES, files_shape())]);
        let plan = plan_collections(&[p("icons", vec![w])]).unwrap();
        assert!(plan.warnings.is_empty());
        assert!(unread_for(&[&plan], 0).is_empty());
    }

    #[test]
    fn pages_is_reserved() {
        let any = Shape::Named(NamedShape::Any);
        let w = hook("w", Stage::Index, vec![], vec![c(PAGES, any.clone())]);
        let err = plan_collections(&[p("x", vec![w])]).unwrap_err();
        assert!(matches!(err, CollectionError::Reserved { .. }));
        let early = hook("r", Stage::Layout, vec![c(PAGES, any.clone())], vec![]);
        plan_collections(&[p("x", vec![early])]).unwrap_err();
        let files = |stage| hook("r", stage, vec![c(FILES, files_shape())], vec![]);
        plan_collections(&[p("x", vec![files(Stage::Index)])]).unwrap();
        for stage in [Stage::Layout, Stage::Audit] {
            let err = plan_collections(&[p("x", vec![files(stage)])]).unwrap_err();
            assert_eq!(
                err.to_string(),
                "x/r reads collection `files`, which only index hooks and the host read"
            );
        }
        let ok = hook("r", Stage::Index, vec![c(PAGES, pages_shape())], vec![]);
        plan_collections(&[p("x", vec![ok])]).unwrap();
        let audit = hook("r", Stage::Audit, vec![c(PAGES, pages_shape())], vec![]);
        plan_collections(&[p("x", vec![audit])]).unwrap();
    }
}
