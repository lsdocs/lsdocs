//! End-to-end builds of the `auto-*` directives: their options, where they
//! may be, and what is reported of the doc comments they show, through the
//! `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-clang",
    feature = "apidoc-lua",
    feature = "apidoc-python",
    feature = "apidoc-rust",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "sphinx-addons",
    feature = "transform-links"
))]
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// A project in a directory of its own, removed when dropped.
struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    /// A project of `files` with the API plugin `builtin`, named `api`, and
    /// its `settings`.
    fn new(builtin: &str, settings: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-directives-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let project = Self(dir);
        for (path, text) in files {
            project.write(path, text);
        }
        let config: String = [
            ("markdown", "parser-myst"),
            ("rst", "parser-rst"),
            ("addons", "sphinx-addons"),
            ("api", builtin),
            ("links", "transform-links"),
            ("html", "render-html"),
        ]
        .iter()
        .map(|(name, builtin)| {
            format!("[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n\n")
        })
        .collect();
        project.write("lsdocs.toml", &config);
        project.write(".config/lsdocs/api/settings.toml", settings);
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Builds the project, which must succeed; what it reports.
    fn build(&self) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
            .args(["build", "--config"])
            .arg(self.0.join("lsdocs.toml"))
            .env_remove("LSDOCS_LOG")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{stderr}");
        stderr
    }

    /// Builds the project, which must succeed without a warning.
    fn build_clean(&self) {
        let stderr = self.build();
        assert!(!stderr.contains("warning"), "{stderr}");
    }

    /// A page of the output.
    fn page(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("site").join(name)).unwrap()
    }
}

/// How many times `html` has `text`. (An item's link to itself is
/// `<a class="lsd-anchor" href="#id">`, any other `<a href="#id">`.)
fn count(html: &str, text: &str) -> usize {
    html.matches(text).count()
}

/// The defaults of one domain hold for its directives alone, and a
/// directive deviates from them.
#[test]
fn defaults_by_domain() {
    let project = Project::new(
        "apidoc-clang",
        "paths = [\"include\"]\ndoc_style = \"plain\"\n\n\
         [auto_directive_defaults.cpp]\nwith-summary = true\ndialect-preset = \"doxygen\"\n",
        &[
            (
                "include/geo.hpp",
                "#pragma once\nnamespace geo {\n/** A shape. */\nstruct Shape {\n\
                 /** Scale it.\n * @param by How much.\n */\nvoid scale(int by);\n};\n}\n",
            ),
            (
                "include/geo.h",
                "/** Draw it.\n * @param at Where.\n */\nvoid geo_draw(int at);\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{cpp:auto-struct} geo::Shape\n```\n",
            ),
            (
                "docs/without.md",
                "# Without\n\n```{cpp:auto-struct} geo::Shape\n:no-summary:\n:dialect-preset: plain\n```\n",
            ),
            ("docs/c.md", "# C\n\n```{c:auto-function} geo_draw\n```\n"),
        ],
    );
    let stderr = project.build();
    let index = project.page("index.html");
    // In the table, and where it is documented.
    assert_eq!(count(&index, "Scale it."), 2, "{index}\n{stderr}");
    assert_eq!(
        count(&index, "<a href=\"#cpp.geo.Shape.scale\""),
        1,
        "{index}"
    );
    assert_eq!(count(&index, "@param"), 0, "{index}");
    let without = project.page("without.html");
    assert_eq!(count(&without, "Scale it."), 1, "{without}");
    assert_eq!(count(&without, "@param by"), 1, "{without}");
    let c = project.page("c.html");
    assert_eq!(count(&c, "@param at"), 1, "{c}");
}

