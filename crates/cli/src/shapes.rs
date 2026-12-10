//! `lsdocs shapes`: who reads and writes each collection, and the shape
//! each one declared.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use lsdocs_host::collections::{CollectionPlan, label};
use lsdocs_host::graph::PluginHooks;
use lsdocs_host::shape::{CompoundShape, Field, NamedShape, Shape};

/// Per collection in name order: its name, then a `writes:` line per writer
/// and a `reads:` line per reader, each `<label> <shape as JSON>`.
pub fn list(plan: &CollectionPlan, plugins: &[PluginHooks]) -> String {
    let mut out = String::new();
    for (name, info) in &plan.collections {
        out.push_str(name);
        out.push('\n');
        for (what, side) in [("writes:", &info.writers), ("reads: ", &info.readers)] {
            for (who, shape) in side {
                let json = serde_json::to_string(shape).unwrap_or_default();
                let _ = writeln!(out, "  {what} {} {json}", label(plugins, *who));
            }
        }
    }
    out
}

/// A `#[derive(Shape)]` type for every distinct shape in `plan`, named
/// after the first collection that has it.
pub fn rust(plan: &CollectionPlan) -> String {
    let mut types = Types::default();
    for (name, info) in &plan.collections {
        for (_, shape) in info.writers.iter().chain(&info.readers) {
            types.top(name, shape);
        }
    }
    types.out
}

#[derive(Default)]
struct Types {
    /// The Rust type for each shape seen, by its JSON.
    named: BTreeMap<String, String>,
    /// Type names taken.
    taken: Vec<String>,
    out: String,
}

impl Types {
    fn top(&mut self, collection: &str, shape: &Shape) {
        let key = serde_json::to_string(shape).unwrap_or_default();
        if self.named.contains_key(&key) {
            return;
        }
        let ty = self.ty(&camel(collection), shape);
        if !matches!(
            shape,
            Shape::Compound(CompoundShape::Record(_) | CompoundShape::Enum(_))
        ) {
            // A plain type: say what the collection's entries are.
            let _ = writeln!(self.out, "// `{collection}`: {ty}\n");
        }
        self.named.insert(key, ty);
    }

    /// The Rust type for `shape`, writing out a struct or enum for
    /// records and enums (named `hint`).
    fn ty(&mut self, hint: &str, shape: &Shape) -> String {
        let key = serde_json::to_string(shape).unwrap_or_default();
        if let Some(ty) = self.named.get(&key) {
            return ty.clone();
        }
        match shape {
            Shape::Named(named) => match named {
                NamedShape::String => "String",
                NamedShape::Integer => "i64",
                NamedShape::Float => "f64",
                NamedShape::Boolean => "bool",
                NamedShape::Any => "serde_json::Value",
                NamedShape::File => "shape::File",
                NamedShape::OutputPath => "shape::OutputPath",
                NamedShape::Source => "shape::Source",
                NamedShape::Target => "shape::Target",
                NamedShape::Inline => "shape::Inline",
                NamedShape::Blocks => "shape::Blocks",
            }
            .to_owned(),
            Shape::Compound(CompoundShape::List(item)) => {
                format!("Vec<{}>", self.ty(hint, item))
            }
            Shape::Compound(CompoundShape::Map(value)) => {
                format!("BTreeMap<String, {}>", self.ty(hint, value))
            }
            Shape::Compound(CompoundShape::Record(fields)) => {
                let name = self.fresh(hint);
                self.named.insert(key, name.clone());
                let mut body = String::new();
                for (field, f) in fields {
                    let inner = self.ty(&format!("{name}{}", camel(field)), f.shape());
                    let ty = match f {
                        Field::Required(_) => inner,
                        Field::Optional { .. } => format!("Option<{inner}>"),
                    };
                    let (ident, rename) = ident(field);
                    if let Some(rename) = rename {
                        let _ = writeln!(body, "    #[serde(rename = \"{rename}\")]");
                    }
                    let _ = writeln!(body, "    pub {ident}: {ty},");
                }
                let _ = writeln!(
                    self.out,
                    "#[derive(Debug, Clone, Serialize, Deserialize, Shape)]\npub struct {name} {{\n{body}}}\n"
                );
                name
            }
            Shape::Compound(CompoundShape::Enum(values)) => {
                let name = self.fresh(hint);
                self.named.insert(key, name.clone());
                let mut body = String::new();
                for value in values {
                    let _ = writeln!(
                        body,
                        "    #[serde(rename = \"{value}\")]\n    {},",
                        camel(value)
                    );
                }
                let _ = writeln!(
                    self.out,
                    "#[derive(Debug, Clone, Copy, Serialize, Deserialize, Shape)]\npub enum {name} {{\n{body}}}\n"
                );
                name
            }
        }
    }

    fn fresh(&mut self, hint: &str) -> String {
        let mut name = hint.to_owned();
        let mut n = 2;
        while self.taken.contains(&name) {
            name = format!("{hint}{n}");
            n += 1;
        }
        self.taken.push(name.clone());
        name
    }
}

/// `html-assets` is `HtmlAssets`.
fn camel(name: &str) -> String {
    let mut out = String::new();
    for part in name.split(|c: char| !c.is_ascii_alphanumeric()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'T');
    }
    out
}

/// A field's Rust name, and the name to rename it from if that differs.
fn ident(field: &str) -> (String, Option<&str>) {
    let mut ident: String = field
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if ident.is_empty() || ident.starts_with(|c: char| c.is_ascii_digit()) {
        ident.insert(0, '_');
    }
    if matches!(
        ident.as_str(),
        "type" | "match" | "ref" | "mod" | "use" | "fn" | "impl" | "self"
    ) {
        ident = format!("r#{ident}");
    }
    let rename = (ident.trim_start_matches("r#") != field).then_some(field);
    (ident, rename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(camel("html-assets"), "HtmlAssets");
        assert_eq!(ident("type"), ("r#type".to_owned(), None));
        assert_eq!(ident("dash-ed"), ("dash_ed".to_owned(), Some("dash-ed")));
    }
}
