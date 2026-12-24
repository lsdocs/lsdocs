//! Each document's diagnostics by stage, and their LSP form.

use std::ops::Range;

use lsdocs_protocol::{Diagnostic, Severity, doctree::Span};

use crate::text::{Encoding, LineIndex};
use crate::types;

/// A document's diagnostics: from parsing it (replaced as you type) and
/// from the last project build (kept until the next one).
#[derive(Debug, Clone, Default)]
pub struct Stored {
    /// From the parse stage: parser problems and lint findings.
    pub parse: Vec<Diagnostic>,
    /// From the last build, besides the parse stage (broken links, ...).
    pub build: Vec<Diagnostic>,
}

impl Stored {
    /// After an edit replaced `replaced` with `new_len` bytes, so that
    /// spans (and fix edits) match the text until the next parse or build:
    /// those after the edit move with the text; a diagnostic the edit
    /// touched is dropped, and so is a fix with an edit it touched.
    pub fn shift(&mut self, replaced: Range<usize>, new_len: usize) {
        let delta = i64::try_from(new_len).unwrap_or(i64::MAX)
            - i64::try_from(replaced.len()).unwrap_or(i64::MAX);
        let span = |s: Span| shift_span(s, &replaced, delta);
        for list in [&mut self.parse, &mut self.build] {
            list.retain_mut(|d| {
                if let Some(s) = d.span {
                    let Some(moved) = span(s) else {
                        return false;
                    };
                    d.span = Some(moved);
                }
                d.fixes.retain_mut(|fix| {
                    fix.edits.iter_mut().all(|e| match span(e.span) {
                        Some(moved) => {
                            e.span = moved;
                            true
                        }
                        None => false,
                    })
                });
                true
            });
        }
    }

    /// What to publish: the parse stage's, then the build's.
    pub fn published(&self) -> Vec<Diagnostic> {
        self.parse.iter().chain(&self.build).cloned().collect()
    }
}

/// The edits to a document since a build was asked for, each with (a hash
/// of) the text it left, so the build's results shift only through those
/// made after the text the build read.
#[derive(Debug, Clone, Default)]
pub struct Pending {
    /// Replaced range, new length, and the text's hash after the edit.
    edits: Vec<(Range<usize>, usize, u64)>,
}

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl Pending {
    /// Records an edit that replaced `replaced` with `new_len` bytes,
    /// leaving `text`.
    pub fn push(&mut self, replaced: Range<usize>, new_len: usize, text: &str) {
        self.edits.push((replaced, new_len, hash(text)));
    }

    /// Whether the document was edited since.
    pub fn edited(&self) -> bool {
        !self.edits.is_empty()
    }

    /// The edits made after the build read `seen`: all of them if it read
    /// a text none of them left (or none).
    pub fn unseen(&self, seen: Option<&str>) -> &[(Range<usize>, usize, u64)] {
        let Some(seen) = seen.map(hash) else {
            return &self.edits;
        };
        match self.edits.iter().rposition(|e| e.2 == seen) {
            Some(i) => &self.edits[i + 1..],
            None => &self.edits,
        }
    }
}

/// The one replacement that turns `old` into `new`: the range of `old` it
/// replaces, and the length of what is there in `new`.
pub fn difference(old: &str, new: &str) -> (Range<usize>, usize) {
    let same = |(a, b): &(u8, u8)| a == b;
    let start = old.bytes().zip(new.bytes()).take_while(same).count();
    let (old, new) = (&old.as_bytes()[start..], &new.as_bytes()[start..]);
    let end = old
        .iter()
        .rev()
        .copied()
        .zip(new.iter().rev().copied())
        .take_while(same)
        .count();
    (start..start + old.len() - end, new.len() - end)
}

/// `span` after `replaced` changed length by `delta`: the same before it,
/// moved after it, `None` if it overlaps it.
fn shift_span(span: Span, replaced: &Range<usize>, delta: i64) -> Option<Span> {
    let (start, end) = (span.start as usize, span.end as usize);
    if end <= replaced.start {
        return Some(span);
    }
    if start >= replaced.end {
        let moved =
            |o: usize| u32::try_from(i64::try_from(o).unwrap_or(i64::MAX) + delta).unwrap_or(0);
        return Some(Span {
            start: moved(start),
            end: moved(end),
            ..span
        });
    }
    None
}

