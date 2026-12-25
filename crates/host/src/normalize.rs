//! Brings parsed documents into the shape every transformer expects,
//! whatever parser produced them (see "Document shape" in `spec/wire.md`):
//!
//! - Every section, and every heading that is not a section's title, gets
//!   an id if the parser did not set one: a slug of its title, made unique
//!   within the document. Explicit ids are reserved first, so generated ids
//!   never take them; an explicit id used twice is a `duplicate-id` warning.
//!   Those a transformer adds get one too, after it ran ([`new_ids`]).
//! - Every link without a `target` whose URL is a relative path to a parsed
//!   document, or a bare `#fragment`, gets a [`LinkTarget`]. Links a
//!   transformer adds get one too, after its apply pass ([`link_targets`]).

use std::collections::{BTreeSet, HashSet};

use lsdocs_plugin_sdk::doctree::{Document, LinkTarget, Node, Text, plain_text};
use lsdocs_plugin_sdk::links::{UrlTarget, resolve_url};
use lsdocs_protocol::{Diagnostic, Severity};

use crate::places;

/// Normalizes every document, returning the problems found.
pub(crate) fn normalize(documents: &mut [Document]) -> Vec<Diagnostic> {
    let sources: BTreeSet<String> = documents.iter().map(|d| d.source.clone()).collect();
    normalize_among(documents, &sources)
}

/// Normalizes `documents`, which are among the project's documents
/// `sources` (e.g. documents a plugin generated, joining the others).
pub(crate) fn normalize_among(
    documents: &mut [Document],
    sources: &BTreeSet<String>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for doc in documents {
        assign_ids(doc, &mut diagnostics);
        link_targets(doc, sources);
    }
    diagnostics
}

/// Gives every link in `doc` without a `target` the one its URL points
/// to, among the project's documents `sources` (see [`link_target`]).
pub(crate) fn link_targets(doc: &mut Document, sources: &BTreeSet<String>) {
    let source = doc.source.clone();
    visit(&mut doc.children, &mut |node| {
        if let Node::Link(link) = node
            && link.target.is_none()
        {
            link.target = link_target(&link.url, &source, sources);
        }
    });
}

/// The target of a link written as `url` in the document `from`, if it
/// points at a parsed document or an anchor in `from` itself.
fn link_target(url: &str, from: &str, documents: &BTreeSet<String>) -> Option<LinkTarget> {
    match resolve_url(url, from) {
        UrlTarget::Internal {
            path: None,
            fragment: Some(anchor),
        } => Some(LinkTarget {
            anchor: Some(anchor),
            ..LinkTarget::default()
        }),
        UrlTarget::Internal {
            path: Some(path),
            fragment,
        } if documents.contains(&path) => Some(LinkTarget {
            document: Some(path),
            anchor: fragment,
            ..LinkTarget::default()
        }),
        _ => None,
    }
}

/// A URL-friendly identifier: lowercase letters and digits, with each run
/// of anything else replaced by one `-`, and none at either end.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// The explicit id a node carries, if any.
fn explicit_id(node: &Node) -> Option<&str> {
    match node {
        Node::Section(n) => n.id.as_deref(),
        Node::Heading(n) => n.id.as_deref(),
        Node::Figure(n) => n.id.as_deref(),
        Node::Anchor(_) | Node::ObjectTarget(_) => node.anchor_id(),
        _ => None,
    }
}

fn assign_ids(doc: &mut Document, diagnostics: &mut Vec<Diagnostic>) {
    let mut used = HashSet::new();
    diagnostics.extend(check_ids(doc, &mut used));
    generate_ids(&mut doc.children, false, &mut used);
}

/// Gives the sections and headings of `doc` without an id one, unique among
/// those the document has, which stay: for what a hook added. Returns a
/// `duplicate-id` warning for each explicit id used twice but not among
/// `known`, the [`duplicate_ids`] from before the hook.
pub(crate) fn new_ids(doc: &mut Document, known: &[Diagnostic]) -> Vec<Diagnostic> {
    let mut used = HashSet::new();
    let mut diagnostics = check_ids(doc, &mut used);
    generate_ids(&mut doc.children, false, &mut used);
    diagnostics.retain(|d| !known.iter().any(|k| k.message == d.message));
    diagnostics
}

