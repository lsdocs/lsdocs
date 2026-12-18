//! Completion and hover for directives, roles and options, from the
//! project's declared syntax.

use lsdocs_protocol::{
    ContentSyntax, DirectiveSyntax, OptionSpec, OptionSyntax, RoleSyntax, Syntax,
};
use serde_json::{Value, json};

/// A document's markup, which decides where names start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markup {
    /// reStructuredText.
    Rst,
    /// MyST Markdown.
    Myst,
}

impl Markup {
    /// The markup of a file, by its extension: MyST for `.md`, else
    /// reStructuredText.
    pub fn of(path: &std::path::Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some("md") => Self::Myst,
            _ => Self::Rst,
        }
    }
}

/// What the text before the cursor is the start of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Context {
    /// A directive's name.
    DirectiveName,
    /// An option of `directive`.
    OptionName {
        /// The directive whose option block it is in.
        directive: String,
    },
    /// A role's name.
    RoleName,
    /// Nothing to complete.
    None,
}

/// Characters of a name being typed (roles include domains: `py:func`).
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || "_-+.:".contains(c)
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The line `offset` is on, up to `offset`, and the lines before it
/// (nearest first).
fn split(text: &str, offset: usize) -> (&str, impl Iterator<Item = &str>) {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    (&text[start..offset], text[..start].lines().rev())
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The name of an rst directive line (`.. name:: ...`).
fn rst_directive(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix(".. ")?;
    let end = rest.find("::")?;
    let name = &rest[..end];
    (!name.is_empty() && name.chars().all(name_char)).then_some(name)
}

/// The name of a MyST fence opener (```` ```{name} ````, `:::{name}`).
fn myst_directive(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let fence = rest.chars().next().filter(|c| "`~:".contains(*c))?;
    let rest = rest.trim_start_matches(fence);
    if line.trim_start().len() - rest.len() < 3 {
        return None;
    }
    let rest = rest.strip_prefix('{')?;
    let name = &rest[..rest.find('}')?];
    (!name.is_empty()).then_some(name)
}

/// The length of the name being typed at the end of `line`. The colon that
/// starts a role or an option is not part of it.
fn typed(line: &str) -> usize {
    line[line.trim_end_matches(name_char).len()..]
        .trim_start_matches(':')
        .len()
}

/// Where the name being typed before `offset` starts: what a completion
/// replaces (clients' own word patterns stop at `-` and `:`).
pub fn name_start(text: &str, offset: usize) -> usize {
    let mut end = offset.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end - typed(split(text, end).0)
}

/// What the text before `offset` in `text` is the start of.
pub fn context(text: &str, offset: usize, markup: Markup) -> Context {
    let (line, mut before) = split(text, offset);
    let (head, _word) = line.split_at(line.len() - typed(line));
    match markup {
        Markup::Rst => {
            let trimmed = head.trim_start();
            if trimmed == ".. " {
                return Context::DirectiveName;
            }
            // An option: `:` at the option indent of a directive block.
            if trimmed == ":" && indent(head) > 0 {
                let at = indent(head);
                for prev in before.by_ref() {
                    if prev.trim().is_empty() {
                        break;
                    }
                    if indent(prev) == at && prev.trim_start().starts_with(':') {
                        continue;
                    }
                    if let Some(name) = rst_directive(prev).filter(|_| indent(prev) < at) {
                        return Context::OptionName {
                            directive: name.to_owned(),
                        };
                    }
                    break;
                }
            }
            if head.ends_with(':') && !head[..head.len() - 1].ends_with(word_char) {
                return Context::RoleName;
            }
            Context::None
        }
        Markup::Myst => {
            if head.ends_with('{') {
                let opener = head.strip_suffix('{').unwrap_or(head);
                let fence = opener.trim_start();
                if fence.len() >= 3 && fence.chars().all(|c| c == '`')
                    || fence.len() >= 3 && fence.chars().all(|c| c == '~')
                    || fence.len() >= 3 && fence.chars().all(|c| c == ':')
                {
                    return Context::DirectiveName;
                }
                if opener.is_empty() || opener.ends_with(char::is_whitespace) {
                    return Context::RoleName;
                }
                return Context::None;
            }
            // An option line (`:name:`) right after a fence opener.
            if head == ":" {
                for prev in before.by_ref() {
                    if prev.starts_with(':') && myst_directive(prev).is_none() {
                        continue;
                    }
                    if let Some(name) = myst_directive(prev) {
                        return Context::OptionName {
                            directive: name.to_owned(),
                        };
                    }
                    break;
                }
            }
            Context::None
        }
    }
}

/// A name the cursor is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A directive's name.
    Directive(String),
    /// A role's name.
    Role(String),
}

