//! Builds `tests/site` (the sample site) as a LaTeX book, alone and beside
//! the website.
//!
//! After an intended change to the output, update the snapshots with
//! `nur snapshots` and review the diff.

// These tests build sites with the built-in plugins.
#![cfg(all(
    feature = "extras",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "render-latex",
    feature = "sphinx-addons",
    feature = "transform-highlight",
    feature = "transform-links",
    feature = "transform-nav",
    feature = "transform-toc"
))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn sample_site() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/site")
}

/// An empty directory of its own for the test `name`.
fn directory(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("latex")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The files below `dir`, by their paths from it. None if it is not there.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(at) = dirs.pop() {
        for entry in std::fs::read_dir(at).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_string_lossy();
                out.insert(name.replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

/// Runs `lsdocs build` with `args` on the project `config`, whose output
/// goes to the folder `site` of the directory given back, and `site-latex`.
fn build(config: &Path, out: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .args(["build", "--config"])
        .arg(config)
        .arg("--output-dir")
        .arg(out.join("site"))
        .args(args)
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{stderr}");
    stderr
}

/// Builds the sample site. No cache is left in the source tree.
fn build_sample(out: &Path, args: &[&str]) -> String {
    let args = [&["--no-cache"], args].concat();
    build(&sample_site().join("lsdocs.toml"), out, &args)
}

#[test]
fn sample_site_as_latex() {
    let out = directory("sample");
    let log = build_sample(&out, &["--format", "latex"]);
    let problems: Vec<&str> = log.lines().filter(|l| l.starts_with("warning")).collect();
    assert_eq!(
        problems,
        [
            "warning[unhandled-directive]: reference/rst.rst:44:1: no plugin handles the directive `mermaid`",
            "warning[raw-html]: guide/configuration.md:27:1: raw HTML is not in the LaTeX output (`warn_raw = false` turns this warning off)",
        ]
    );
    assert!(!out.join("site").exists());
    let built = files(&out.join("site-latex"));
    let names: Vec<&str> = built.keys().map(String::as_str).collect();
    insta::assert_snapshot!("files", names.join("\n"));
    for (name, bytes) in &built {
        // The renderer's own tests are for how things look.
        if name.ends_with(".tex") {
            let text = std::str::from_utf8(bytes).unwrap();
            insta::assert_snapshot!(name.replace('/', "__"), text);
        }
    }
}

#[test]
fn both_at_once_are_as_each_alone() {
    let dirs = ["both", "html", "latex"].map(directory);
    let [both, html, latex] = [&dirs[0], &dirs[1], &dirs[2]];
    std::thread::scope(|scope| {
        scope.spawn(|| build_sample(both, &["--format", "html,latex"]));
        // HTML is what a build without `--format` makes, and all of it.
        scope.spawn(|| build_sample(html, &[]));
        scope.spawn(|| build_sample(latex, &["--format", "latex"]));
    });
    assert!(!html.join("site-latex").exists());
    for (alone, folder) in [(html, "site"), (latex, "site-latex")] {
        let [alone, both] = [alone, both].map(|dir| files(&dir.join(folder)));
        assert!(!alone.is_empty());
        assert!(alone == both, "{folder} differs");
    }
}

/// A project with the plugins that a book needs.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = directory(name);
    let plugins = [
        "parser-rst",
        "sphinx-addons",
        "transform-links",
        "transform-nav",
        "render-html",
        "render-latex",
    ];
    let config: String = plugins
        .iter()
        .map(|p| format!("[[plugins]]\nname = \"{p}\"\nbuiltin = \"{p}\"\n\n"))
        .collect();
    std::fs::write(dir.join("lsdocs.toml"), config).unwrap();
    for (name, text) in files {
        let path = dir.join("docs").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

#[test]
fn toctrees_are_the_book() {
    let dir = project(
        "toctrees",
        &[
            (
                "index.rst",
                "Home\n====\n\n.. toctree::\n   :caption: First part\n\n   b\n   a\n   Elsewhere <https://e.org>\n\n\
             .. toctree::\n   :hidden:\n\n   sub/index\n",
            ),
            ("a.rst", "A\n=\n"),
            ("b.rst", "B\n=\n"),
            ("sub/index.rst", "Sub\n===\n\n.. toctree::\n\n   z\n   y\n"),
            ("sub/y.rst", "Y\n=\n"),
            ("sub/z.rst", "Z\n=\n"),
        ],
    );
    let config = dir.join("lsdocs.toml");
    build(&config, &dir, &["--format", "latex"]);
    let built = files(&dir.join("site-latex"));
    let main = built
        .iter()
        .find(|(name, _)| !name.contains('/') && name.ends_with(".tex"));
    let main = std::str::from_utf8(main.unwrap().1).unwrap();
    insta::assert_snapshot!("toctrees", main.split_once("\\mainmatter\n").unwrap().1);
    let home = std::str::from_utf8(&built["pages/index.rst.tex"]).unwrap();
    assert!(
        home.contains("\\lsdhref{https://e.org}{Elsewhere}"),
        "{home}"
    );
}

#[test]
fn a_second_build_is_from_the_cache() {
    let dir = project(
        "cache",
        &[("index.rst", "Home\n====\n"), ("a.rst", "A\n=\n")],
    );
    let config = dir.join("lsdocs.toml");
    let args = ["--format", "latex"];
    let log = build(&config, &dir, &args);
    assert!(!log.contains("from the cache"), "{log}");
    let first = files(&dir.join("site-latex"));
    let log = build(&config, &dir, &args);
    assert_eq!(files(&dir.join("site-latex")), first);
    assert!(log.contains(" result(s) from the cache"), "{log}");
}

/// Compiles the sample site's book in both engines, with the TeX on `PATH`
/// (`nur test latex`). The renderer's own repository compiles all that a
/// page can have in it.
#[test]
#[ignore = "needs TeX"]
fn sample_site_compiles() {
    let out = directory("compile");
    build_sample(&out, &["--format", "latex"]);
    let compile = |engine: &str| {
        let output = Command::new("latexmk")
            .args([engine, "-interaction=nonstopmode", "-halt-on-error"])
            .arg(format!("-output-directory=out{engine}"))
            .arg("lsdocs-sample.tex")
            .current_dir(out.join("site-latex"))
            // So that no line of the log is cut.
            .env("max_print_line", "10000")
            .output()
            .expect("latexmk runs: install TinyTeX or TeX Live");
        let log = out.join(format!("site-latex/out{engine}/lsdocs-sample.log"));
        let log = String::from_utf8_lossy(&std::fs::read(log).unwrap()).into_owned();
        assert!(output.status.success(), "{engine}:\n{log}");
        for problem in [
            "Missing character",
            "undefined references",
            "Overfull \\vbox",
        ] {
            assert!(!log.contains(problem), "{engine}: {problem}\n{log}");
        }
    };
    std::thread::scope(|scope| {
        scope.spawn(|| compile("-xelatex"));
        scope.spawn(|| compile("-lualatex"));
    });
}
