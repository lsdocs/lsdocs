//! Generates Rust types for the lsdocs language server from the LSP meta
//! model (`crates/lsp/metaModel.json`): the messages in [`allowlist`] and
//! every type they reach. `nur gen lsp` writes them to
//! `crates/lsp/src/types.rs`.
//!
//! The mapping:
//! - a structure is a struct (the properties of the structures it extends
//!   or mixes in included), fields renamed to snake case;
//! - an enumeration is a newtype over its value with one constant per
//!   value, so values the model does not list still read;
//! - `or` types without `null` are untagged enums; with `null` they are
//!   `Option`s; anonymous literals are structs named after where they are;
//! - `LSPAny`, `LSPObject`, `LSPArray` and `and` types are
//!   `serde_json::Value`.
//!
//! Documentation is not copied from the model (it holds links and
//! characters the repository's ASCII-only rule keeps out): each item names
//! the LSP item it is.

pub mod allowlist;

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Model {
    requests: Vec<Message>,
    notifications: Vec<Message>,
    structures: Vec<Structure>,
    enumerations: Vec<Enumeration>,
    #[serde(rename = "typeAliases")]
    type_aliases: Vec<Alias>,
}

#[derive(Deserialize)]
struct Message {
    method: String,
    #[serde(rename = "typeName")]
    type_name: Option<String>,
    params: Option<Value>,
    result: Option<Value>,
}

#[derive(Deserialize)]
struct Structure {
    name: String,
    #[serde(default)]
    properties: Vec<Property>,
    #[serde(default)]
    extends: Vec<Value>,
    #[serde(default)]
    mixins: Vec<Value>,
}

#[derive(Deserialize)]
struct Property {
    name: String,
    #[serde(rename = "type")]
    ty: Value,
    #[serde(default)]
    optional: bool,
}

#[derive(Deserialize)]
struct Enumeration {
    name: String,
    #[serde(rename = "type")]
    ty: Value,
    values: Vec<EnumValue>,
}

#[derive(Deserialize)]
struct EnumValue {
    name: String,
    value: Value,
}

#[derive(Deserialize)]
struct Alias {
    name: String,
    #[serde(rename = "type")]
    ty: Value,
}

/// A Rust type.
#[derive(Clone, PartialEq)]
enum Ty {
    Base(&'static str),
    Named(String),
    Vec(Box<Ty>),
    Map(Box<Ty>),
    Tuple(Vec<Ty>),
    Option(Box<Ty>),
    Boxed(Box<Ty>),
    Value,
}

impl Ty {
    fn render(&self) -> String {
        match self {
            Ty::Base(b) => (*b).to_owned(),
            Ty::Named(n) => n.clone(),
            Ty::Vec(t) => format!("Vec<{}>", t.render()),
            Ty::Map(t) => format!("HashMap<String, {}>", t.render()),
            Ty::Tuple(ts) => format!(
                "({})",
                ts.iter().map(Ty::render).collect::<Vec<_>>().join(", ")
            ),
            Ty::Option(t) => format!("Option<{}>", t.render()),
            Ty::Boxed(t) => format!("Box<{}>", t.render()),
            Ty::Value => "serde_json::Value".to_owned(),
        }
    }

    /// The name of an enum variant holding this type.
    fn variant(&self) -> String {
        match self {
            Ty::Base("String") => "String".into(),
            Ty::Base("i32") => "Integer".into(),
            Ty::Base("u32") => "UInteger".into(),
            Ty::Base("f64") => "Decimal".into(),
            Ty::Base("bool") => "Bool".into(),
            Ty::Base(b) => pascal(b),
            Ty::Named(n) => n.clone(),
            Ty::Vec(t) => format!("{}List", t.variant()),
            Ty::Map(t) => format!("{}Map", t.variant()),
            Ty::Tuple(_) => "Tuple".into(),
            Ty::Option(t) | Ty::Boxed(t) => t.variant(),
            Ty::Value => "Any".into(),
        }
    }
}

struct Field {
    rust: String,
    wire: String,
    ty: Ty,
    optional: bool,
}

enum Item {
    Struct(Vec<Field>),
    /// A newtype over a base type, with named constants.
    Newtype {
        base: &'static str,
        consts: Vec<(String, String)>,
    },
    Enum(Vec<(String, Ty)>),
    Alias(Ty),
}

struct Gen<'m> {
    model: &'m Model,
    items: BTreeMap<String, Item>,
    queue: VecDeque<String>,
}

