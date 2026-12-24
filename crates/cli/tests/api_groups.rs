//! End-to-end builds of API items placed by group (`auto-group`), through
//! the `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-clang",
    feature = "apidoc-python",
    feature = "apidoc-rust",
    feature = "apidoc-typescript",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "transform-links",
    feature = "transform-toc"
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
    /// A project of `files` with the API plugin `builtin`, named `api`.
    fn new(builtin: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-groups-{}-{}",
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
            ("toc", "transform-toc"),
            ("links", "transform-links"),
            ("html", "render-html"),
        ]
        .iter()
        .map(|(name, builtin)| {
            format!("[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n\n")
        })
        .collect();
        project.write("lsdocs.toml", &config);
        project
    }

    /// A Python project: the module `shapes` (`source`), and `files`.
    fn python(source: &str, files: &[(&str, &str)]) -> Self {
        let project = Self::new("apidoc-python", files);
        project.write("src/shapes.py", source);
        project.settings("paths = [\"src/shapes.py\"]\n");
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Sets the API plugin's settings.
    fn settings(&self, text: &str) {
        self.write(".config/lsdocs/api/settings.toml", text);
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

/// The section of `page` with the id `id`, its nested ones included.
fn section<'a>(page: &'a str, id: &str) -> &'a str {
    let open = format!("<section id=\"{id}\"");
    assert!(page.contains(&open), "no {id}: {page}");
    let start = page.find(&open).unwrap();
    let mut depth = 0;
    let mut at = start;
    loop {
        let rest = &page[at..];
        let close = rest.find("</section>").unwrap();
        match rest.find("<section") {
            Some(next) if next < close => {
                depth += 1;
                at += next + "<section".len();
            }
            _ => {
                depth -= 1;
                at += close + "</section>".len();
                if depth == 0 {
                    return &page[start..at];
                }
            }
        }
    }
}

