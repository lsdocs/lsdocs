//! Go to definition: from a cross-reference in a document's last-build
//! tree to the node carrying its target's anchor.

use lsdocs_protocol::doctree::{Document, LinkTarget, Node, Span};

/// The resolved, site-internal target of the innermost link whose span
/// contains `offset`: `None` on no link, an external link or an
/// unresolved label.
pub fn target_at(doc: &Document, offset: usize) -> Option<&LinkTarget> {
    let offset = u32::try_from(offset).ok()?;
    doc.descendants()
        .filter_map(|node| match node {
            Node::Link(link) => Some((link.span?, link.target.as_ref()?)),
            _ => None,
        })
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

/// The span of the node in `doc` carrying `anchor`.
pub fn anchor_span(doc: &Document, anchor: &str) -> Option<Span> {
    doc.descendants()
        .find(|node| anchor_of(node) == Some(anchor))
        .and_then(Node::span)
}
