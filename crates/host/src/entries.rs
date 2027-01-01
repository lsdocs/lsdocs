//! Collection entries: stamping what hooks and renderers write, checking
//! it against their declared shapes, and reducing it for each reader (see
//! "Collections" in the wire spec).

use std::path::Path;

use lsdocs_protocol::doctree::Value;
use lsdocs_protocol::shape::{self, CompoundShape, NamedShape, Shape};
use lsdocs_protocol::{Diagnostic, Entries, Entry, Severity};
use lsdocs_runtime::collections::{CollectionPlan, HookOrRender};

/// Who wrote some entries.
pub(crate) struct Writer<'a> {
    /// The hook or renderer.
    pub who: HookOrRender,
    /// Its label, for warnings (`plugin/hook`).
    pub label: &'a str,
    /// The plugin's own name (`from`).
    pub from: &'a str,
    /// The plugin's stash directory.
    pub stash: &'a Path,
    /// The document a document hook or render was called on.
    pub source: Option<&'a str>,
}

/// Stamps `entries` as `{from, source?, value}`, by collection, in result
/// order. An entry for a collection the writer did not declare, or that
/// does not fit its declared shape, is dropped with a warning; entries
/// for collections nobody reads are dropped silently. Stash paths in
/// `file` values become absolute.
pub(crate) fn stamp(
    plan: &CollectionPlan,
    writer: &Writer,
    entries: Entries,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(String, Entry)> {
    let mut out = Vec::new();
    for (name, values) in entries {
        let Some(shape) = plan.writer_shape(&name, writer.who) else {
            diagnostics.push(warning(
                writer,
                "undeclared-entry",
                format!("{} wrote to `{name}` without declaring it", writer.label),
            ));
            continue;
        };
        if !plan.is_read(&name) {
            continue;
        }
        for mut value in values {
            if let Err(mismatch) = shape::check(&value, shape) {
                diagnostics.push(warning(
                    writer,
                    "entry-shape",
                    format!(
                        "{} wrote an entry to `{name}` that does not fit its shape: {mismatch}",
                        writer.label
                    ),
                ));
                continue;
            }
            absolute_stash(&mut value, shape, writer.stash);
            out.push((
                name.clone(),
                Entry {
                    from: writer.from.to_owned(),
                    source: writer.source.map(str::to_owned),
                    value,
                },
            ));
        }
    }
    out
}

fn warning(writer: &Writer, code: &str, message: String) -> Diagnostic {
    Diagnostic {
        severity: Severity::Warning,
        message,
        source: writer.source.map(str::to_owned),
        code: Some(code.to_owned()),
        ..Diagnostic::default()
    }
}

/// Makes every `{"stash": p}` at a `file` position of `shape` absolute,
/// joined to `stash`, so readers in other plugins can open it.
fn absolute_stash(value: &mut Value, shape: &Shape, stash: &Path) {
    match (shape, value) {
        (Shape::Named(NamedShape::File), Value::Object(map)) => {
            if let Some(Value::String(path)) = map.get_mut("stash")
                && Path::new(path.as_str()).is_relative()
            {
                *path = stash.join(path.as_str()).to_string_lossy().into_owned();
            }
        }
        (Shape::Compound(CompoundShape::List(item)), Value::Array(values)) => {
            for v in values {
                absolute_stash(v, item, stash);
            }
        }
        (Shape::Compound(CompoundShape::Map(item)), Value::Object(map)) => {
            for v in map.values_mut() {
                absolute_stash(v, item, stash);
            }
        }
        (Shape::Compound(CompoundShape::Record(fields)), Value::Object(map)) => {
            for (name, field) in fields {
                if let Some(v) = map.get_mut(name) {
                    absolute_stash(v, field.shape(), stash);
                }
            }
        }
        _ => {}
    }
}

/// `entries` reduced to a reader's shape.
pub(crate) fn project(entries: &[Entry], reader: &Shape) -> Vec<Entry> {
    entries
        .iter()
        .map(|e| Entry {
            from: e.from.clone(),
            source: e.source.clone(),
            value: shape::project(&e.value, reader),
        })
        .collect()
}

/// A digest of `entries` for cache keys, covering the bytes of every
/// stash file they name.
pub(crate) fn digest(entries: &[Entry]) -> Vec<u8> {
    fn files(value: &Value, out: &mut Vec<Vec<u8>>) {
        match value {
            Value::Object(map) => {
                if map.len() == 1
                    && let Some(Value::String(path)) = map.get("stash")
                {
                    out.push(std::fs::read(path).unwrap_or_default());
                    return;
                }
                map.values().for_each(|v| files(v, out));
            }
            Value::Array(values) => values.iter().for_each(|v| files(v, out)),
            _ => {}
        }
    }
    let mut bytes = Vec::new();
    for entry in entries {
        files(&entry.value, &mut bytes);
    }
    crate::cache::digest(&(entries, bytes))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    #[test]
    fn stash_paths_become_absolute_at_file_positions_only() {
        let shape: Shape =
            serde_json::from_value(json!({"record": {"a": "file", "b": "any"}})).unwrap();
        let mut value = json!({"a": {"stash": "x.css"}, "b": {"stash": "y"}});
        absolute_stash(&mut value, &shape, Path::new("/s/p"));
        assert_eq!(
            value["a"]["stash"],
            Path::new("/s/p").join("x.css").to_string_lossy().as_ref()
        );
        assert_eq!(value["b"]["stash"], "y");
    }

    /// A plan with one hook `p/w` writing `c` as `writes`, read by `p/r`.
    fn plan(writes: Value) -> CollectionPlan {
        use lsdocs_protocol::{CollectionItem, Data, HookDecl, Scope, Stage};
        use lsdocs_runtime::graph::PluginHooks;
        let item = |shape: Value| {
            vec![Data::Collection(CollectionItem {
                name: "c".into(),
                shape: serde_json::from_value(shape).unwrap(),
            })]
        };
        let hook = |id: &str, reads, writes| HookDecl {
            id: id.into(),
            scope: Scope::Project,
            stage: Stage::Layout,
            reads,
            writes,
            priority: lsdocs_protocol::DEFAULT_PRIORITY,
            formats: Vec::new(),
        };
        let plugins = [PluginHooks {
            name: "p".into(),
            config_name: "p".into(),
            hooks: vec![
                hook("w", vec![], item(writes)),
                hook("r", item(json!("any")), vec![]),
            ],
            render: None,
            formats: Vec::new(),
        }];
        lsdocs_runtime::collections::plan_collections(&plugins, "html").unwrap()
    }

    fn writer() -> Writer<'static> {
        Writer {
            who: HookOrRender::Hook(lsdocs_runtime::graph::HookRef { plugin: 0, hook: 0 }),
            label: "p/w",
            from: "p",
            stash: Path::new("/s"),
            source: Some("a.md"),
        }
    }

    #[test]
    fn undeclared_entries_are_dropped_with_a_warning() {
        let mut diagnostics = Vec::new();
        let entries = Entries::from([("other".to_owned(), vec![json!(1)])]);
        let stamped = stamp(
            &plan(json!("integer")),
            &writer(),
            entries,
            &mut diagnostics,
        );
        assert!(stamped.is_empty());
        assert_eq!(diagnostics[0].code.as_deref(), Some("undeclared-entry"));
        assert_eq!(
            diagnostics[0].message,
            "p/w wrote to `other` without declaring it"
        );
    }

    #[test]
    fn misshapen_entries_are_dropped_with_a_warning() {
        let mut diagnostics = Vec::new();
        let entries = Entries::from([("c".to_owned(), vec![json!("x"), json!(2)])]);
        let stamped = stamp(
            &plan(json!("integer")),
            &writer(),
            entries,
            &mut diagnostics,
        );
        assert_eq!(stamped.len(), 1);
        let (name, entry) = &stamped[0];
        assert_eq!((name.as_str(), &entry.value), ("c", &json!(2)));
        assert_eq!(
            (entry.from.as_str(), entry.source.as_deref()),
            ("p", Some("a.md"))
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code.as_deref(), Some("entry-shape"));
        assert!(
            diagnostics[0]
                .message
                .starts_with("p/w wrote an entry to `c` that does not fit its shape: "),
            "{}",
            diagnostics[0].message
        );
    }
}