/// The generated file for `model` (the meta model's JSON).
pub fn generate(model: &str) -> Result<String, String> {
    let model: Model = serde_json::from_str(model).map_err(|e| e.to_string())?;
    let mut g = Gen {
        model: &model,
        items: BTreeMap::new(),
        queue: VecDeque::new(),
    };
    for method in allowlist::METHODS {
        let message = model
            .requests
            .iter()
            .chain(&model.notifications)
            .find(|m| m.method == *method)
            .ok_or_else(|| format!("no message {method} in the model"))?;
        // The model's type name (`CompletionRequest`), else the method's
        // last segment (`codeAction`).
        let base = match &message.type_name {
            Some(t) => t
                .trim_end_matches("Request")
                .trim_end_matches("Notification")
                .to_owned(),
            None => pascal(message.method.rsplit('/').next().unwrap_or(&message.method)),
        };
        if let Some(params) = &message.params {
            let ty = g.ty(params, &format!("{base}Params"))?;
            if !matches!(ty, Ty::Named(_)) {
                g.items.insert(format!("{base}Params"), Item::Alias(ty));
            }
        }
        if let Some(result) = &message.result {
            let ty = g.ty(result, &format!("{base}Response"))?;
            if !matches!(ty, Ty::Named(_) | Ty::Base("()")) {
                g.items
                    .entry(format!("{base}Response"))
                    .or_insert(Item::Alias(ty));
            }
        }
    }
    for name in allowlist::EXTRA {
        g.queue.push_back((*name).to_owned());
    }
    while let Some(name) = g.queue.pop_front() {
        if g.items.contains_key(&name) {
            continue;
        }
        g.named(&name)?;
    }
    Ok(g.emit())
}

