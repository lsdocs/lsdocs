//! `lsdocs lint`: the project's lint findings and parser problems, at their
//! own severity. The build runs up to render (see
//! [`BuildOptions::output`]), so findings in text that hooks parse (doc
//! comments) are included.

use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use clap::ValueEnum;
use lsdocs_config::Overrides;
use lsdocs_host::{BuildOptions, BuildReport, Session};
use lsdocs_plugin_sdk::protocol::{Diagnostic, Fix, Severity};

/// The most passes `--fix` makes: a fix can expose another finding.
pub(crate) const PASSES: usize = 5;

/// How findings are printed.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Format {
    /// One line each, as a build prints diagnostics.
    Text,
    /// A JSON array, as `rst-linter --format json` prints it.
    Json,
}

/// The least severity that fails the run.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Level {
    /// Errors only.
    Error,
    /// Warnings and errors.
    Warning,
    /// Info and above.
    Info,
    /// Anything.
    Hint,
}

/// What `lsdocs lint` was asked to do.
#[derive(Debug)]
pub(crate) struct Options {
    /// The config file.
    pub config: PathBuf,
    /// Overrides of the config (`--source-dir`).
    pub overrides: Overrides,
    /// Reuse and store results in the build cache.
    pub cache: bool,
    /// Files and directories whose findings are printed; all if empty.
    pub paths: Vec<PathBuf>,
    /// Apply safe fixes, in passes (see [`PASSES`]).
    pub fix: bool,
    /// How to print.
    pub format: Format,
    /// The least severity that fails the run.
    pub level: Level,
}

