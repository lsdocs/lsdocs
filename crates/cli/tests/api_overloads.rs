//! End-to-end builds of overloads, each with its signature and its comment,
//! through the `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-clang",
    feature = "apidoc-python",
    feature = "apidoc-typescript",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "transform-links"
))]
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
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
    /// A project of `files` with the API plugin `builtin`, named `api`,
    /// reading `source`.
    fn new(builtin: &str, source: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-overloads-{}-{}",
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
        project.write(
            ".config/lsdocs/api/settings.toml",
            &format!("paths = [\"{source}\"]\n"),
        );
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Builds the project, which must succeed without a warning.
    fn build(&self) {
        let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
            .args(["build", "--config"])
            .arg(self.0.join("lsdocs.toml"))
            .env_remove("LSDOCS_LOG")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(!stderr.contains("warning"), "{stderr}");
    }

    /// A page of the output.
    fn page(&self, name: &str) -> String {
        let path: &Path = &self.0.join("site").join(name);
        std::fs::read_to_string(path).unwrap()
    }
}

/// The text of `html`: each tag, and each run of whitespace, a space.
fn text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Checks that `html` has each of `parts`, in order.
fn in_order(html: &str, parts: &[&str]) {
    let mut rest = html;
    for part in parts {
        assert!(
            rest.contains(part),
            "no {part:?} next in {rest}\n\nof {html}"
        );
        rest = &rest[rest.find(part).unwrap() + part.len()..];
    }
}

/// The text of the page, which has each of `ids` once.
fn shown(project: &Project, ids: &[&str]) -> String {
    project.build();
    let page = project.page("index.html");
    for id in ids {
        let anchor = format!("id=\"{id}\"");
        assert_eq!(page.matches(&anchor).count(), 1, "{id}: {page}");
    }
    text(&page[page.find("<h1").unwrap()..])
}

#[test]
fn cpp_overloads() {
    let source = r"struct Vec {};
/** Moves by steps.
 * \param by How many. */
void move(int by);
/** Moves by a vector.
 * \param v Where to. */
void move(Vec v, bool slow = false);
/** \copydoc move(Vec, bool) */
void go(Vec v);
/** \fn void move(int)
 * Added from elsewhere. */
";
    let page = "# API\n\n{cpp:func}`move`\n\n```{cpp:auto-function} move\n```\n\n```{cpp:auto-function} go\n```\n";
    let project = Project::new(
        "apidoc-clang",
        "src/a.hpp",
        &[("src/a.hpp", source), ("docs/index.md", page)],
    );
    let shown = shown(&project, &["cpp.move", "cpp.go"]);
    in_order(
        &shown,
        &[
            "int by",
            "Moves by steps.",
            "How many.",
            "Vec v",
            "Moves by a vector.",
            "Where to.",
            "go",
            "Moves by a vector.",
            "Where to.",
        ],
    );
    in_order(&shown, &["int by", "Added from elsewhere.", "bool slow"]);
    assert_eq!(shown.matches("Added from elsewhere.").count(), 1, "{shown}");
}

const TYPESCRIPT: &str = "/** Reads text.\n * @param path The file. */\nexport function read(path: string): string;\n\
     /** Reads bytes.\n * @param fd The number. */\nexport function read(fd: number): Uint8Array;\n\
     /** Not shown. */\nexport function read(any: unknown): unknown { return any; }\n\
     export interface Bus {\n/** Any event. */\non(name: string): void;\n/** At the end. */\non(name: 'end', code: number): void;\n}\n";

#[test]
fn typescript_overloads() {
    let page =
        "# API\n\n```{ts:auto-function} io.read\n```\n\n```{ts:auto-interface} io.Bus\n```\n";
    let project = Project::new(
        "apidoc-typescript",
        "src/io.ts",
        &[("src/io.ts", TYPESCRIPT), ("docs/index.md", page)],
    );
    let before = shown(&project, &["ts.io.read", "ts.io.Bus.on"]);
    in_order(
        &before,
        &[
            "path: string",
            "Reads text.",
            "The file.",
            "fd: number",
            "Reads bytes.",
            "The number.",
            "Any event.",
            "code: number",
            "At the end.",
        ],
    );
    for left_out in ["Not shown.", "unknown"] {
        assert!(!before.contains(left_out), "{left_out:?} in {before}");
    }
    // A build after the comment of an overload changed.
    project.write("src/io.ts", &TYPESCRIPT.replace("Reads bytes.", "Raw."));
    let after = shown(&project, &["ts.io.read", "ts.io.Bus.on"]);
    in_order(&after, &["Reads text.", "Raw.", "The number."]);
    assert!(!after.contains("Reads bytes."), "{after}");
}

/// Overloads of a function, and of a constructor, that a package exports
/// from a private module.
#[test]
fn python_overloads() {
    let source = "from typing import overload\n\n\n@overload\ndef _read(path: str) -> str:\n    \"\"\"Reads text.\n\n    :param path: The file.\n    \"\"\"\n\n\n\
                  @overload\ndef _read(fd: int) -> bytes:\n    \"\"\"Reads bytes.\"\"\"\n\n\ndef _read(x):\n    \"\"\"Reads it all.\"\"\"\n\n\n\
                  class Size:\n    \"\"\"A size.\"\"\"\n\n    @overload\n    def __init__(self, side: int):\n        \"\"\"Of a square.\"\"\"\n\n    \
                  @overload\n    def __init__(self, width: int, height: int):\n        \"\"\"Of a box.\"\"\"\n\n    def __init__(self, *sides): ...\n";
    let page = "# API\n\n```{py:auto-function} geo.read\n```\n\n```{py:auto-class} geo.Size\n```\n";
    let project = Project::new(
        "apidoc-python",
        "src/geo",
        &[
            ("src/geo/_io.py", source),
            (
                "src/geo/__init__.py",
                "from ._io import _read as read, Size\n\n__all__ = [\"read\", \"Size\"]\n",
            ),
            ("docs/index.md", page),
        ],
    );
    let shown = shown(&project, &["py.geo.read", "py.geo.Size"]);
    in_order(
        &shown,
        &[
            "Reads it all.",
            "path: str",
            "Reads text.",
            "The file.",
            "fd: int",
            "Reads bytes.",
            "A size.",
            "side: int",
            "Of a square.",
            "width: int",
            "Of a box.",
        ],
    );
    assert!(!shown.contains("sides"), "{shown}");
}