/// A `duplicate-id` warning for each explicit id in `doc` seen before.
pub(crate) fn duplicate_ids(doc: &Document) -> Vec<Diagnostic> {
    check_ids(doc, &mut HashSet::new())
}

/// Notes the explicit ids in `doc` in `used`, returning a warning for each
/// seen before, where its node is.
fn check_ids(doc: &Document, used: &mut HashSet<String>) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    note_ids(&doc.children, None, &doc.source, used, &mut diagnostics);
    for d in &mut diagnostics {
        places::locate(d, &doc.sources);
    }
    diagnostics
}

/// Notes the explicit ids in `nodes` (depth first) in `used`, warning about
/// any seen before. `section` is the id of the innermost enclosing section:
/// an object target with that id names the section (a label on it) and is
/// not a second use.
fn note_ids(
    nodes: &[Node],
    section: Option<&str>,
    source: &str,
    used: &mut HashSet<String>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for node in nodes {
        let id = explicit_id(node);
        let names_section = matches!(node, Node::ObjectTarget(_)) && id.is_some() && id == section;
        if let Some(id) = id
            && !names_section
            && !used.insert(id.to_owned())
        {
            diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                message: match node.span().and_then(|s| s.source) {
                    None => format!("id `{id}` is used more than once in this document"),
                    // Reported in another file: only some of the documents
                    // that show it may have the id twice.
                    Some(_) => format!("id `{id}` is used more than once in `{source}`"),
                },
                source: Some(source.to_owned()),
                span: node.span(),
                code: Some("duplicate-id".into()),
                ..Default::default()
            });
        }
        let inner = match node {
            Node::Section(n) => n.id.as_deref(),
            _ => section,
        };
        note_ids(node.children(), inner, source, used, diagnostics);
    }
}

/// Gives sections, and headings that are not section titles, a unique id.
/// `in_section` says whether `nodes` are a section's children, whose first
/// heading is the section's title.
fn generate_ids(nodes: &mut [Node], in_section: bool, used: &mut HashSet<String>) {
    for (i, node) in nodes.iter_mut().enumerate() {
        match node {
            Node::Section(section) => {
                if section.id.is_none() {
                    let title = match section.children.first() {
                        Some(Node::Heading(h)) => plain_text(&h.children),
                        _ => String::new(),
                    };
                    section.id = Some(unique(&title, used));
                }
                generate_ids(&mut section.children, true, used);
                continue;
            }
            Node::Heading(heading) if heading.id.is_none() && !(in_section && i == 0) => {
                heading.id = Some(unique(&plain_text(&heading.children), used));
            }
            _ => {}
        }
        if let Some(children) = node.children_mut() {
            generate_ids(children, false, used);
        }
    }
}

/// A slug of `title` (`section` if that is empty) not in `used`, which it
/// is then added to: the slug itself, else the slug followed by `-1`, `-2`
/// and so on.
fn unique(title: &str, used: &mut HashSet<String>) -> String {
    let base = match slug(title) {
        s if s.is_empty() => "section".to_owned(),
        s => s,
    };
    let mut id = base.clone();
    let mut n = 0;
    while used.contains(&id) {
        n += 1;
        id = format!("{base}-{n}");
    }
    used.insert(id.clone());
    id
}

/// Replaces every `PendingReference` left in `doc` (no plugin resolved
/// it) with its children, returning a `missing-reference` warning for
/// each that is not optional, in document order.
pub(crate) fn pending_references(doc: &mut Document) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    unwrap_pending(&mut doc.children, &mut diagnostics);
    diagnostics
}