impl Gen<'_> {
    /// Builds the item for a named structure, enumeration or alias.
    fn named(&mut self, name: &str) -> Result<(), String> {
        let model = self.model;
        if let Some(s) = model.structures.iter().find(|s| s.name == name) {
            // Reserve the name first: fields may refer back to it.
            self.items.insert(name.to_owned(), Item::Struct(Vec::new()));
            let fields = self.fields(s, name)?;
            self.items.insert(name.to_owned(), Item::Struct(fields));
        } else if let Some(e) = model.enumerations.iter().find(|e| e.name == name) {
            let base = match e.ty.get("name").and_then(Value::as_str) {
                Some("string") => "Cow<'static, str>",
                Some("uinteger") => "u32",
                _ => "i32",
            };
            let consts = e
                .values
                .iter()
                .map(|v| {
                    let value = match &v.value {
                        Value::String(s) => format!("Cow::Borrowed({s:?})"),
                        other => other.to_string(),
                    };
                    (screaming(&v.name), value)
                })
                .collect();
            self.items
                .insert(name.to_owned(), Item::Newtype { base, consts });
        } else if let Some(a) = model.type_aliases.iter().find(|a| a.name == name) {
            let ty = a.ty.clone();
            self.items.insert(name.to_owned(), Item::Alias(Ty::Value));
            let ty = self.ty(&ty, name)?;
            // An `or` or a literal alias was generated under its own name.
            if ty != Ty::Named(name.to_owned()) {
                self.items.insert(name.to_owned(), Item::Alias(ty));
            }
        } else {
            return Err(format!("no type {name} in the model"));
        }
        Ok(())
    }

    fn fields(&mut self, s: &Structure, owner: &str) -> Result<Vec<Field>, String> {
        let model = self.model;
        let mut fields = Vec::new();
        for parent in s.extends.iter().chain(&s.mixins) {
            let Some(parent) = parent.get("name").and_then(Value::as_str) else {
                continue;
            };
            let p = model
                .structures
                .iter()
                .find(|p| p.name == parent)
                .ok_or_else(|| format!("no structure {parent}"))?;
            fields.extend(self.fields(p, owner)?);
        }
        for prop in &s.properties {
            let (ty, nullable) = strip_null(&prop.ty);
            let mut ty = self.ty(&ty, &format!("{owner}{}", pascal(&prop.name)))?;
            if ty == Ty::Named(owner.to_owned()) {
                ty = Ty::Boxed(Box::new(ty));
            }
            if prop.optional || nullable {
                ty = Ty::Option(Box::new(ty));
            }
            fields.retain(|f: &Field| f.wire != prop.name);
            fields.push(Field {
                rust: field_name(&prop.name),
                wire: prop.name.clone(),
                ty,
                optional: prop.optional,
            });
        }
        Ok(fields)
    }

    /// The Rust type of `t`; `ctx` names the items it needs of its own (an
    /// `or`, a literal).
    fn ty(&mut self, t: &Value, ctx: &str) -> Result<Ty, String> {
        let kind = t.get("kind").and_then(Value::as_str).unwrap_or("");
        Ok(match kind {
            "base" => Ty::Base(match t.get("name").and_then(Value::as_str) {
                Some("integer") => "i32",
                Some("uinteger") => "u32",
                Some("decimal") => "f64",
                Some("boolean") => "bool",
                Some("null") => "()",
                _ => "String",
            }),
            "reference" => {
                let name = t
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("reference without a name")?;
                if allowlist::ANY.contains(&name) {
                    Ty::Value
                } else {
                    if !self.items.contains_key(name) {
                        self.queue.push_back(name.to_owned());
                    }
                    Ty::Named(name.to_owned())
                }
            }
            "array" => {
                let element = t.get("element").ok_or("array without an element")?;
                Ty::Vec(Box::new(self.ty(element, &format!("{ctx}Item"))?))
            }
            "map" => {
                let value = t.get("value").ok_or("map without a value")?;
                Ty::Map(Box::new(self.ty(value, &format!("{ctx}Value"))?))
            }
            "tuple" => {
                let items = t.get("items").and_then(Value::as_array).ok_or("tuple")?;
                let mut tys = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    tys.push(self.ty(item, &format!("{ctx}{i}"))?);
                }
                Ty::Tuple(tys)
            }
            "stringLiteral" => Ty::Base("String"),
            "integerLiteral" => Ty::Base("i32"),
            "booleanLiteral" => Ty::Base("bool"),
            "literal" => {
                let props = t
                    .get("value")
                    .and_then(|v| v.get("properties"))
                    .cloned()
                    .unwrap_or(Value::Array(Vec::new()));
                let s = Structure {
                    name: ctx.to_owned(),
                    properties: serde_json::from_value(props).map_err(|e| e.to_string())?,
                    extends: Vec::new(),
                    mixins: Vec::new(),
                };
                self.items.insert(ctx.to_owned(), Item::Struct(Vec::new()));
                let fields = self.fields(&s, ctx)?;
                self.items.insert(ctx.to_owned(), Item::Struct(fields));
                Ty::Named(ctx.to_owned())
            }
            "or" => {
                let (stripped, nullable) = strip_null(t);
                let ty = if stripped.get("kind").and_then(Value::as_str) == Some("or") {
                    let items = stripped
                        .get("items")
                        .and_then(Value::as_array)
                        .ok_or("or without items")?;
                    let mut variants: Vec<(String, Ty)> = Vec::new();
                    for (i, item) in items.iter().enumerate() {
                        let ty = self.ty(item, &format!("{ctx}{i}"))?;
                        let mut name = ty.variant();
                        if name.starts_with(ctx) && name.len() > ctx.len() {
                            name = format!("Object{}", &name[ctx.len()..]);
                        }
                        let mut unique = name.clone();
                        let mut n = 2;
                        while variants.iter().any(|(v, _)| *v == unique) {
                            unique = format!("{name}{n}");
                            n += 1;
                        }
                        variants.push((unique, ty));
                    }
                    self.items.insert(ctx.to_owned(), Item::Enum(variants));
                    Ty::Named(ctx.to_owned())
                } else {
                    self.ty(&stripped, ctx)?
                };
                if nullable {
                    Ty::Option(Box::new(ty))
                } else {
                    ty
                }
            }
            _ => Ty::Value,
        })
    }

    /// Whether each item can derive `Default`.
    fn defaults(&self) -> BTreeMap<&str, bool> {
        let mut ok: BTreeMap<&str, bool> = self
            .items
            .iter()
            .map(|(n, i)| (n.as_str(), !matches!(i, Item::Enum(_))))
            .collect();
        loop {
            let mut changed = false;
            for (name, item) in &self.items {
                if !ok[name.as_str()] {
                    continue;
                }
                let fine = match item {
                    Item::Struct(fields) => fields.iter().all(|f| defaultable(&f.ty, &ok)),
                    Item::Alias(ty) => defaultable(ty, &ok),
                    _ => true,
                };
                if !fine {
                    ok.insert(name, false);
                    changed = true;
                }
            }
            if !changed {
                return ok;
            }
        }
    }

    fn emit(&self) -> String {
        let defaults = self.defaults();
        let mut out = String::new();
        out.push_str(
            "//! LSP 3.17 types, generated by `nur gen lsp` (`lsdocs-lsp-gen`) from\n\
             //! `crates/lsp/metaModel.json`. Do not edit: change the generator or its\n\
             //! allowlist and regenerate. The model is MIT-licensed by Microsoft:\n\
             //! see `crates/lsp/metaModel.LICENSE.txt`.\n\
             #![allow(clippy::all, clippy::pedantic)]\n\
             \n\
             use std::borrow::Cow;\n\
             use std::collections::HashMap;\n\
             \n\
             use serde::{Deserialize, Serialize};\n",
        );
        for (name, item) in &self.items {
            out.push('\n');
            let default = if defaults[name.as_str()] {
                ", Default"
            } else {
                ""
            };
            match item {
                Item::Struct(fields) => {
                    let _ = writeln!(out, "/// LSP `{name}`.");
                    let _ = writeln!(
                        out,
                        "#[derive(Debug, Clone, PartialEq, Serialize, Deserialize{default})]"
                    );
                    let _ = writeln!(out, "pub struct {name} {{");
                    for f in fields {
                        let _ = writeln!(out, "    /// LSP `{}`.", f.wire);
                        let attrs = if f.optional {
                            ", default, skip_serializing_if = \"Option::is_none\""
                        } else if matches!(f.ty, Ty::Option(_)) {
                            ", default"
                        } else {
                            ""
                        };
                        let _ = writeln!(out, "    #[serde(rename = {:?}{attrs})]", f.wire);
                        let _ = writeln!(out, "    pub {}: {},", f.rust, f.ty.render());
                    }
                    out.push_str("}\n");
                }
                Item::Newtype { base, consts } => {
                    let eq = if *base == "f64" { "" } else { ", Eq, Hash" };
                    let _ = writeln!(out, "/// LSP `{name}`.");
                    let _ = writeln!(
                        out,
                        "#[derive(Debug, Clone, PartialEq{eq}, Serialize, Deserialize{default})]"
                    );
                    out.push_str("#[serde(transparent)]\n");
                    let _ = writeln!(out, "pub struct {name}(pub {base});");
                    out.push('\n');
                    let _ = writeln!(out, "impl {name} {{");
                    for (c, v) in consts {
                        let _ = writeln!(out, "    /// LSP `{name}.{c}`.");
                        let _ = writeln!(out, "    pub const {c}: Self = Self({v});");
                    }
                    out.push_str("}\n");
                }
                Item::Enum(variants) => {
                    let _ = writeln!(out, "/// LSP `{name}`: one of several types.");
                    out.push_str("#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n");
                    out.push_str("#[serde(untagged)]\n");
                    let _ = writeln!(out, "pub enum {name} {{");
                    for (v, ty) in variants {
                        let _ = writeln!(out, "    /// A `{}`.", ty.render());
                        let _ = writeln!(out, "    {v}({}),", ty.render());
                    }
                    out.push_str("}\n");
                }
                Item::Alias(ty) => {
                    let _ = writeln!(out, "/// LSP `{name}`.");
                    let _ = writeln!(out, "pub type {name} = {};", ty.render());
                }
            }
        }
        out
    }
}