/// An index of a module, whose summary links to where the items are.
#[test]
fn summary_without_members() {
    let project = Project::new(
        "apidoc-python",
        "paths = [\"src/geo.py\"]\n",
        &[
            (
                "src/geo.py",
                "\"\"\"Shapes.\"\"\"\n\n\ndef area(shape):\n    \"\"\"The area.\n\n    More of it.\n    \"\"\"\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{py:auto-module} geo\n:no-members:\n:with-summary:\n```\n",
            ),
            (
                "docs/area.md",
                "# Area\n\n```{py:auto-function} geo.area\n```\n",
            ),
        ],
    );
    project.build_clean();
    let index = project.page("index.html");
    assert_eq!(count(&index, "The area."), 1, "{index}");
    assert_eq!(count(&index, "More of it."), 0, "{index}");
    let link = "href=\"area.html#py.geo.area\"";
    assert_eq!(count(&index, link), 1, "{index}");
}

/// A directive in content left out places nothing: the item is where
/// another directive shows it.
#[test]
fn directive_in_hidden_content() {
    let project = Project::new(
        "apidoc-python",
        "paths = [\"src/geo.py\"]\n",
        &[
            ("src/geo.py", "def area():\n    \"\"\"The area.\"\"\"\n"),
            (
                "docs/index.md",
                "# API\n\n:::{only} never\n```{py:auto-function} geo.area\n```\n:::\n\n{py:func}`geo.area`\n",
            ),
            (
                "docs/shown.md",
                "# Shown\n\n```{py:auto-function} geo.area\n```\n",
            ),
        ],
    );
    project.build_clean();
    let index = project.page("index.html");
    assert_eq!(count(&index, "The area."), 0, "{index}");
    assert_eq!(
        count(&index, "href=\"shown.html#py.geo.area\""),
        1,
        "{index}"
    );
}

/// A Python interpreter: `LSDOCS_PYTHON`, else `python3` or `python`.
fn python() -> Option<String> {
    let candidates = std::env::var("LSDOCS_PYTHON")
        .into_iter()
        .chain(["python3".to_owned(), "python".to_owned()]);
    candidates.into_iter().find(|p| {
        Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    })
}

/// `s` as a TOML basic string.
fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What a page that a plugin generates documents can be referenced.
#[test]
fn directives_in_a_generated_page() {
    let Some(python) = python() else {
        eprintln!("skipped: no Python found");
        return;
    };
    let project = Project::new(
        "apidoc-python",
        "paths = [\"src/geo.py\"]\n",
        &[
            ("src/geo.py", "def area():\n    \"\"\"The area.\"\"\"\n"),
            (
                "docs/index.md",
                "# API\n\n{py:func}`geo.area` {py:func}`by_hand`\n",
            ),
        ],
    );
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/generates_api_page.py");
    let config = std::fs::read_to_string(project.0.join("lsdocs.toml")).unwrap();
    project.write(
        "lsdocs.toml",
        &format!(
            "{config}[[plugins]]\nname = \"made\"\ncommand = [{}, {}]\n",
            toml_string(&python),
            toml_string(&script.to_string_lossy())
        ),
    );
    project.build_clean();
    let (index, made) = (project.page("index.html"), project.page("made.html"));
    assert_eq!(count(&made, "The area."), 1, "{made}");
    for id in ["py.geo.area", "py.by_hand"] {
        assert_eq!(count(&made, &format!("id=\"{id}\"")), 1, "{made}");
        let link = format!("href=\"made.html#{id}\"");
        assert_eq!(count(&index, &link), 1, "{index}");
    }
}

/// A warning about a doc comment points into the source file.
#[test]
fn warning_in_a_doc_comment() {
    let project = Project::new(
        "apidoc-python",
        "paths = [\"src/geo.py\"]\n",
        &[
            (
                "src/geo.py",
                "def area():\n    \"\"\"The area.\n\n    .. py:auto-function:: geo.missing\n    \"\"\"\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{py:auto-function} geo.area\n```\n",
            ),
        ],
    );
    let stderr = project.build().replace('\\', "/");
    assert_eq!(count(&stderr, "warning"), 1, "{stderr}");
    assert!(stderr.contains("src/geo.py:4:5"), "{stderr}");
}

