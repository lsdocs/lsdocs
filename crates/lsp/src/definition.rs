//! Go to definition: from a cross-reference in a document's last-build
//! tree to the node carrying its target's anchor.

use lsdocs_protocol::doctree::{Document, LinkTarget, Node, Span};

/// The resolved, site-internal target of the innermost link of `doc`'s own
/// text whose span contains `offset`: `None` on no link, an external link
/// or an unresolved label.
pub fn target_at(doc: &Document, offset: usize) -> Option<&LinkTarget> {
    let offset = u32::try_from(offset).ok()?;
    doc.descendants()
        .filter_map(|node| match node {
            Node::Link(link) => Some((link.span?, link.target.as_ref()?)),
            _ => None,
        })
        // Those a plugin brought in have their place in another file.
        .filter(|(span, _)| span.source.is_none())
        .filter(|(span, _)| span.start <= offset && offset <= span.end)
        .min_by_key(|(span, _)| span.end - span.start)
        .map(|(_, target)| target)
        .filter(|t| t.url.is_none() && (t.document.is_some() || t.anchor.is_some()))
}

/// The anchor id a node carries: a section's, a heading's or a figure's
/// own, or an anchor's or object target's.
fn anchor_of(node: &Node) -> Option<&str> {
    match node {
        Node::Section(n) => n.id.as_deref(),
        Node::Heading(n) => n.id.as_deref(),
        Node::Figure(n) => n.id.as_deref(),
        _ => node.anchor_id(),
    }
}

/// Where the node in `doc` carrying `anchor` is: the file a plugin brought
/// it in from (`None`: `doc`'s own), and its span there.
pub fn anchor_place<'d>(doc: &'d Document, anchor: &str) -> Option<(Option<&'d str>, Span)> {
    let span = doc
        .descendants()
        .find(|node| anchor_of(node) == Some(anchor))
        .and_then(Node::span)?;
    match span.source {
        None => Some((None, span)),
        Some(_) => {
            let file = doc.source_of(span)?;
            Some((Some(file), Span::new(span.start, span.end)))
        }
    }
}

#[cfg(test)]
mod tests {
    use lsdocs_protocol::doctree::{Anchor, Link};

    use super::*;

    /// A node brought in from another file has its place there: it is no
    /// link under the cursor, and its anchor is in that file.
    #[test]
    fn nodes_from_other_files() {
        let mut doc = Document::new("a.md");
        let file = doc.add_source("C:/x.h");
        let link = |span, to: &str| {
            Node::Link(Link {
                span: Some(span),
                target: Some(LinkTarget {
                    document: Some(to.into()),
                    ..LinkTarget::default()
                }),
                ..Link::default()
            })
        };
        doc.children = vec![
            link(Span::new(0, 20), "page"),
            link(Span::new(4, 6).in_source(file), "comment"),
            Node::Anchor(Anchor {
                span: Some(Span::new(7, 9).in_source(file)),
                id: "there".into(),
            }),
        ];
        let found = target_at(&doc, 5).and_then(|t| t.document.as_deref());
        assert_eq!(found, Some("page"));
        assert_eq!(
            anchor_place(&doc, "there"),
            Some((Some("C:/x.h"), Span::new(7, 9)))
        );
    }
}
