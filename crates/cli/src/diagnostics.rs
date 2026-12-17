//! Printing a build's diagnostics: lint findings never fail a build, and
//! in an interactive terminal they are summarized.

use std::collections::BTreeSet;
use std::io::IsTerminal;

use lsdocs_host::BuildReport;
use lsdocs_plugin_sdk::protocol::{Diagnostic, Severity};

/// What to print for a build's diagnostics.
#[derive(Debug, Default)]
pub(crate) struct Output {
    /// Lines for stderr, in order.
    pub printed: Vec<String>,
    /// Lint findings logged at debug level only.
    pub debug: Vec<String>,
    /// The lint summary, logged at info level.
    pub summary: Option<String>,
}

/// Whether lint findings are summarized: stderr is a terminal and `CI` is
/// unset.
pub(crate) fn interactive() -> bool {
    std::io::stderr().is_terminal() && std::env::var_os("CI").is_none()
}

/// Whether two diagnostics' spans in the same source overlap.
fn overlaps(a: &Diagnostic, b: &Diagnostic) -> bool {
    match (a.span, b.span) {
        (Some(x), Some(y)) if a.source == b.source => {
            x.start < y.end.max(y.start + 1) && y.start < x.end.max(x.start + 1)
        }
        _ => false,
    }
}

/// What to print. Diagnostics other than lint findings print as they
/// are. Lint findings print at info level: all of them when not
/// `interactive`; otherwise only those overlapping another diagnostic
/// (after it, as context), the rest at debug level plus one summary.
pub(crate) fn output(report: &BuildReport, interactive: bool) -> Output {
    let as_info = |d: &Diagnostic| {
        report.format_diagnostic(&Diagnostic {
            severity: Severity::Info,
            ..d.clone()
        })
    };
    let (lint, build): (Vec<&Diagnostic>, Vec<&Diagnostic>) =
        report.diagnostics.iter().partition(|d| d.lint);
    let mut out = Output::default();
    if !interactive {
        out.printed
            .extend(build.iter().map(|d| report.format_diagnostic(d)));
        out.printed.extend(lint.iter().map(|d| as_info(d)));
        return out;
    }
    let mut shown = BTreeSet::new();
    for d in &build {
        out.printed.push(report.format_diagnostic(d));
        for (i, l) in lint.iter().enumerate() {
            if overlaps(d, l) && shown.insert(i) {
                out.printed.push(as_info(l));
            }
        }
    }
    for (i, l) in lint.iter().enumerate() {
        if !shown.contains(&i) {
            out.debug.push(as_info(l));
        }
    }
    if !lint.is_empty() {
        let files: BTreeSet<_> = lint.iter().map(|d| d.source.as_deref()).collect();
        out.summary = Some(format!(
            "{} lint finding(s) in {} file(s); run `lsdocs lint` to list them",
            lint.len(),
            files.len()
        ));
    }
    out
}

/// Prints a build's diagnostics (see [`output`]).
pub(crate) fn print(report: &BuildReport) {
    let out = output(report, interactive());
    for line in &out.printed {
        eprintln!("{line}");
    }
    for line in &out.debug {
        tracing::debug!("{line}");
    }
    if let Some(summary) = &out.summary {
        tracing::info!("{summary}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsdocs_plugin_sdk::doctree::Span;

    fn diag(source: &str, span: (u32, u32), lint: bool) -> Diagnostic {
        Diagnostic {
            severity: Severity::Warning,
            message: "m".into(),
            source: Some(source.into()),
            span: Some(Span::new(span.0, span.1)),
            code: Some(
                if lint {
                    "trailing-whitespace"
                } else {
                    "broken-link"
                }
                .into(),
            ),
            lint,
            ..Diagnostic::default()
        }
    }

    fn report(diagnostics: Vec<Diagnostic>) -> BuildReport {
        let mut report = BuildReport::default();
        report.diagnostics = diagnostics;
        report
    }

    #[test]
    fn interactive_prints_a_summary() {
        let r = report(vec![
            diag("a.rst", (0, 1), true),
            diag("a.rst", (2, 3), true),
            diag("b.rst", (0, 1), true),
        ]);
        let out = output(&r, true);
        assert!(out.printed.is_empty(), "{:?}", out.printed);
        assert_eq!(
            out.summary.as_deref(),
            Some("3 lint finding(s) in 2 file(s); run `lsdocs lint` to list them")
        );
        let out = output(&r, false);
        assert_eq!(out.printed.len(), 3);
        assert!(
            out.printed.iter().all(|l| l.starts_with("info[")),
            "{:?}",
            out.printed
        );
        assert_eq!(out.summary, None);
    }

    #[test]
    fn overlapping_finding_is_shown() {
        let r = report(vec![
            diag("a.rst", (5, 9), false),
            diag("a.rst", (7, 8), true),
        ]);
        let out = output(&r, true);
        assert_eq!(out.printed.len(), 2, "{:?}", out.printed);
        assert!(out.printed[0].starts_with("warning[broken-link]"));
        assert!(out.printed[1].starts_with("info[trailing-whitespace]"));
        assert!(out.summary.is_some());
    }
}
