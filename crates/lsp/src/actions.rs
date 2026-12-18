//! Code actions from lint fixes: a quick fix per fix, and "fix all" with
//! the safe fixes `lsdocs lint --fix` would apply.

use std::ops::Range;

use lsdocs_protocol::{Diagnostic, TextEdit};
use serde_json::{Value, json};

use crate::diagnostics::to_lsp;
use crate::text::{Encoding, LineIndex};

/// The kind of the fix-all action.
pub const FIX_ALL: &str = "source.fixAll.lsdocs";

/// The code actions for `range` (bytes) of document `uri`, whose text is
/// `text` and diagnostics `diagnostics`; `only` limits the kinds.
pub fn actions(
    uri: &str,
    text: &str,
    diagnostics: &[Diagnostic],
    range: Range<usize>,
    only: Option<&[String]>,
    enc: Encoding,
) -> Vec<Value> {
    let wanted = |kind: &str| {
        only.is_none_or(|only| {
            only.iter().any(|o| {
                kind == o
                    || kind
                        .strip_prefix(o.as_str())
                        .is_some_and(|r| r.starts_with('.'))
            })
        })
    };
    let index = LineIndex::new(text);
    let edits = |edits: &[&TextEdit]| -> Value {
        let edits: Vec<Value> = edits
            .iter()
            .map(|e| {
                json!({
                    "range": {
                        "start": index.position(text, e.span.start as usize, enc),
                        "end": index.position(text, e.span.end as usize, enc),
                    },
                    "newText": e.text,
                })
            })
            .collect();
        json!({"changes": {uri: edits}})
    };
    let mut out = Vec::new();
    if wanted("quickfix") {
        for d in diagnostics {
            let (start, end) = d
                .span
                .map_or((0, 0), |s| (s.start as usize, s.end as usize));
            if start > range.end || range.start > end {
                continue;
            }
            let lsp = to_lsp(d, text, &index, enc);
            for fix in &d.fixes {
                let fix_edits: Vec<&TextEdit> = fix.edits.iter().collect();
                out.push(json!({
                    "title": fix.message,
                    "kind": "quickfix",
                    "diagnostics": [lsp],
                    "isPreferred": fix.safe,
                    "edit": edits(&fix_edits),
                }));
            }
        }
    }
    if wanted(FIX_ALL) {
        let safe: Vec<_> = diagnostics
            .iter()
            .filter_map(|d| d.fixes.iter().find(|f| f.safe))
            .collect();
        let (chosen, applied) = lsdocs_host::fix::choose(text, &safe);
        if applied > 0 {
            out.push(json!({
                "title": "Fix all safe lint problems",
                "kind": FIX_ALL,
                "edit": edits(&chosen),
            }));
        }
    }
    out
}