/// Runs `lsdocs lint`: exit code 1 when a printed item is at or above
/// `level`, 0 when none is, 2 when the build fails.
pub(crate) async fn run(options: Options) -> ExitCode {
    match lint(&options).await {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

async fn lint(options: &Options) -> Result<ExitCode, String> {
    let config = super::load_config(&options.config, options.overrides.clone())?;
    let root = super::project_root(&options.config);
    let source_dir =
        clean(&std::path::absolute(root.join(&config.source_dir)).map_err(|e| e.to_string())?);
    let paths = options
        .paths
        .iter()
        .map(|p| std::path::absolute(p).map(|p| clean(&p)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let build = BuildOptions {
        cache: options.cache,
        output: false,
    };
    let builtins = super::builtins();
    // Fix passes store nothing in the cache: a re-parse in the same plugin
    // process can lack problems a plugin reports once per process, and the
    // listing below must not replay that.
    let passes_build = BuildOptions {
        cache: build.cache && !options.fix,
        output: false,
    };
    let mut session = Session::start(config.clone(), &root, &builtins, &passes_build)
        .await
        .map_err(|e| e.to_string())?;
    let result = passes(&mut session, options, &paths, &source_dir).await;
    session.stop().await;
    let (mut report, fixed) = result?;
    if fixed > 0 {
        tracing::info!("fixed {fixed} file(s)");
        // Plugins report some problems once per process (parser-rst, a
        // settings file's): list from fresh ones, as a plain run would.
        let mut session = Session::start(config, &root, &builtins, &build)
            .await
            .map_err(|e| e.to_string())?;
        let result = session.build().await.map_err(|e| e.to_string());
        session.stop().await;
        report = result?;
    }
    let items = selected(reported(&report), &paths, &source_dir);
    print(&report, &items, options.format, &source_dir);
    summarize(&items);
    Ok(exit_code(&items, options.level))
}

/// Builds; with `--fix`, applies the safe fixes of the selected items and
/// builds again, until a pass changes no file or after [`PASSES`] passes.
/// Returns the last build's report and the number of files fixed.
async fn passes(
    session: &mut Session,
    options: &Options,
    paths: &[PathBuf],
    source_dir: &Path,
) -> Result<(BuildReport, usize), String> {
    let mut fixed = 0;
    let mut pass = 0;
    loop {
        pass += 1;
        let report = session.build().await.map_err(|e| e.to_string())?;
        if !options.fix || pass > PASSES {
            return Ok((report, fixed));
        }
        let items = selected(reported(&report), paths, source_dir);
        let mut written = 0;
        for (source, fixes) in fixes_by_file(&report, &items) {
            let Some(text) = report.source_text(source) else {
                continue;
            };
            let (new, applied) = apply(text, &fixes);
            if applied == 0 {
                continue;
            }
            match write_fixed(&source_dir.join(source), text, &new)
                .map_err(|e| format!("{source}: {e}"))?
            {
                Written::Done => written += 1,
                Written::Changed => {
                    tracing::warn!("{source}: changed since it was linted; not fixed");
                }
                Written::Same => {}
            }
        }
        if written == 0 {
            return Ok((report, fixed));
        }
        fixed += written;
    }
}

/// The first safe fix of each item, by the document it is in. Only the
/// project's own documents (relative sources that were parsed) are
/// included: never a doc comment's source file.
pub(crate) fn fixes_by_file<'a>(
    report: &BuildReport,
    items: &[&'a Diagnostic],
) -> std::collections::BTreeMap<&'a str, Vec<&'a Fix>> {
    let mut out: std::collections::BTreeMap<&str, Vec<&Fix>> = std::collections::BTreeMap::new();
    for d in items {
        let Some(source) = d.source.as_deref() else {
            continue;
        };
        if Path::new(source).is_absolute() || report.source_text(source).is_none() {
            continue;
        }
        if let Some(fix) = d.fixes.iter().find(|f| f.safe) {
            out.entry(source).or_default().push(fix);
        }
    }
    out
}

/// `text` with `fixes` applied, in order, skipping any fix that overlaps
/// one applied before it or has an edit off the text (past its end, or
/// inside a character), and the number of fixes applied.
pub(crate) fn apply(text: &str, fixes: &[&Fix]) -> (String, usize) {
    let mut taken: Vec<(usize, usize, &str)> = Vec::new();
    let mut applied = 0;
    for fix in fixes {
        let edits: Vec<(usize, usize, &str)> = fix
            .edits
            .iter()
            .map(|e| (e.span.start as usize, e.span.end as usize, e.text.as_str()))
            .collect();
        let fits = edits.iter().enumerate().all(|(i, &(start, end, _))| {
            start <= end
                && end <= text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(end)
                && !taken
                    .iter()
                    .chain(&edits[..i])
                    .any(|&(s, e, _)| overlaps((start, end), (s, e)))
        });
        if fits {
            taken.extend(edits);
            applied += 1;
        }
    }
    taken.sort_by_key(|&(start, end, _)| (start, end));
    let mut out = text.to_owned();
    for &(start, end, new) in taken.iter().rev() {
        out.replace_range(start..end, new);
    }
    (out, applied)
}

/// Whether two byte ranges share a byte, or start at the same place (two
/// insertions there would be applied in no defined order).
fn overlaps(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 == b.0 || (a.0 < b.1 && b.0 < a.1)
}

/// What [`write_fixed`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// Wrote the fixed text.
    Done,
    /// Wrote nothing: the file no longer holds the text the build parsed
    /// (edited, deleted, or no longer UTF-8).
    Changed,
    /// Wrote nothing: the fixes change nothing.
    Same,
}

/// Writes `new` to `path` if it differs from `parsed`, the text the build
/// parsed, and the file still holds `parsed`.
pub(crate) fn write_fixed(path: &Path, parsed: &str, new: &str) -> std::io::Result<Written> {
    if new == parsed {
        return Ok(Written::Same);
    }
    if std::fs::read_to_string(path).ok().as_deref() != Some(parsed) {
        return Ok(Written::Changed);
    }
    std::fs::write(path, new)?;
    Ok(Written::Done)
}

/// The lint findings and the parser problems of `report`, sorted by file,
/// then position, then rule.
pub(crate) fn reported(report: &BuildReport) -> Vec<&Diagnostic> {
    let parsed = report.parser_diagnostics();
    let mut items: Vec<&Diagnostic> = parsed
        .iter()
        .chain(
            report.diagnostics[parsed.len()..]
                .iter()
                .filter(|d| d.lint || is_unhandled(d)),
        )
        .collect();
    items.sort_by(|a, b| {
        let key = |d: &Diagnostic| (d.source.clone(), d.span.map(|s| s.start), d.code.clone());
        key(a).cmp(&key(b))
    });
    items
}

/// Whether `d` is the host's report of a directive or role no plugin
/// handled: a parser problem, though reported after the hooks (which may
/// handle it).
fn is_unhandled(d: &Diagnostic) -> bool {
    d.code
        .as_deref()
        .is_some_and(|c| c.starts_with("unhandled-"))
}

/// `path` with `.` dropped and `..` taking off the part before it.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The file a diagnostic is in: its `source`, if absolute (a doc
/// comment's file), or else under `source_dir`.
pub(crate) fn file_of(d: &Diagnostic, source_dir: &Path) -> Option<PathBuf> {
    let source = Path::new(d.source.as_deref()?);
    Some(if source.is_absolute() {
        clean(source)
    } else {
        clean(&source_dir.join(source))
    })
}

/// The `items` in one of `paths` (absolute and clean): the file itself or
/// a directory holding it. All of them when `paths` is empty.
pub(crate) fn selected<'a>(
    items: Vec<&'a Diagnostic>,
    paths: &[PathBuf],
    source_dir: &Path,
) -> Vec<&'a Diagnostic> {
    if paths.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|d| {
            file_of(d, source_dir).is_some_and(|file| paths.iter().any(|p| file.starts_with(p)))
        })
        .collect()
}