/// Problems in a header's comments are in the header, each reported once
/// however many pages show the comment.
#[test]
fn problems_in_a_header() {
    let project = Project::new(
        "apidoc-clang",
        "paths = [\"inc\"]\nimage_root = \"art\"\n[pages]\nroot = \"api\"\n",
        &[
            (
                "inc/a.h",
                "/** Runs.\n *\n * \\image html pic.png\n *\n * See \\ref nothing.\n */\nvoid run(void);\n",
            ),
            ("art/pic.png", "x"),
            ("docs/index.md", "# One\n\n```{c:auto-function} run\n```\n"),
        ],
    );
    let stderr = project.build();
    assert_eq!(count(&stderr, "warning"), 1, "{stderr}");
    assert!(
        stderr.contains("inc/a.h:5:4: no target for `c:obj` `nothing`"),
        "{stderr}"
    );
    // Its images are shown.
    for page in ["index.html", "api/c/a.h/index.html"] {
        let page = project.page(page);
        assert_eq!(count(&page, "_images/c/pic."), 1, "{page}");
    }
}

/// Methods of one name in several impls are told apart.
#[test]
fn rust_methods_of_one_name() {
    let project = Project::new(
        "apidoc-rust",
        "crates = [\"crate\"]\n",
        &[
            (
                "crate/Cargo.toml",
                "[package]\nname = \"geo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "crate/src/lib.rs",
                "//! Shapes.\n\n/// A length.\npub struct Len<T>(pub T);\n\n\
                 impl Len<u8> {\n    /// From a byte.\n    pub fn get(&self) {}\n}\n\n\
                 impl Len<u16> {\n    /// From two bytes.\n    pub fn get(&self) {}\n}\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{rs:auto-struct} geo::Len\n:with-summary:\n```\n",
            ),
        ],
    );
    project.build_clean();
    let index = project.page("index.html");
    for docs in ["From a byte.", "From two bytes."] {
        assert_eq!(count(&index, docs), 2, "{index}");
    }
    let mut ids: Vec<&str> = index
        .split("id=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .filter(|id| id.contains("get"))
        .collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    for id in &ids {
        assert_eq!(count(&index, &format!("<a href=\"#{id}\"")), 1, "{index}");
    }
    ids.dedup();
    assert_eq!(ids.len(), 2, "{ids:?}");
}

/// Lua from Markdown and reStructuredText, and a problem in a doc comment
/// at its place in the source file.
#[test]
fn lua() {
    let project = Project::new(
        "apidoc-lua",
        "paths = [\"geo.lua\"]\n",
        &[
            (
                "geo.lua",
                "local M = {}\n\n--- A shape.\n---@class Shape\nlocal Shape = {}\n\n\
                 --- Scales it.\n---@param by number How much.\nfunction Shape:scale(by) end\n\n\
                 --- The area, see [this](lua://Missing).\n---@param s Shape\nfunction M.area(s) end\n\n\
                 return M\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{lua:auto-class} Shape\n```\n\n{lua:func}`geo.area`\n",
            ),
            (
                "docs/area.rst",
                "Area\n====\n\n.. lua:auto-function:: geo.area\n\n:lua:meth:`Shape:scale`\n",
            ),
        ],
    );
    let stderr = project.build().replace('\\', "/");
    assert_eq!(count(&stderr, "warning"), 1, "{stderr}");
    assert!(stderr.contains("geo.lua:11:"), "{stderr}");
    assert!(stderr.contains("`Missing`"), "{stderr}");
    let (index, area) = (project.page("index.html"), project.page("area.html"));
    for text in ["A shape.", "Scales it.", "How much."] {
        assert_eq!(count(&index, text), 1, "{index}");
    }
    let link = "href=\"area.html#lua.geo.area\"";
    assert_eq!(count(&index, link), 1, "{index}");
    assert_eq!(count(&area, "The area, see"), 1, "{area}");
    let link = "href=\"index.html#lua.Shape.scale\"";
    assert_eq!(count(&area, link), 1, "{area}");
}
