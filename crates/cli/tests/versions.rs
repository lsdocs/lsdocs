//! End-to-end: `lsdocs build version`, with the `versions` plugin building
//! each version into its own folder of one output folder.

#![cfg(all(feature = "versions", feature = "parser-myst", feature = "render-html"))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");

fn write(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A project with `index.md` and `guide/a.md`, rendered to HTML, with
/// the `versions` builtin configured as `versions` (`Some`) or not.
fn project(tag: &str, versions: Option<&str>) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("lsdocs-test-{}-versions-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut config = String::from("[project]\nname = \"Mine\"\n");
    let mut plugins = vec![("markdown", "parser-myst")];
    if let Some(name) = versions {
        plugins.push((name, "versions"));
    }
    plugins.push(("html", "render-html"));
    for (name, builtin) in plugins {
        config.push_str(&format!(
            "\n[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n"
        ));
    }
    write(&root.join("lsdocs.toml"), config);
    write(&root.join("docs/index.md"), "# Home\n\nSee the guide.\n");
    write(&root.join("docs/guide/a.md"), "# A\n\nA page.\n");
    root
}

fn lsdocs(root: &Path, args: &[&str]) -> Output {
    let config = root.join("lsdocs.toml");
    Command::new(LSDOCS)
        .arg("build")
        .arg("-c")
        .arg(&config)
        .args(args)
        .env_remove("LSDOCS_LOG")
        .env_remove("LSDOCS_VERSION")
        .env_remove("LSDOCS_BASE_URL")
        .env_remove("READTHEDOCS_CANONICAL_URL")
        .output()
        .unwrap()
}

fn ok(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn list(root: &Path) -> serde_json::Value {
    serde_json::from_str(&read(root.join("site/versions.json"))).unwrap()
}

/// Every file under `dir`, by path relative to it, with its content.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn build_version_writes_the_version_folder() {
    let root = project("folder", Some("versions"));
    ok(&lsdocs(
        &root,
        &["-W", "version", "2.1", "--alias", "latest", "--default"],
    ));
    let site = root.join("site");
    assert!(site.join("2.1/index.html").is_file());
    assert!(site.join("2.1/guide/a.html").is_file());
    assert!(!site.join("guide").exists());
    assert_eq!(
        list(&root),
        serde_json::json!([{"version": "2.1", "title": "2.1", "aliases": ["latest"]}])
    );
    assert!(read(site.join("latest/index.html")).contains("url=../2.1/index.html"));
    assert!(read(site.join("latest/guide/a.html")).contains("url=../../2.1/guide/a.html"));
    assert!(read(site.join("index.html")).contains("url=2.1/index.html"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn options_work_after_the_subcommand() {
    let root = project("after", Some("versions"));
    ok(&lsdocs(
        &root,
        &[
            "version",
            "2.1",
            "-W",
            "--no-cache",
            "--output-dir",
            "out",
            "--format",
            "html",
        ],
    ));
    assert!(root.join("out/2.1/index.html").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn second_version_keeps_the_first() {
    let root = project("second", Some("versions"));
    ok(&lsdocs(&root, &["version", "2.1", "--alias", "latest"]));
    let first = tree(&root.join("site/2.1"));
    ok(&lsdocs(&root, &["version", "2.2", "--alias", "latest"]));
    assert_eq!(
        list(&root),
        serde_json::json!([
            {"version": "2.2", "title": "2.2", "aliases": ["latest"]},
            {"version": "2.1", "title": "2.1", "aliases": []},
        ])
    );
    assert_eq!(tree(&root.join("site/2.1")), first);
    assert!(read(root.join("site/latest/index.html")).contains("url=../2.2/index.html"));
    ok(&lsdocs(&root, &["version", "2.1"]));
    let versions: Vec<_> = list(&root)
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["version"].clone())
        .collect();
    assert_eq!(versions, ["2.2", "2.1"]);
    assert!(root.join("site/2.2/index.html").is_file());
    assert!(read(root.join("site/latest/index.html")).contains("url=../2.2/index.html"));
    let _ = std::fs::remove_dir_all(&root);
}

/// A rebuild of a version without `--alias` or `--default` keeps both,
/// with or without the cache of the earlier build (a fresh checkout).
fn a_rebuild_keeps(tag: &str, fresh: bool) {
    let root = project(tag, Some("versions"));
    ok(&lsdocs(
        &root,
        &["version", "2.1", "--alias", "latest", "--default"],
    ));
    if fresh {
        std::fs::remove_dir_all(root.join(".lsdocs-cache")).unwrap();
    }
    ok(&lsdocs(&root, &["version", "2.1"]));
    assert_eq!(
        list(&root),
        serde_json::json!([{"version": "2.1", "title": "2.1", "aliases": ["latest"]}])
    );
    let site = root.join("site");
    assert!(read(site.join("latest/guide/a.html")).contains("url=../../2.1/guide/a.html"));
    assert!(read(site.join("index.html")).contains("url=2.1/index.html"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_rebuild_keeps_alias_and_default() {
    a_rebuild_keeps("keep", false);
}

#[test]
fn a_fresh_rebuild_keeps_alias_and_default() {
    a_rebuild_keeps("keep-fresh", true);
}

#[test]
fn a_version_named_like_an_alias_fails() {
    let root = project("named-alias", Some("versions"));
    ok(&lsdocs(&root, &["version", "2.1", "--alias", "latest"]));
    let first = tree(&root.join("site"));
    let output = lsdocs(&root, &["version", "latest"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is an alias of 2.1"), "{stderr}");
    assert_eq!(tree(&root.join("site")), first);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_symlinked_version_folder_is_left_alone() {
    let root = project("symlinked", Some("versions"));
    ok(&lsdocs(&root, &["version", "2.1"]));
    let site = root.join("site");
    std::os::unix::fs::symlink(site.join("2.1"), site.join("next")).unwrap();
    let first = tree(&site.join("2.1"));
    let output = lsdocs(&root, &["version", "next"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is a symlink"), "{stderr}");
    assert_eq!(tree(&site.join("2.1")), first);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn version_without_the_plugin_fails() {
    let root = project("without", None);
    let output = lsdocs(&root, &["version", "2.1"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no configured plugin builds versions"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn version_with_graph_fails() {
    let root = project("graph", Some("versions"));
    let output = lsdocs(&root, &["--graph", "version", "2.1"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--graph"), "{stderr}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_replacement_plugin_gets_the_request() {
    let root = project("renamed", Some("my-versions"));
    ok(&lsdocs(&root, &["version", "2.1", "--alias", "latest"]));
    assert!(root.join("site/latest/index.html").is_file());
    let _ = std::fs::remove_dir_all(&root);
}