/// `d` as an LSP diagnostic on `text`; without a span, at the start.
pub fn to_lsp(d: &Diagnostic, text: &str, index: &LineIndex, enc: Encoding) -> types::Diagnostic {
    let (start, end) = d
        .span
        .map_or((0, 0), |s| (s.start as usize, s.end as usize));
    types::Diagnostic {
        range: types::Range {
            start: index.position(text, start, enc),
            end: index.position(text, end.max(start), enc),
        },
        severity: Some(match d.severity {
            Severity::Error => types::DiagnosticSeverity::ERROR,
            Severity::Warning => types::DiagnosticSeverity::WARNING,
            Severity::Info => types::DiagnosticSeverity::INFORMATION,
            Severity::Hint => types::DiagnosticSeverity::HINT,
        }),
        code: d.code.clone().map(types::DiagnosticCode::String),
        code_description: None,
        source: Some("lsdocs".into()),
        message: d.message.clone(),
        tags: None,
        related_information: None,
        data: None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::text::{Encoding, LineIndex};
    use lsdocs_protocol::TextEdit;
    use lsdocs_protocol::{Diagnostic, Fix, Severity, doctree::Span};

    fn at(start: u32, end: u32, message: &str) -> Diagnostic {
        Diagnostic {
            severity: Severity::Warning,
            message: message.into(),
            span: Some(Span::new(start, end)),
            ..Diagnostic::default()
        }
    }

    #[test]
    fn build_diagnostics_shift_and_drop() {
        let mut stored = Stored {
            parse: vec![at(0, 2, "parse")],
            build: vec![at(20, 25, "after"), at(5, 8, "inside")],
        };
        stored.shift(4..10, 2);
        let build: Vec<_> = stored
            .build
            .iter()
            .map(|d| (d.message.as_str(), d.span.unwrap()))
            .collect();
        assert_eq!(build, [("after", Span::new(16, 21))]);
        assert_eq!(stored.parse[0].span, Some(Span::new(0, 2)));
        let published: Vec<_> = stored.published().into_iter().map(|d| d.message).collect();
        assert_eq!(published, ["parse", "after"]);
    }

    #[test]
    fn differences() {
        assert_eq!(difference("abcd", "abXYd"), (2..3, 2));
        assert_eq!(difference("ab", "b"), (0..1, 0));
        assert_eq!(difference("aa", "aaa"), (2..2, 1));
        assert_eq!(difference("aaa", "aa"), (2..3, 0));
        assert_eq!(difference("a", "a"), (1..1, 0));
        assert_eq!(difference("", "a"), (0..0, 1));
    }

    fn edit(start: u32, end: u32) -> TextEdit {
        TextEdit {
            span: Span::new(start, end),
            text: String::new(),
        }
    }

    #[test]
    fn fixes_and_parse_diagnostics_shift_too() {
        let mut fixed = at(20, 25, "fixed");
        fixed.fixes = vec![
            Fix {
                message: "moves".into(),
                edits: vec![edit(0, 2), edit(20, 25)],
                safe: true,
            },
            Fix {
                message: "touched".into(),
                edits: vec![edit(5, 8)],
                safe: false,
            },
        ];
        let mut stored = Stored {
            parse: vec![fixed.clone(), at(5, 8, "inside")],
            build: vec![fixed],
        };
        stored.shift(4..10, 2);
        for d in [&stored.parse, &stored.build] {
            assert_eq!(d.len(), 1);
            assert_eq!(d[0].span, Some(Span::new(16, 21)));
            assert_eq!(d[0].fixes.len(), 1, "a fix the edit touched is dropped");
            let spans: Vec<_> = d[0].fixes[0].edits.iter().map(|e| e.span).collect();
            assert_eq!(spans, [Span::new(0, 2), Span::new(16, 21)]);
        }
    }

    #[test]
    fn only_edits_the_build_did_not_see_shift() {
        let mut pending = Pending::default();
        pending.push(0..0, 1, "xa");
        pending.push(0..0, 1, "yxa");
        // The build read the text after the first edit.
        let unseen: Vec<_> = pending.unseen(Some("xa")).iter().map(|e| e.1).collect();
        assert_eq!(unseen, [1]);
        assert_eq!(pending.unseen(Some("yxa")).len(), 0);
        assert_eq!(pending.unseen(Some("a")).len(), 2);
        // Text it cannot place (from disk, say): every edit, as before.
        assert_eq!(pending.unseen(Some("other")).len(), 2);
        assert_eq!(pending.unseen(None).len(), 2);
        assert!(pending.edited());
        assert!(!Pending::default().edited());
    }

    #[test]
    fn to_lsp_maps_fields() {
        let text = "ab\ncd";
        let index = LineIndex::new(text);
        let mut d = at(3, 5, "bad");
        d.code = Some("x-code".into());
        let lsp = to_lsp(&d, text, &index, Encoding::Utf16);
        assert_eq!((lsp.range.start.line, lsp.range.start.character), (1, 0));
        assert_eq!((lsp.range.end.line, lsp.range.end.character), (1, 2));
        assert_eq!(
            lsp.severity,
            Some(crate::types::DiagnosticSeverity::WARNING)
        );
        assert_eq!(
            lsp.code,
            Some(crate::types::DiagnosticCode::String("x-code".into()))
        );
        assert_eq!(lsp.source.as_deref(), Some("lsdocs"));
        let mut none = at(0, 0, "nowhere");
        none.span = None;
        none.severity = Severity::Hint;
        let lsp = to_lsp(&none, text, &index, Encoding::Utf16);
        assert_eq!((lsp.range.start.line, lsp.range.start.character), (0, 0));
        assert_eq!(lsp.severity, Some(crate::types::DiagnosticSeverity::HINT));
    }
}
