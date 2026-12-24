//! Where reported problems are. A problem in a result about a document may
//! have the span of a node that a plugin brought in from another file (a
//! doc comment), which names the file by its index in the document's
//! `sources`.

use std::collections::{HashMap, HashSet};

use lsdocs_protocol::Diagnostic;

use crate::BuildReport;

/// Puts `d` in the file its span names, one of a document's `sources`. One
/// that names no file of them has no place, and so no fixes. Call it once
/// for each: the span's index stays, as the mark of such a problem, until
/// [`settle`].
pub(crate) fn locate(d: &mut Diagnostic, sources: &[String]) {
    d.fixes
        .retain(|fix| fix.edits.iter().all(|e| e.span.source.is_none()));
    let Some(at) = d.span.and_then(|s| s.source) else {
        return;
    };
    match usize::try_from(at).ok().and_then(|at| sources.get(at)) {
        Some(file) => d.source = Some(file.clone()),
        None => {
            d.span = None;
            d.fixes.clear();
        }
    }
}

/// Clears the mark [`locate`] left on `d`; whether it had it.
pub(crate) fn unmark(d: &mut Diagnostic) -> bool {
    d.span
        .as_mut()
        .is_some_and(|span| span.source.take().is_some())
}

/// Finishes the diagnostics of `report`: notes which are in what a plugin
/// brought in, and keeps one of those that are the same (a doc comment may
/// be on several pages).
pub(crate) fn settle(report: &mut BuildReport) {
    let parsed = report.parsed;
    let mut kept: Vec<Diagnostic> = Vec::with_capacity(report.diagnostics.len());
    let mut brought_in = HashSet::new();
    let mut seen = HashMap::new();
    for (i, mut d) in std::mem::take(&mut report.diagnostics)
        .into_iter()
        .enumerate()
    {
        let brought = unmark(&mut d);
        let key = serde_json::to_string(&d).ok();
        if let Some(earlier) = key.as_ref().and_then(|key| seen.get(key)) {
            if !brought {
                brought_in.remove(earlier);
            }
            if i < parsed {
                report.parsed -= 1;
            }
            continue;
        }
        if brought {
            brought_in.insert(kept.len());
        }
        if let Some(key) = key {
            seen.insert(key, kept.len());
        }
        kept.push(d);
    }
    report.diagnostics = kept;
    report.brought_in = brought_in;
}
