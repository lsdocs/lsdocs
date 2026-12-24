//! `lsdocs lint`: lint findings and parser problems, their exit codes,
//! and `--fix`.

#![cfg(all(
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "transform-links"
))]
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");

const CONFIG: &str = "\
[[plugins]]
name = \"rst\"
builtin = \"parser-rst\"

[[plugins]]
name = \"md\"
builtin = \"parser-myst\"

[[plugins]]
name = \"links\"
builtin = \"transform-links\"

[[plugins]]
name = \"html\"
builtin = \"render-html\"
";

/// A fresh project with [`CONFIG`] and the given files under `docs/`.
fn project(label: &str, files: &[(&str, &str)]) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lsdocs-lint-{}-{label}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("lsdocs.toml"), CONFIG).unwrap();
    for (path, text) in files {
        let path = dir.join("docs").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

/// Runs `lsdocs` in `dir`.
fn lsdocs(dir: &Path, args: &[&str]) -> Output {
    Command::new(LSDOCS)
        .args(args)
        .current_dir(dir)
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

const TRAILING: &str = "Title\n=====\n\nText  \n";

#[test]
fn lint_lists_findings_and_fails() {
    let dir = project("lists", &[("index.rst", TRAILING)]);
    let output = lsdocs(&dir, &["lint"]);
    let out = stdout(&output);
    assert!(
        out.lines()
            .any(|l| l.starts_with("warning[trailing-whitespace]: index.rst:4:5: ")),
        "{out}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(code(&output), 1);
    assert!(!dir.join("site").exists());
}

#[test]
fn level_error_passes_warnings() {
    let dir = project("level", &[("index.rst", TRAILING)]);
    let output = lsdocs(&dir, &["lint", "--level", "error"]);
    assert!(stdout(&output).contains("warning[trailing-whitespace]"));
    assert_eq!(code(&output), 0);
}

#[test]
fn parser_problems_are_reported() {
    let dir = project("parser", &[("index.rst", "Text :nosuchrole:`x`.\n")]);
    let output = lsdocs(&dir, &["lint"]);
    let out = stdout(&output);
    assert!(out.contains("Unknown interpreted text role"), "{out}");
    assert_eq!(code(&output), 1);
}

#[cfg(feature = "apidoc-python")]
#[test]
fn doc_comment_problems_are_reported() {
    let dir = project(
        "doc-comments",
        &[("index.rst", "API\n===\n\n.. py:auto-module:: m\n")],
    );
    let config = format!("{CONFIG}\n[[plugins]]\nname = \"api\"\nbuiltin = \"apidoc-python\"\n");
    std::fs::write(dir.join("lsdocs.toml"), config).unwrap();
    std::fs::create_dir_all(dir.join(".config/lsdocs/api")).unwrap();
    std::fs::write(
        dir.join(".config/lsdocs/api/settings.toml"),
        "paths = [\"m.py\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("m.py"), "\"\"\"Text :nosuchrole:`x`.\"\"\"\n").unwrap();
    // The second run reuses the first one's results.
    for _ in 0..2 {
        let output = lsdocs(&dir, &["lint"]);
        let out = stdout(&output);
        assert!(out.contains("m.py:1:"), "{out}");
        assert!(out.contains("Unknown interpreted text role"), "{out}");
        assert_eq!(code(&output), 1);
    }
    // Limited to the pages, they are left out.
    let output = lsdocs(&dir, &["lint", "docs"]);
    assert_eq!(stdout(&output), "");
}

/// Broken references in doc comments are build problems, as those on pages.
#[cfg(feature = "apidoc-python")]
#[test]
fn doc_comment_build_problems_are_not_reported() {
    let dir = project(
        "doc-comment-build",
        &[("index.rst", "API\n===\n\n.. py:auto-module:: m\n")],
    );
    let config = format!("{CONFIG}\n[[plugins]]\nname = \"api\"\nbuiltin = \"apidoc-python\"\n");
    std::fs::write(dir.join("lsdocs.toml"), config).unwrap();
    std::fs::create_dir_all(dir.join(".config/lsdocs/api")).unwrap();
    std::fs::write(
        dir.join(".config/lsdocs/api/settings.toml"),
        "paths = [\"m.py\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("m.py"), "\"\"\"See :py:func:`gone`.\"\"\"\n").unwrap();
    let output = lsdocs(&dir, &["lint"]);
    assert_eq!(stdout(&output), "");
    assert_eq!(code(&output), 0);
    let build = lsdocs(&dir, &["build"]);
    let stderr = String::from_utf8_lossy(&build.stderr).into_owned();
    assert!(stderr.contains("m.py:1:8: no target for"), "{stderr}");
}

#[test]
fn build_problems_are_not_reported() {
    let dir = project(
        "build-problems",
        &[
            ("index.rst", "Title\n=====\n\nText\n"),
            ("a.md", "# A\n\n[Gone](missing.md)\n"),
        ],
    );
    let output = lsdocs(&dir, &["lint"]);
    assert_eq!(stdout(&output), "");
    assert_eq!(code(&output), 0);
    let build = lsdocs(&dir, &["build"]);
    assert!(String::from_utf8_lossy(&build.stderr).contains("broken-link"));
}

#[test]
fn paths_limit_output() {
    let dir = project("paths", &[("index.rst", TRAILING), ("sub/b.rst", TRAILING)]);
    for arg in ["docs/sub", "./docs/sub/"] {
        let out = stdout(&lsdocs(&dir, &["lint", arg]));
        assert!(out.contains("sub/b.rst:4:5"), "{arg}: {out}");
        assert!(!out.contains("index.rst"), "{arg}: {out}");
    }
    let out = stdout(&lsdocs(&dir, &["lint", "docs/index.rst"]));
    assert!(
        out.contains("index.rst:4:5") && !out.contains("sub/b.rst"),
        "{out}"
    );
}

#[test]
fn json_output() {
    let dir = project("json", &[("index.rst", TRAILING)]);
    let output = lsdocs(&dir, &["lint", "--format", "json"]);
    let items: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    let item = &items[0];
    assert_eq!(item["path"], "docs/index.rst");
    assert_eq!(item["line"], 4);
    assert_eq!(item["column"], 5);
    assert_eq!(item["severity"], "warning");
    assert_eq!(item["rule"], "trailing-whitespace");
    assert_eq!(item["fixes"][0]["safe"], true);
    assert_eq!(
        item["fixes"][0]["edits"][0],
        serde_json::json!({"start": 17, "end": 19, "text": ""})
    );
    assert_eq!(code(&output), 1);
}

#[test]
fn config_error_exits_2() {
    let dir = project("config-error", &[("index.rst", TRAILING)]);
    std::fs::write(
        dir.join("lsdocs.toml"),
        "[[plugins]]\nname = \"x\"\nbuiltin = \"nope\"\n",
    )
    .unwrap();
    let output = lsdocs(&dir, &["lint"]);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("nope"), "{log}");
    assert_eq!(code(&output), 2);
}

#[test]
fn fix_rewrites_safe_findings() {
    let dir = project("fix", &[("index.rst", "Title\n=====\n\nText  \nMore\t\n")]);
    let output = lsdocs(&dir, &["lint", "--fix"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("docs/index.rst")).unwrap(),
        "Title\n=====\n\nText\nMore\n"
    );
    assert_eq!(stdout(&output), "");
    assert_eq!(code(&output), 0);
}

#[test]
fn fix_leaves_unsafe_fixes() {
    let text = "Steps:\n- one\n- two\n";
    let dir = project("fix-unsafe", &[("index.rst", text)]);
    let output = lsdocs(&dir, &["lint", "--fix"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("docs/index.rst")).unwrap(),
        text
    );
    assert!(
        stdout(&output).contains("list-in-paragraph"),
        "{}",
        stdout(&output)
    );
    assert_eq!(code(&output), 1);
}

#[test]
fn fix_only_touches_selected_paths() {
    let dir = project(
        "fix-paths",
        &[("index.rst", TRAILING), ("sub/b.rst", TRAILING)],
    );
    lsdocs(&dir, &["lint", "--fix", "docs/sub"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("docs/index.rst")).unwrap(),
        TRAILING
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("docs/sub/b.rst")).unwrap(),
        "Title\n=====\n\nText\n"
    );
}

#[test]
fn unknown_directives_are_reported() {
    let dir = project(
        "unknown-directive",
        &[("index.rst", ".. nosuch::\n\nText\n")],
    );
    let output = lsdocs(&dir, &["lint"]);
    let out = stdout(&output);
    assert!(out.contains("unhandled-directive"), "{out}");
    assert_eq!(code(&output), 1);
}

#[test]
fn fix_keeps_config_problems() {
    let dir = project("fix-config", &[("index.rst", TRAILING)]);
    std::fs::write(dir.join("rst-linter.toml"), "nosuchkey = 1\n").unwrap();
    let output = lsdocs(&dir, &["lint", "--fix"]);
    let out = stdout(&output);
    assert!(out.contains("unknown key `nosuchkey`"), "{out}");
    assert_eq!(code(&output), 1);
}

#[test]
fn json_paths_are_relative_to_the_current_directory() {
    let dir = project("json-paths", &[("sub/b.rst", TRAILING)]);
    let output = lsdocs(&dir, &["lint", "--format", "json"]);
    let items: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(items[0]["path"], "docs/sub/b.rst");
    let output = lsdocs(
        &dir.join("docs"),
        &["lint", "-c", "../lsdocs.toml", "--format", "json"],
    );
    let items: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(items[0]["path"], "sub/b.rst");
}
