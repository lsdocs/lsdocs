//! `lsdocs lint`: the project's lint findings and parser problems, at their
//! own severity. The build runs up to render (see
//! [`BuildOptions::output`]), so findings in text that hooks parse (doc
//! comments) are included.

use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use clap::ValueEnum;
use lsdocs_config::Overrides;
use lsdocs_host::{BuildOptions, BuildReport};
use lsdocs_plugin_sdk::protocol::{Diagnostic, Severity};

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
    let report = lsdocs_host::build(&config, &root, &super::builtins(), &build)
        .await
        .map_err(|e| e.to_string())?;
    let items = selected(reported(&report), &paths, &source_dir);
    print(&report, &items, options.format);
    summarize(&items);
    Ok(exit_code(&items, options.level))
}

/// The lint findings and the parser problems of `report`, sorted by file,
/// then position, then rule.
pub(crate) fn reported(report: &BuildReport) -> Vec<&Diagnostic> {
    let parsed = report.parser_diagnostics();
    let mut items: Vec<&Diagnostic> = parsed
        .iter()
        .chain(report.diagnostics[parsed.len()..].iter().filter(|d| d.lint))
        .collect();
    items.sort_by(|a, b| {
        let key = |d: &Diagnostic| (d.source.clone(), d.span.map(|s| s.start), d.code.clone());
        key(a).cmp(&key(b))
    });
    items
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
pub(crate) fn print(report: &BuildReport, items: &[&Diagnostic], format: Format) {
    match format {
        Format::Text => {
            for d in items {
                println!("{}", report.format_diagnostic(d));
            }
        }
        Format::Json => {
            let list: Vec<serde_json::Value> = items.iter().map(|d| json(report, d)).collect();
            println!("{}", serde_json::Value::Array(list));
        }
    }
}

/// One item as `rst-linter --format json` writes it.
fn json(report: &BuildReport, d: &Diagnostic) -> serde_json::Value {
    let (line, column) = report.position(d).unwrap_or_default();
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
        "path": d.source.as_deref().unwrap_or_default(),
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