fn severity_name(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
        Severity::Hint => "hint",
    }
}

/// Prints `items` to stdout.
pub(crate) fn print(
    report: &BuildReport,
    items: &[&Diagnostic],
    format: Format,
    source_dir: &Path,
) {
    match format {
        Format::Text => {
            for d in items {
                println!("{}", report.format_diagnostic(d));
            }
        }
        Format::Json => {
            let list: Vec<serde_json::Value> =
                items.iter().map(|d| json(report, d, source_dir)).collect();
            println!("{}", serde_json::Value::Array(list));
        }
    }
}

/// `d`'s file as `rst-linter` names it: relative to the current directory
/// when under it (with `/`), else absolute.
fn shown_path(d: &Diagnostic, source_dir: &Path) -> String {
    let Some(file) = file_of(d, source_dir) else {
        return String::new();
    };
    let cwd = std::env::current_dir().ok().map(|c| clean(&c));
    match cwd.as_deref().and_then(|c| file.strip_prefix(c).ok()) {
        Some(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        None => file.to_string_lossy().into_owned(),
    }
}

/// One item as `rst-linter --format json` writes it.
fn json(report: &BuildReport, d: &Diagnostic, source_dir: &Path) -> serde_json::Value {
    // From 1, as rst-linter's: a problem with no place (a file that is
    // not UTF-8) is at the start of its file.
    let (line, column) = report.position(d).unwrap_or((1, 1));
    let fixes: Vec<serde_json::Value> = d
        .fixes
        .iter()
        .map(|f| {
            serde_json::json!({
                "message": f.message,
                "safe": f.safe,
                "edits": f.edits.iter().map(|e| serde_json::json!({
                    "start": e.span.start, "end": e.span.end, "text": e.text,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::json!({
        "path": shown_path(d, source_dir),
        "line": line,
        "column": column,
        "severity": severity_name(d.severity),
        "rule": d.code.as_deref().unwrap_or("parser"),
        "message": d.message,
        "fixes": fixes,
    })
}

/// Logs one line counting `items` (at info level, so `-q` hides it).
fn summarize(items: &[&Diagnostic]) {
    let files: std::collections::BTreeSet<_> = items.iter().map(|d| &d.source).collect();
    let fixable = items
        .iter()
        .filter(|d| d.fixes.iter().any(|f| f.safe))
        .count();
    tracing::info!(
        "{} finding(s) in {} file(s), {fixable} fixable with --fix",
        items.len(),
        files.len()
    );
}

/// 1 when an item is at or above `level`, else 0.
pub(crate) fn exit_code(items: &[&Diagnostic], level: Level) -> ExitCode {
    let rank = |s: Severity| match s {
        Severity::Error => 0,
        Severity::Warning => 1,
        Severity::Info => 2,
        Severity::Hint => 3,
    };
    let worst = match level {
        Level::Error => 0,
        Level::Warning => 1,
        Level::Info => 2,
        Level::Hint => 3,
    };
    if items.iter().any(|d| rank(d.severity) <= worst) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use lsdocs_plugin_sdk::protocol::doctree::Span;
    use lsdocs_plugin_sdk::protocol::{Fix, TextEdit};

    use super::*;

    fn fix(start: u32, end: u32, text: &str) -> Fix {
        Fix {
            message: "f".into(),
            edits: vec![TextEdit {
                span: Span::new(start, end),
                text: text.into(),
            }],
            safe: true,
        }
    }

    #[test]
    fn apply_skips_overlaps() {
        let (a, b, c) = (fix(1, 3, "X"), fix(2, 4, "Y"), fix(4, 5, ""));
        assert_eq!(apply("abcdef", &[&a, &b, &c]), ("aXdf".to_owned(), 2));
    }

    #[test]
    fn apply_skips_edits_off_the_text() {
        let (a, b) = (fix(4, 9, ""), fix(1, 2, "")); // past the end
        assert_eq!(apply("abcd", &[&a, &b]), ("acd".to_owned(), 1));
        let c = fix(1, 2, ""); // inside a two-byte character
        assert_eq!(apply("\u{e9}x", &[&c]), ("\u{e9}x".to_owned(), 0));
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("lsdocs-lint-unit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("a.rst")
    }

    #[test]
    fn apply_skips_a_fix_whose_own_edits_overlap() {
        let mut both = fix(1, 3, "X");
        both.edits.push(TextEdit {
            span: Span::new(2, 4),
            text: "Y".into(),
        });
        let after = fix(5, 6, "");
        assert_eq!(apply("abcdef", &[&both, &after]), ("abcde".to_owned(), 1));
    }

    #[test]
    fn json_positions_start_at_one() {
        let d = Diagnostic {
            source: Some("a.rst".into()),
            message: "file is not valid UTF-8".into(),
            ..Diagnostic::default()
        };
        let item = json(&BuildReport::default(), &d, Path::new("/docs"));
        assert_eq!(
            (item["line"].clone(), item["column"].clone()),
            (1.into(), 1.into())
        );
    }

    #[test]
    fn fix_skips_missing_and_unreadable_files() {
        let path = temp("missing");
        assert_eq!(
            write_fixed(&path, "a  \n", "a\n").unwrap(),
            Written::Changed
        );
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert_eq!(
            write_fixed(&path, "a  \n", "a\n").unwrap(),
            Written::Changed
        );
    }

    #[test]
    fn fix_skips_changed_files() {
        let path = temp("changed");
        std::fs::write(&path, "edited since\n").unwrap();
        assert_eq!(
            write_fixed(&path, "parsed  \n", "parsed\n").unwrap(),
            Written::Changed
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited since\n");
        std::fs::write(&path, "parsed  \n").unwrap();
        assert_eq!(
            write_fixed(&path, "parsed  \n", "parsed\n").unwrap(),
            Written::Done
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "parsed\n");
        assert_eq!(
            write_fixed(&path, "parsed\n", "parsed\n").unwrap(),
            Written::Same
        );
    }

    #[test]
    fn fix_never_edits_outside_the_source_dir() {
        let outside = std::env::temp_dir().join("lib.rs");
        let d = Diagnostic {
            source: Some(outside.to_string_lossy().into_owned()),
            fixes: vec![fix(0, 1, "")],
            lint: true,
            ..Diagnostic::default()
        };
        let unknown = Diagnostic {
            source: Some("not-parsed.rst".into()),
            ..d.clone()
        };
        let report = BuildReport::default();
        assert!(fixes_by_file(&report, &[&d, &unknown]).is_empty());
    }
}