fn unwrap_pending(nodes: &mut Vec<Node>, diagnostics: &mut Vec<Diagnostic>) {
    let mut i = 0;
    while i < nodes.len() {
        if let Node::PendingReference(r) = &mut nodes[i] {
            if !r.optional {
                diagnostics.push(Diagnostic {
                    severity: Severity::Warning,
                    message: format!("no target for `{}:{}` `{}`", r.domain, r.role, r.target),
                    span: r.span,
                    code: Some("missing-reference".into()),
                    ..Diagnostic::default()
                });
            }
            // Its children take its place and are looked at next. An
            // untitled one has none (a resolver would have filled them in):
            // it shows its target.
            let mut children = std::mem::take(&mut r.children);
            if children.is_empty() {
                children.push(Node::Text(Text {
                    span: None,
                    value: std::mem::take(&mut r.target),
                }));
            }
            nodes.splice(i..=i, children);
            continue;
        }
        if let Some(children) = nodes[i].children_mut() {
            unwrap_pending(children, diagnostics);
        }
        i += 1;
    }
}

/// Warns of each `directive` and `role` node no plugin handled (codes
/// `unhandled-directive` and `unhandled-role`). One its parser parsed into
/// children is replaced by them; one it did not (an unknown directive,
/// whose body is its raw `content`) is kept whole, for the renderer to
/// show as written. Run after [`pending_references`].
pub(crate) fn unhandled_syntax(doc: &mut Document) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    unwrap_syntax(&mut doc.children, &mut diagnostics);
    diagnostics
}

fn unwrap_syntax(nodes: &mut Vec<Node>, diagnostics: &mut Vec<Diagnostic>) {
    let mut i = 0;
    while i < nodes.len() {
        let found = match &mut nodes[i] {
            Node::Directive(d) => Some(("directive", &d.name, d.span, &mut d.children)),
            Node::Role(r) => Some(("role", &r.name, r.span, &mut r.children)),
            _ => None,
        };
        if let Some((kind, name, span, children)) = found {
            diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                message: format!("no plugin handles the {kind} `{name}`"),
                span,
                code: Some(format!("unhandled-{kind}")),
                ..Diagnostic::default()
            });
            if children.is_empty() {
                // Not parsed: kept as written, for the renderer.
                i += 1;
                continue;
            }
            // Its children take its place and are looked at next.
            let children = std::mem::take(children);
            nodes.splice(i..=i, children);
            continue;
        }
        if let Some(children) = nodes[i].children_mut() {
            unwrap_syntax(children, diagnostics);
        }
        i += 1;
    }
}

