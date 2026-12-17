//! Builds `tests/site` (the sample site) and snapshots every output file.
//!
//! After an intended change to the output, update the snapshots with
//! `nur snapshots` and review the diff.

// These tests build sites with the built-in plugins.
#![cfg(all(
    feature = "extras",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "sphinx-addons",
    feature = "transform-highlight",
    feature = "transform-links",
    feature = "transform-nav",
    feature = "transform-toc"
))]
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn sample_site() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/site")
}

fn files(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if entry.file_type().unwrap().is_dir() {
            files(&entry.path(), &rel, out);
        } else {
            out.push((rel, entry.path()));
        }
    }
}

/// `rel` without the content hash of a theme asset's name
/// (`_lsdocs/plain.1a2b3c4d.css` is `_lsdocs/plain.css`).
fn unhashed(rel: &str) -> String {
    let Some(asset) = rel.strip_prefix("_lsdocs/") else {
        return rel.to_owned();
    };
    let parts: Vec<&str> = asset.split('.').collect();
    let hashed = |part: &&str| part.len() == 8 && part.bytes().all(|b| b.is_ascii_hexdigit());
    let kept: Vec<&str> = parts.iter().filter(|p| !hashed(p)).copied().collect();
    format!("_lsdocs/{}", kept.join("."))
}

#[test]
fn sample_site_output() {
    let out = std::env::temp_dir().join(format!("lsdocs-sample-site-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let config = sample_site().join("lsdocs.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .args(["build", "--config"])
        .arg(&config)
        // An absolute output dir replaces the config's relative one.
        .arg("--output-dir")
        .arg(&out)
        // Leave no cache in the source tree.
        .arg("--no-cache")
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    // The one warning expected: `reference/rst.rst` shows how a directive
    // no plugin handles is displayed.
    let expected = "warning[unhandled-directive]: reference/rst.rst:44:1: no plugin handles the directive `mermaid`";
    let rest = stderr.replacen(expected, "", 1);
    assert!(
        stderr.contains(expected) && !rest.contains("warning") && !rest.contains("error"),
        "the sample site should build with only the expected warning:\n{stderr}"
    );

    let mut built = Vec::new();
    files(&out, "", &mut built);
    // Theme assets' names carry a hash of their contents.
    let names: Vec<_> = built.iter().map(|(rel, _)| unhashed(rel)).collect();
    assert_eq!(
        names,
        [
            "_lsdocs/plain.css",
            "genindex.html",
            "guide/configuration.html",
            "guide/getting-started.html",
            "guide/myst.html",
            "img/logo.svg",
            "index.html",
            "reference/cli.html",
            "reference/rst.html",
            "reference/sphinx.html",
            "sitemap.xml",
        ]
    );

    for (rel, path) in &built {
        let source = sample_site().join("docs").join(rel);
        if rel.ends_with(".html") || rel == "sitemap.xml" {
            let text = std::fs::read_to_string(path).unwrap();
            insta::assert_snapshot!(rel.replace('/', "__"), text);
        } else if rel.starts_with("_lsdocs/") {
            assert!(
                built.iter().any(|(page, path)| page.ends_with(".html")
                    && std::fs::read_to_string(path)
                        .unwrap()
                        .contains(rel.as_str())),
                "no page links to {rel}"
            );
        } else {
            assert_eq!(
                std::fs::read(path).unwrap(),
                std::fs::read(&source).unwrap(),
                "asset {rel} should be copied unchanged"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn shapes_lists_writers_readers_and_shapes() {
    let config = sample_site().join("lsdocs.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .args(["shapes", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains(
            "nav-headings\n  writes: nav/headings \"string\"\n  reads:  nav/tree \"string\"\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("html-assets\n  reads:  html/render {\"record\":{\"kind\":{\"enum\":[\"css\",\"js\"]},\"path\":\"output-path\"}}\n"),
        "{stdout}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .args(["shapes", "--rust", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("pub enum HtmlAssetsKind {\n    #[serde(rename = \"css\")]\n    Css,"),
        "{stdout}"
    );
}

/// The sample site lints clean but for `mermaid`, there to show how a
/// directive no plugin handles renders. Another finding is either a page
/// to fix or a false positive in the linter (#63).
#[test]
fn sample_site_lints_clean() {
    let config = sample_site().join("lsdocs.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .args(["lint", "--no-cache", "-c"])
        .arg(&config)
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        out,
        "warning[unhandled-directive]: reference/rst.rst:44:1: no plugin handles the directive `mermaid`\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
