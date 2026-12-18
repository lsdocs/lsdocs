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
            span: Some(Span { start, end }),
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
        assert_eq!(build, [("after", Span { start: 16, end: 21 })]);
        assert_eq!(stored.parse[0].span, Some(Span { start: 0, end: 2 }));
        let published: Vec<_> = stored.published().into_iter().map(|d| d.message).collect();
        assert_eq!(published, ["parse", "after"]);
    }

    fn edit(start: u32, end: u32) -> TextEdit {
        TextEdit {
            span: Span { start, end },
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
            assert_eq!(d[0].span, Some(Span { start: 16, end: 21 }));
            assert_eq!(d[0].fixes.len(), 1, "a fix the edit touched is dropped");
            let spans: Vec<_> = d[0].fixes[0].edits.iter().map(|e| e.span).collect();
            assert_eq!(
                spans,
                [Span { start: 0, end: 2 }, Span { start: 16, end: 21 }]
            );
        }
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