/// The directive or role name at `offset`, if the cursor is on one.
pub fn target(text: &str, offset: usize, markup: Markup) -> Option<Target> {
    let (head, _) = split(text, offset);
    let start = offset - head.len();
    let line = text[start..].lines().next().unwrap_or("");
    let col = head.len();
    // The run of name characters around the cursor, without the colons
    // that delimit a role.
    let from = line[..col].trim_end_matches(name_char).len();
    let to = col + line[col..].len() - line[col..].trim_start_matches(name_char).len();
    let mut word = &line[from..to];
    let mut word_start = from;
    while let Some(rest) = word.strip_prefix(':') {
        word = rest;
        word_start += 1;
    }
    let word = word.trim_end_matches(':');
    if word.is_empty() {
        return None;
    }
    let before = &line[..word_start];
    let after = &line[word_start + word.len()..];
    match markup {
        Markup::Rst => {
            if rst_directive(line) == Some(word) && before.trim_start() == ".. " {
                return Some(Target::Directive(word.to_owned()));
            }
            let lead = before.strip_suffix(':')?;
            (after.starts_with(":`") && !lead.ends_with(word_char))
                .then(|| Target::Role(word.to_owned()))
        }
        Markup::Myst => {
            let lead = before.strip_suffix('{')?;
            if myst_directive(line) == Some(word) && lead.trim_start().len() >= 3 {
                return Some(Target::Directive(word.to_owned()));
            }
            (after.starts_with("}`") && (lead.is_empty() || lead.ends_with(char::is_whitespace)))
                .then(|| Target::Role(word.to_owned()))
        }
    }
}

/// The detail line of a directive: its arguments and content.
pub fn detail(d: &DirectiveSyntax) -> String {
    let content = match d.content {
        ContentSyntax::None => "none",
        ContentSyntax::Blocks => "blocks",
        ContentSyntax::Text => "text",
    };
    format!(
        "{} required, {} optional argument(s); content: {content}",
        d.required_arguments, d.optional_arguments
    )
}

/// What a declaration says it does (its `description`).
fn directive_doc(d: &DirectiveSyntax) -> Option<String> {
    d.description.clone()
}

fn role_doc(r: &RoleSyntax) -> Option<String> {
    r.description.clone()
}

/// What an option takes, for its detail line.
fn option_detail(spec: &OptionSpec) -> &'static str {
    match spec.kind {
        OptionSyntax::Flag => "a flag (no value)",
        OptionSyntax::Value => "a value (may be empty)",
        OptionSyntax::Required => "a value (required)",
    }
}

/// A role's name as completed: a domain pattern (`py:*`) as its prefix.
fn role_label(role: &RoleSyntax) -> &str {
    role.name.strip_suffix('*').unwrap_or(&role.name)
}

fn markdown(value: String) -> Value {
    json!({"kind": "markdown", "value": value})
}

/// LSP's completion item kinds.
const FUNCTION: u32 = 3;
const PROPERTY: u32 = 10;
const KEYWORD: u32 = 14;