fn defaultable(ty: &Ty, ok: &BTreeMap<&str, bool>) -> bool {
    match ty {
        Ty::Named(n) => ok.get(n.as_str()).copied().unwrap_or(false),
        Ty::Tuple(ts) => ts.iter().all(|t| defaultable(t, ok)),
        Ty::Boxed(t) => defaultable(t, ok),
        _ => true,
    }
}

/// `t` without a `null` member, and whether it had one.
fn strip_null(t: &Value) -> (Value, bool) {
    let is_null = |v: &Value| {
        v.get("kind").and_then(Value::as_str) == Some("base")
            && v.get("name").and_then(Value::as_str) == Some("null")
    };
    let Some(items) = t
        .get("items")
        .and_then(Value::as_array)
        .filter(|_| t.get("kind").and_then(Value::as_str) == Some("or"))
    else {
        return (t.clone(), false);
    };
    let rest: Vec<Value> = items.iter().filter(|v| !is_null(v)).cloned().collect();
    let nullable = rest.len() != items.len();
    let stripped = match rest.len() {
        1 => rest.into_iter().next().unwrap_or(Value::Null),
        _ => serde_json::json!({"kind": "or", "items": rest}),
    };
    (stripped, nullable)
}

fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in s.chars() {
        if !c.is_ascii_alphanumeric() {
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn snake(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower = i > 0 && chars[i - 1].is_ascii_lowercase();
            let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if i > 0 && (prev_lower || (next_lower && chars[i - 1].is_ascii_uppercase())) {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    out
}

fn screaming(s: &str) -> String {
    snake(s).to_ascii_uppercase()
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
    "where", "while",
];

fn field_name(wire: &str) -> String {
    let name = snake(wire);
    if KEYWORDS.contains(&name.as_str()) {
        format!("r#{name}")
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn names() {
        assert_eq!(snake("textDocument"), "text_document");
        assert_eq!(snake("rootURI"), "root_uri");
        assert_eq!(snake("HTMLThing"), "html_thing");
        assert_eq!(screaming("PlainText"), "PLAIN_TEXT");
        assert_eq!(pascal("rangeLength"), "RangeLength");
        assert_eq!(field_name("type"), "r#type");
    }

    /// The checked-in file is what the generator makes from the vendored
    /// model: regenerate with `nur gen lsp`.
    #[test]
    fn types_are_current() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../lsp");
        let model = std::fs::read_to_string(dir.join("metaModel.json")).unwrap();
        let file = std::fs::read_to_string(dir.join("src/types.rs")).unwrap_or_default();
        assert!(
            generate(&model).unwrap() == file.replace("\r\n", "\n"),
            "crates/lsp/src/types.rs is stale: run `nur gen lsp`"
        );
    }
}