/// The value of every `id` attribute in `page`.
fn ids(page: &str) -> Vec<&str> {
    page.split(" id=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect()
}

/// Checks the page of a module whose doc comment places its group
/// `helpers`, which holds the item `item`, under the heading "Helpers".
fn check_layout(project: &Project, item: &str, other: &str) {
    project.build();
    let page = project.page("index.html");
    let helpers = section(&page, "helpers");
    let count = |text: &str, id: &str| ids(text).iter().filter(|&&i| i == id).count();
    assert!(helpers.contains("<h2>Helpers"), "{helpers}");
    assert!(helpers.contains("These convert."), "{helpers}");
    assert_eq!(count(helpers, item), 1, "{helpers}");
    // The item is shown nowhere else; its text is in the page once.
    assert_eq!(page.matches("Convert to pixels.").count(), 1, "{page}");
    // The members no group holds are listed too, outside the section.
    assert_eq!(count(&page, other), 1, "{page}");
    assert_eq!(count(helpers, other), 0, "{helpers}");
    // In the table of contents (the heading links to itself too).
    assert!(page.contains("<li><a href=\"#helpers\">"), "{page}");
    for tag in [":group:", "@group", "ingroup"] {
        assert!(!page.contains(tag), "{tag}: {page}");
    }
}

#[test]
fn python_module_lays_out_a_group() {
    let project = Project::python(
        "\"\"\"Draw shapes.\n\nHelpers\n-------\n\nThese convert.\n\n.. py:auto-group:: helpers\n\"\"\"\n\n\ndef draw():\n    \"\"\"Draw it.\"\"\"\n\n\ndef to_px(mm):\n    \"\"\"Convert to pixels.\n\n    :group: helpers\n    \"\"\"\n",
        &[(
            "docs/index.md",
            "# API\n\n```{py:auto-module} shapes\n```\n",
        )],
    );
    check_layout(&project, "py.shapes.to_px", "py.shapes.draw");
}

#[test]
fn typescript_module_lays_out_a_group() {
    let project = Project::new(
        "apidoc-typescript",
        &[
            (
                "src/shapes.ts",
                "/**\n * Draw shapes.\n *\n * # Helpers\n *\n * These convert.\n *\n * ```{ts:auto-group} helpers\n * ```\n *\n * @packageDocumentation\n */\n\n/** Draw it. */\nexport function draw(): void {}\n\n/**\n * Convert to pixels.\n * @group helpers\n */\nexport function toPx(mm: number): number { return mm }\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{ts:auto-module} shapes\n```\n",
            ),
        ],
    );
    project.settings("paths = [\"src/shapes.ts\"]\n");
    check_layout(&project, "ts.shapes.toPx", "ts.shapes.draw");
}

#[test]
fn cpp_namespace_lays_out_a_group() {
    let project = Project::new(
        "apidoc-clang",
        &[
            (
                "include/shapes.hpp",
                "#pragma once\n\n/**\n * Draw shapes.\n *\n * # Helpers\n *\n * These convert.\n *\n * ```{cpp:auto-group} helpers\n * ```\n */\nnamespace shapes {\n\n/** Draw it. */\nvoid draw();\n\n/**\n * Convert to pixels.\n * \\ingroup helpers\n */\nint to_px(int mm);\n\n}\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{cpp:auto-namespace} shapes\n```\n",
            ),
        ],
    );
    project.settings("paths = [\"include\"]\n");
    check_layout(&project, "cpp.shapes.to_px", "cpp.shapes.draw");
}

#[test]
fn rust_module_lays_out_a_group() {
    let project = Project::new(
        "apidoc-rust",
        &[
            (
                "crate/Cargo.toml",
                "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "crate/src/lib.rs",
                "//! Draw shapes.\n//!\n//! # Helpers\n//!\n//! These convert.\n//!\n//! ```{rs:auto-group} helpers\n//! ```\n\n/// Draw it.\npub fn draw() {}\n\n/// Convert to pixels.\n///\n/// :group: helpers\npub fn to_px(mm: i32) -> i32 {\n    mm\n}\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{rs:auto-module} shapes\n```\n",
            ),
        ],
    );
    project.settings("crates = [\"crate\"]\n");
    check_layout(&project, "rs.shapes.to_px", "rs.shapes.draw");
}

/// Checks that the group `helpers` shows the overloaded `item`, whose tag
/// is in the comment of one overload, with the comments of both.
fn check_overload(project: &Project, item: &str) {
    project.build();
    let page = project.page("index.html");
    assert!(ids(&page).contains(&item), "{page}");
    for comment in ["Of a number.", "Of a string."] {
        assert_eq!(page.matches(comment).count(), 1, "{page}");
    }
}

#[test]
fn python_overload_tags_its_function() {
    let project = Project::python(
        "from typing import overload\n\n\n@overload\ndef to_px(mm: str) -> int:\n    \"\"\"Of a string.\n\n    :group: helpers\n    \"\"\"\n\n\ndef to_px(mm):\n    \"\"\"Of a number.\"\"\"\n",
        &[("docs/index.md", "```{py:auto-group} helpers\n```\n")],
    );
    check_overload(&project, "py.shapes.to_px");
}

#[test]
fn typescript_overload_tags_its_function() {
    let project = Project::new(
        "apidoc-typescript",
        &[
            (
                "src/shapes.ts",
                "/** Of a number. */\nexport function toPx(mm: number): number;\n/**\n * Of a string.\n * @group helpers\n */\nexport function toPx(mm: string): number;\n",
            ),
            ("docs/index.md", "```{ts:auto-group} helpers\n```\n"),
        ],
    );
    project.settings("paths = [\"src/shapes.ts\"]\n");
    check_overload(&project, "ts.shapes.toPx");
}

#[test]
fn typescript_interface_declared_again_has_all_members() {
    let project = Project::new(
        "apidoc-typescript",
        &[
            (
                "src/shapes.ts",
                "/** A shape. */\nexport interface Shape { width: number }\n/** @group helpers */\nexport interface Shape { height: number }\n/** @internal */\nexport interface Shape { secret: number }\n",
            ),
            ("docs/index.md", "```{ts:auto-group} helpers\n```\n"),
        ],
    );
    project.settings("paths = [\"src/shapes.ts\"]\n");
    project.build();
    let page = project.page("index.html");
    let ids = ids(&page);
    for item in [
        "ts.shapes.Shape",
        "ts.shapes.Shape.width",
        "ts.shapes.Shape.height",
    ] {
        assert!(ids.contains(&item), "{item}: {page}");
    }
    assert!(page.contains("A shape."), "{page}");
    assert!(!page.contains("secret"), "{page}");
}

#[test]
fn cpp_overload_tags_its_function() {
    let project = Project::new(
        "apidoc-clang",
        &[
            (
                "include/shapes.hpp",
                "#pragma once\n\n/** Of a number. */\nint to_px(int mm);\n\n/**\n * Of a string.\n * \\ingroup helpers\n */\nint to_px(const char *mm);\n",
            ),
            ("docs/index.md", "```{cpp:auto-group} helpers\n```\n"),
        ],
    );
    project.settings("paths = [\"include/shapes.hpp\"]\n");
    check_overload(&project, "cpp.to_px");
}

#[cfg(feature = "sphinx-addons")]
#[test]
fn rust_code_in_a_grouped_functions_comment() {
    let project = Project::new(
        "apidoc-rust",
        &[
            (
                "crate/Cargo.toml",
                "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "crate/src/lib.rs",
                "//! Shapes.\n\n/// Draw it.\n///\n/// - ```text\n///   as written\n///   ```\n///\n/// See [`draw`].\n///\n/// ```{code-block}\n/// # hidden_one();\n/// shown_one();\n/// ```\n///\n/// ```ignore (needs a screen)\n/// # hidden_two();\n/// shown_two();\n/// ```\n///\n/// :group: helpers\npub fn draw() {}\n",
            ),
            ("docs/index.md", "```{rs:auto-group} helpers\n```\n"),
        ],
    );
    project.settings("crates = [\"crate\"]\n");
    // For `code-block`.
    let mut config = std::fs::read_to_string(project.0.join("lsdocs.toml")).unwrap();
    config.push_str("[[plugins]]\nname = \"sphinx\"\nbuiltin = \"sphinx-addons\"\n");
    project.write("lsdocs.toml", &config);
    project.build();
    let page = project.page("index.html");
    // The comment is read to its end: the tag, and the link before it.
    assert!(ids(&page).contains(&"rs.shapes.draw"), "{page}");
    assert!(page.contains("href=\"#rs.shapes.draw\""), "{page}");
    assert!(
        page.contains("shown_one") && page.contains("shown_two"),
        "{page}"
    );
    assert!(!page.contains("hidden_"), "{page}");
}

const SHAPES: &str = "\"\"\"Draw shapes.\"\"\"\n\n\ndef to_px(mm):\n    \"\"\"Convert to pixels.\n\n    :group: helpers\n    \"\"\"\n\n\ndef draw():\n    \"\"\"Draw it.\"\"\"\n";

#[test]
fn new_grouped_function_appears_without_a_page_change() {
    let project = Project::python(
        SHAPES,
        &[(
            "docs/index.md",
            "# API\n\n```{py:auto-group} helpers\n```\n",
        )],
    );
    project.build();
    assert!(!ids(&project.page("index.html")).contains(&"py.shapes.to_mm"));
    project.write(
        "src/shapes.py",
        &format!("{SHAPES}\n\ndef to_mm(px):\n    \"\"\"Convert back.\n\n    :group: helpers\n    \"\"\"\n"),
    );
    project.build();
    let page = project.page("index.html");
    let ids = ids(&page);
    for item in ["py.shapes.to_px", "py.shapes.to_mm"] {
        assert!(ids.contains(&item), "{item}: {page}");
    }
    assert!(!ids.contains(&"py.shapes.draw"), "{page}");
}

#[test]
fn untagged_function_leaves_its_group() {
    let project = Project::python(
        &SHAPES.replace("Draw it.", "Draw it.\n\n    :group: helpers\n    "),
        &[(
            "docs/index.md",
            "# API\n\n```{py:auto-group} helpers\n```\n",
        )],
    );
    let shown = || {
        project.build();
        let page = project.page("index.html");
        ["py.shapes.to_px", "py.shapes.draw"].map(|item| ids(&page).contains(&item))
    };
    assert_eq!(shown(), [true, true]);
    project.write("src/shapes.py", SHAPES);
    assert_eq!(shown(), [true, false]);
}

#[test]
fn changed_groups_setting_regroups() {
    let project = Project::python(
        &SHAPES.replace("\n\n    :group: helpers\n    ", ""),
        &[("docs/index.md", "# API\n\n```{py:auto-group} main\n```\n")],
    );
    let group = |pattern: &str| {
        project.settings(&format!(
            "paths = [\"src/shapes.py\"]\n\n[groups]\nmain = [\"{pattern}\"]\n"
        ));
        project.build();
        let page = project.page("index.html");
        ["py.shapes.to_px", "py.shapes.draw"].map(|item| ids(&page).contains(&item))
    };
    assert_eq!(group("shapes.to_*"), [true, false]);
    assert_eq!(group("shapes.draw"), [false, true]);
    assert_eq!(group("shapes.*"), [true, true]);
}

#[test]
fn role_leads_to_the_module_page() {
    // The group's page is first by path, but the module is placed by name.
    let project = Project::python(
        SHAPES,
        &[
            (
                "docs/a.md",
                "# Helpers\n\n```{py:auto-group} helpers\n```\n",
            ),
            ("docs/m.md", "# Guide\n\nSee {py:func}`shapes.to_px`.\n"),
            ("docs/z.md", "# API\n\n```{py:auto-module} shapes\n```\n"),
        ],
    );
    project.build();
    let guide = project.page("m.html");
    assert!(guide.contains("href=\"z.html#py.shapes.to_px\""), "{guide}");
    assert!(project.page("a.html").contains("Convert to pixels."));
    assert!(!ids(&project.page("a.html")).contains(&"py.shapes.to_px"));
}

#[test]
fn no_duplicate_ids() {
    let project = Project::python(
        SHAPES,
        &[(
            "docs/index.md",
            "# API\n\n```{py:auto-group} all\n```\n\n```{py:auto-group} converters\n```\n",
        )],
    );
    project.write(
        "src/shapes.py",
        &SHAPES.replace("\n\n    :group: helpers\n    ", ""),
    );
    project.settings(
        "paths = [\"src/shapes.py\"]\n\n[groups]\nall = [\"shapes.*\"]\nconverters = [\"shapes.to_*\"]\n",
    );
    project.build();
    let page = project.page("index.html");
    assert_eq!(page.matches("Convert to pixels.").count(), 2, "{page}");
    let mut found = ids(&page);
    found.sort_unstable();
    let all = found.len();
    found.dedup();
    assert_eq!(found.len(), all, "{page}");
}
