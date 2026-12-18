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
    /// After an edit replaced `replaced` with `new_len` bytes: build-stage
    /// diagnostics after it move with the text, those it touched are
    /// dropped (until the next build).
    pub fn shift(&mut self, replaced: Range<usize>, new_len: usize) {
        let delta = i64::try_from(new_len).unwrap_or(i64::MAX)
            - i64::try_from(replaced.len()).unwrap_or(i64::MAX);
        let (from, to) = (replaced.start, replaced.end);
        self.build.retain_mut(|d| {
            let Some(span) = d.span else {
                return true;
            };
            let (start, end) = (span.start as usize, span.end as usize);
            if end <= from {
                return true;
            }
            if start >= to {
                let moved = |o: usize| {
                    u32::try_from(i64::try_from(o).unwrap_or(i64::MAX) + delta).unwrap_or(0)
                };
                d.span = Some(Span {
                    start: moved(start),
                    end: moved(end),
                });
                return true;
            }
            false
        });
    }

    /// What to publish: the parse stage's, then the build's.
    pub fn published(&self) -> Vec<Diagnostic> {
        self.parse.iter().chain(&self.build).cloned().collect()
    }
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
    use lsdocs_protocol::{Diagnostic, Severity, doctree::Span};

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