/// Completion items for `context`.
pub fn items(syntax: &Syntax, context: &Context) -> Vec<Value> {
    let item = |label: &str, kind: u32, detail: Option<String>, doc: Option<String>| {
        let mut item = json!({"label": label, "kind": kind});
        if let Some(detail) = detail {
            item["detail"] = json!(detail);
        }
        if let Some(doc) = doc {
            item["documentation"] = markdown(doc);
        }
        item
    };
    match context {
        Context::DirectiveName => syntax
            .directives
            .iter()
            .map(|d| item(&d.name, FUNCTION, Some(detail(d)), directive_doc(d)))
            .collect(),
        Context::RoleName => syntax
            .roles
            .iter()
            .map(|r| item(role_label(r), KEYWORD, None, role_doc(r)))
            .collect(),
        Context::OptionName { directive } => syntax
            .directive(directive)
            .map(|d| {
                d.options
                    .iter()
                    .map(|(name, spec)| {
                        item(
                            name,
                            PROPERTY,
                            Some(option_detail(spec).to_owned()),
                            spec.description.clone(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Context::None => Vec::new(),
    }
}

/// The hover text for `target`: what it is, its detail line and its
/// description.
pub fn hover(syntax: &Syntax, target: &Target) -> Option<Value> {
    let (name, kind, detail, doc) = match target {
        Target::Directive(name) => {
            let d = syntax.directive(name)?;
            (name, "directive", Some(detail(d)), directive_doc(d))
        }
        Target::Role(name) => {
            let r = syntax.role(name)?;
            (name, "role", None, role_doc(r))
        }
    };
    let mut text = format!("**{name}** ({kind})");
    for part in [detail, doc].into_iter().flatten() {
        text.push_str("\n\n");
        text.push_str(&part);
    }
    Some(json!({"contents": markdown(text)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the cursor.
    fn at(text: &str, markup: Markup) -> Context {
        let offset = text.find('|').unwrap_or(text.len());
        context(&text.replace('|', ""), offset, markup)
    }

    #[test]
    fn contexts() {
        use Context::*;
        let option = |d: &str| OptionName {
            directive: d.into(),
        };
        let rst = [
            (".. no|", DirectiveName),
            ("  .. |", DirectiveName),
            (".. image:: x\n   :cl|", option("image")),
            (".. image:: x\n   :alt: a\n   :|", option("image")),
            (".. image:: x\n\n   :cl|", RoleName),
            ("text :ro|", RoleName),
            (":ro|", RoleName),
            ("see :py:fu|", RoleName),
            ("a:b|", None),
            (".. py:fu|", DirectiveName),
            ("plain|", None),
        ];
        for (text, want) in rst {
            assert_eq!(at(text, Markup::Rst), want, "rst {text:?}");
        }
        let myst = [
            ("```{no|", DirectiveName),
            (":::{no|", DirectiveName),
            ("```{image} x\n:cl|", option("image")),
            ("```{image} x\n:alt: a\n:|", option("image")),
            ("text {ro|", RoleName),
            ("{ro|", RoleName),
            ("a{b|", None),
            ("``{no|", None),
        ];
        for (text, want) in myst {
            assert_eq!(at(text, Markup::Myst), want, "myst {text:?}");
        }
    }

    #[test]
    fn name_starts() {
        let start = |text: &str| name_start(text, text.len());
        assert_eq!(start(".. code-"), 3);
        assert_eq!(start(".. py:fu"), 3);
        assert_eq!(start("see :py:fu"), 5);
        assert_eq!(start("   :cl"), 4);
        assert_eq!(start(".. "), 3);
        assert_eq!(start("x\n```{no"), 6);
    }

    #[test]
    fn targets() {
        let on = |text: &str, markup| {
            let offset = text.find('|').unwrap_or(0);
            target(&text.replace('|', ""), offset, markup)
        };
        let d = |n: &str| Some(Target::Directive(n.into()));
        let r = |n: &str| Some(Target::Role(n.into()));
        assert_eq!(on(".. no|te:: x", Markup::Rst), d("note"));
        assert_eq!(on("see :k|bd:`C`", Markup::Rst), r("kbd"));
        assert_eq!(on("see :py:fu|nc:`f`", Markup::Rst), r("py:func"));
        assert_eq!(on("plain te|xt", Markup::Rst), None);
        assert_eq!(on("```{no|te}", Markup::Myst), d("note"));
        assert_eq!(on("see {k|bd}`C`", Markup::Myst), r("kbd"));
    }

    fn role(name: &str) -> RoleSyntax {
        RoleSyntax {
            name: name.into(),
            description: Some(format!("The {name} role.")),
        }
    }

    #[test]
    fn items_and_hover() {
        let syntax = Syntax {
            directives: vec![DirectiveSyntax {
                name: "note".into(),
                optional_arguments: 1,
                description: Some("A note.".into()),
                content: ContentSyntax::Blocks,
                ..DirectiveSyntax::default()
            }],
            roles: vec![role("py:*"), role("kbd")],
        };
        let names = items(&syntax, &Context::DirectiveName);
        assert_eq!(names[0]["label"], "note");
        assert_eq!(names[0]["kind"], FUNCTION);
        assert_eq!(
            names[0]["detail"],
            "0 required, 1 optional argument(s); content: blocks"
        );
        let roles: Vec<_> = items(&syntax, &Context::RoleName)
            .iter()
            .map(|i| i["label"].as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(roles, ["py:", "kbd"]);
        let shown = hover(&syntax, &Target::Directive("note".into())).unwrap_or_default();
        let text = shown["contents"]["value"].as_str().unwrap_or_default();
        assert!(text.starts_with("**note** (directive)"), "{text}");
        assert!(text.contains("content: blocks"), "{text}");
        assert!(text.ends_with("\n\nA note."), "{text}");
        assert_eq!(
            items(&syntax, &Context::RoleName)[1]["documentation"]["value"],
            "The kbd role."
        );
        assert!(hover(&syntax, &Target::Role("py:func".into())).is_some());
        assert!(hover(&syntax, &Target::Directive("nope".into())).is_none());
    }
}