/// Calls `f` on every node, parents before children.
fn visit(nodes: &mut [Node], f: &mut impl FnMut(&mut Node)) {
    for node in nodes {
        f(node);
        if let Some(children) = node.children_mut() {
            visit(children, f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsdocs_plugin_sdk::doctree::{
        Anchor, BlockQuote, Heading, Link, Paragraph, Section, Span, text,
    };

    fn heading(title: &str, id: Option<&str>) -> Node {
        Node::Heading(Heading {
            level: 2,
            id: id.map(Into::into),
            children: vec![text(title)],
            ..Heading::default()
        })
    }

    fn section(id: Option<&str>, children: Vec<Node>) -> Node {
        Node::Section(Section {
            id: id.map(Into::into),
            children,
            ..Section::default()
        })
    }

    #[test]
    fn new_sections_do_not_take_or_change_ids() {
        use lsdocs_plugin_sdk::doctree::Custom;
        let placed = Node::Custom(Custom {
            kind: "x".into(),
            children: vec![
                section(None, vec![heading("Examples", None)]),
                section(None, vec![heading("Examples", None)]),
            ],
            ..Custom::default()
        });
        let mut doc = Document::new("a.md");
        doc.children = vec![
            placed,
            section(Some("examples"), vec![heading("Examples", None)]),
        ];
        assert!(new_ids(&mut doc, &[]).is_empty());
        let found = |doc: &Document| {
            let mut out = Vec::new();
            ids(&doc.children, &mut out);
            out.retain(|id| id.starts_with("s:"));
            out
        };
        assert_eq!(found(&doc), ["s:examples-1", "s:examples-2", "s:examples"]);
        let before = doc.clone();
        assert!(new_ids(&mut doc, &[]).is_empty());
        assert_eq!(doc, before);
    }

    fn ids(nodes: &[Node], out: &mut Vec<String>) {
        for node in nodes {
            match node {
                Node::Section(s) => out.push(format!("s:{}", s.id.as_deref().unwrap_or("-"))),
                Node::Heading(h) => out.push(format!("h:{}", h.id.as_deref().unwrap_or("-"))),
                _ => {}
            }
            ids(node.children(), out);
        }
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Getting Started!"), "getting-started");
        assert_eq!(
            slug("  \u{dc}n\u{ef}code & more  "),
            "\u{fc}n\u{ef}code-more"
        );
        assert_eq!(slug("`x` & y!"), "x-y");
        assert_eq!(slug("!!!"), "");
    }

    #[test]
    fn generated_ids_are_unique_and_skip_explicit_ones() {
        let mut doc = Document::new("a.md");
        doc.children = vec![
            section(
                None,
                vec![
                    heading("Intro", None),
                    section(None, vec![heading("Intro", None)]),
                    section(Some("intro-1"), vec![heading("Custom", None)]),
                    section(None, vec![heading("Intro", None)]),
                    Node::BlockQuote(BlockQuote {
                        children: vec![heading("Quoted", None)],
                        ..BlockQuote::default()
                    }),
                ],
            ),
            section(None, vec![heading("!!!", None)]),
            // A flat heading, as from a parser that does not build sections.
            heading("Intro", None),
        ];
        let diagnostics = normalize(std::slice::from_mut(&mut doc));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let mut found = Vec::new();
        ids(&doc.children, &mut found);
        assert_eq!(
            found,
            [
                "s:intro",
                "h:-",
                "s:intro-2",
                "h:-",
                "s:intro-1",
                "h:-",
                "s:intro-3",
                "h:-",
                "h:quoted",
                "s:section",
                "h:-",
                "h:intro-4",
            ]
        );
    }

    #[test]
    fn object_target_sharing_its_section_id_is_not_a_duplicate() {
        let target = |id: &str| {
            Node::ObjectTarget(lsdocs_plugin_sdk::doctree::ObjectTarget {
                id: id.into(),
                domain: "std".into(),
                kind: "label".into(),
                name: id.into(),
                ..Default::default()
            })
        };
        let mut doc = Document::new("a.md");
        doc.children = vec![section(
            Some("intro"),
            vec![heading("Intro", None), target("intro")],
        )];
        assert_eq!(normalize(std::slice::from_mut(&mut doc)), []);

        // Elsewhere an object target is an id like any other.
        let mut doc = Document::new("a.md");
        doc.children = vec![
            target("x"),
            Node::Paragraph(Default::default()),
            target("x"),
        ];
        let diagnostics = normalize(std::slice::from_mut(&mut doc));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code.as_deref(), Some("duplicate-id"));
    }

    #[test]
    fn duplicate_explicit_ids_are_warnings() {
        let mut doc = Document::new("a.md");
        doc.children = vec![
            heading("A", Some("x")),
            Node::Anchor(Anchor {
                span: Some(Span::new(5, 9)),
                id: "x".into(),
            }),
        ];
        let diagnostics = normalize(std::slice::from_mut(&mut doc));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code.as_deref(), Some("duplicate-id"));
        assert_eq!(diagnostics[0].span, Some(Span::new(5, 9)));
    }

    #[test]
    fn links_to_documents_get_targets() {
        let link = |url: &str| {
            Node::Link(Link {
                url: url.into(),
                ..Link::default()
            })
        };
        let mut guide = Document::new("guide/a.md");
        guide.children = vec![Node::Paragraph(Paragraph {
            children: vec![
                link("../index.md#top"),
                link("b.rst"),
                link("#local"),
                link("../img/x.png"),
                link("https://example.com/index.md"),
                link("missing.md"),
            ],
            ..Paragraph::default()
        })];
        let mut docs = vec![
            Document::new("index.md"),
            guide,
            Document::new("guide/b.rst"),
        ];
        normalize(&mut docs);
        let targets: Vec<_> = docs[1]
            .descendants()
            .filter_map(|n| match n {
                Node::Link(l) => Some(l.target.clone()),
                _ => None,
            })
            .collect();
        let target = |document: Option<&str>, anchor: Option<&str>| {
            Some(LinkTarget {
                document: document.map(Into::into),
                anchor: anchor.map(Into::into),
                ..LinkTarget::default()
            })
        };
        assert_eq!(
            targets,
            [
                target(Some("index.md"), Some("top")),
                target(Some("guide/b.rst"), None),
                target(None, Some("local")),
                None,
                None,
                None,
            ]
        );
    }

    /// After a transform, links without a target get one; links with one
    /// (a label a transformer set, say) keep it.
    #[test]
    fn link_targets_fill_in_only_missing_targets() {
        let label = Some(LinkTarget {
            label: Some("intro".into()),
            ..LinkTarget::default()
        });
        let mut doc = Document::new("a.md");
        doc.children = vec![Node::Paragraph(Paragraph {
            children: vec![
                Node::Link(Link {
                    url: "b.rst#x".into(),
                    ..Link::default()
                }),
                Node::Link(Link {
                    url: "#intro".into(),
                    target: label.clone(),
                    ..Link::default()
                }),
            ],
            ..Paragraph::default()
        })];
        let sources = ["a.md".to_owned(), "b.rst".to_owned()].into();
        link_targets(&mut doc, &sources);
        let targets: Vec<_> = doc
            .descendants()
            .filter_map(|n| match n {
                Node::Link(l) => Some(l.target.clone()),
                _ => None,
            })
            .collect();
        let resolved = Some(LinkTarget {
            document: Some("b.rst".into()),
            anchor: Some("x".into()),
            ..LinkTarget::default()
        });
        assert_eq!(targets, [resolved, label]);
    }

    fn pending(target: &str, children: Vec<Node>, at: u32) -> Node {
        Node::PendingReference(lsdocs_plugin_sdk::doctree::PendingReference {
            span: Some(Span::new(at, at + 1)),
            domain: "py".into(),
            role: "func".into(),
            target: target.into(),
            children,
            ..Default::default()
        })
    }

    #[test]
    fn leftover_pending_reference_becomes_its_children() {
        use lsdocs_plugin_sdk::doctree::InlineCode;
        let code = Node::InlineCode(InlineCode {
            value: "f()".into(),
            ..InlineCode::default()
        });
        let mut doc = Document::new("a.md");
        doc.children = vec![Node::Paragraph(Paragraph {
            children: vec![text("see "), pending("f", vec![code.clone()], 4)],
            ..Paragraph::default()
        })];
        let diagnostics = pending_references(&mut doc);
        assert_eq!(doc.children[0].children(), [text("see "), code]);
        assert_eq!(diagnostics.len(), 1);
        let d = &diagnostics[0];
        assert_eq!(d.severity, Severity::Warning);
        assert_eq!(d.code.as_deref(), Some("missing-reference"));
        assert_eq!(d.span, Some(Span::new(4, 5)));
        assert_eq!(d.message, "no target for `py:func` `f`");
    }

    #[test]
    fn optional_pending_reference_is_not_reported() {
        use lsdocs_plugin_sdk::doctree::CodeBlock;
        let optional = |target: &str, children| {
            let mut node = pending(target, children, 4);
            if let Node::PendingReference(r) = &mut node {
                r.optional = true;
            }
            node
        };
        let mut doc = Document::new("a.md");
        doc.children = vec![
            Node::CodeBlock(CodeBlock {
                value: "Id f();".into(),
                children: vec![optional("geo::Id", vec![text("Id")]), text(" f();")],
                ..CodeBlock::default()
            }),
            Node::Paragraph(Paragraph {
                children: vec![
                    optional("a", Vec::new()),
                    // One in its text that must have a target is reported.
                    optional("b", vec![pending("c", vec![text("c")], 4)]),
                ],
                ..Paragraph::default()
            }),
        ];
        let diagnostics = pending_references(&mut doc);
        let messages: Vec<_> = diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(messages, ["no target for `py:func` `c`"]);
        assert_eq!(doc.children[0].children(), [text("Id"), text(" f();")]);
        assert_eq!(doc.children[1].children(), [text("a"), text("c")]);
    }

    #[test]
    fn untitled_pending_reference_shows_its_target() {
        // An untitled `:ref:` brings no text: a resolver fills it in.
        // Left unresolved, it shows its target instead of nothing.
        let mut doc = Document::new("a.md");
        doc.children = vec![Node::Paragraph(Paragraph {
            children: vec![text("not "), pending("nowhere", Vec::new(), 4), text(";")],
            ..Paragraph::default()
        })];
        pending_references(&mut doc);
        assert_eq!(
            doc.children[0].children(),
            [text("not "), text("nowhere"), text(";")]
        );
    }

    #[test]
    fn nested_pending_reference_is_reported() {
        use lsdocs_plugin_sdk::doctree::Emphasis;
        let mut doc = Document::new("a.md");
        // One inside another's text, and one inside emphasis.
        let inner = pending("g", vec![text("g")], 2);
        doc.children = vec![Node::Paragraph(Paragraph {
            children: vec![Node::Emphasis(Emphasis {
                children: vec![pending("f", vec![inner], 1)],
                ..Emphasis::default()
            })],
            ..Paragraph::default()
        })];
        let diagnostics = pending_references(&mut doc);
        let messages: Vec<_> = diagnostics.iter().map(|d| d.message.as_str()).collect();
        assert_eq!(
            messages,
            ["no target for `py:func` `f`", "no target for `py:func` `g`"]
        );
        assert_eq!(plain_text(&doc.children), "g");
        assert!(
            !doc.descendants()
                .any(|n| matches!(n, Node::PendingReference(_))),
            "{doc:?}"
        );
    }

    #[test]
    fn unhandled_directive_is_unwrapped_with_a_warning() {
        let mut doc = Document::new("a.md");
        doc.children = vec![Node::Directive(lsdocs_protocol::doctree::Directive {
            name: "note".into(),
            span: Some(Span::new(0, 3)),
            children: vec![Node::Paragraph(Paragraph {
                children: vec![text("hi")],
                ..Paragraph::default()
            })],
            ..Default::default()
        })];
        let diagnostics = unhandled_syntax(&mut doc);
        assert!(matches!(doc.children[..], [Node::Paragraph(_)]));
        assert_eq!(diagnostics.len(), 1);
        let d = &diagnostics[0];
        assert_eq!(d.code.as_deref(), Some("unhandled-directive"));
        assert_eq!(d.message, "no plugin handles the directive `note`");
        assert_eq!(d.span, Some(Span::new(0, 3)));
    }

    #[test]
    fn unhandled_role_is_unwrapped_with_a_warning() {
        let mut doc = Document::new("a.md");
        doc.children = vec![Node::Paragraph(Paragraph {
            children: vec![
                text("see "),
                Node::Role(lsdocs_protocol::doctree::Role {
                    name: "kbd".into(),
                    children: vec![text("Ctrl")],
                    ..Default::default()
                }),
            ],
            ..Paragraph::default()
        })];
        let diagnostics = unhandled_syntax(&mut doc);
        assert_eq!(doc.children[0].children(), [text("see "), text("Ctrl")]);
        assert_eq!(diagnostics[0].code.as_deref(), Some("unhandled-role"));
        assert_eq!(diagnostics[0].message, "no plugin handles the role `kbd`");
    }

    #[test]
    fn unparsed_directive_is_kept_with_a_warning() {
        let mut doc = Document::new("a.rst");
        let mermaid = Node::Directive(lsdocs_protocol::doctree::Directive {
            name: "mermaid".into(),
            content: Some("graph LR; a --> b".into()),
            ..Default::default()
        });
        doc.children = vec![mermaid.clone()];
        let diagnostics = unhandled_syntax(&mut doc);
        assert_eq!(doc.children, [mermaid]);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code.as_deref(), Some("unhandled-directive"));
    }
}
