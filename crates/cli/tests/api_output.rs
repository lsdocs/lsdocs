//! End-to-end builds of pages with API items: their markup, and where the
//! table of contents lists them, through the `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-python",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "transform-highlight",
    feature = "transform-links",
    feature = "transform-toc"
))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const SHAPES: &str = r#""""Shapes."""


class Point:
    """A point."""


class Circle:
    """A circle."""

    def move(self, to: Point) -> None:
        """Move it."""
"#;

/// A directory, removed when dropped.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The page made of `text`, in a project with the package `shapes`, and what
/// the build says.
fn build(text: &str) -> (String, String) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = Dir(std::env::temp_dir().join(format!(
        "lsdocs-test-output-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    let _ = std::fs::remove_dir_all(&dir.0);
    let config: String = [
        ("markdown", "parser-myst"),
        ("rst", "parser-rst"),
        ("api", "apidoc-python"),
        ("toc", "transform-toc"),
        ("highlight", "transform-highlight"),
        ("links", "transform-links"),
        ("html", "render-html"),
    ]
    .iter()
    .map(|(name, builtin)| format!("[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n\n"))
    .collect();
    for (path, text) in [
        ("lsdocs.toml", config.as_str()),
        (".config/lsdocs/api/settings.toml", "paths = [\"shapes\"]\n"),
        ("shapes/__init__.py", SHAPES),
        ("docs/index.md", text),
    ] {
        let path = dir.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .args(["build", "--config"])
        .arg(dir.0.join("lsdocs.toml"))
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{stderr}");
    let page = std::fs::read_to_string(dir.0.join("site/index.html")).unwrap();
    (page, stderr)
}

/// What is in the first `<{open}` of `page`, up to the next `</{close}>`.
fn between<'a>(page: &'a str, open: &str, close: &str) -> &'a str {
    let Some((_, rest)) = page.split_once(&format!("<{open}")) else {
        panic!("no {open}: {page}");
    };
    rest.split_once(&format!("</{close}>")).unwrap().0
}

/// Where each entry of the table of contents beside `page` leads, after how
/// many lists it is in. The bar above the list of an item's members, which
/// links to the item once more, is no entry.
fn toc(page: &str) -> Vec<(usize, &str)> {
    let mut depth = 0;
    let mut in_bar = false;
    let mut out = Vec::new();
    for tag in between(page, "nav class=\"lsd-toc-sidebar\"", "nav").split('<') {
        if tag.starts_with("div class=\"lsd-tier-bar\"") {
            in_bar = true;
        } else if in_bar {
            in_bar = !tag.starts_with("/div");
        } else if tag.starts_with("ul") {
            depth += 1;
        } else if tag.starts_with("/ul") {
            depth -= 1;
        } else if let Some(link) = tag.strip_prefix("a href=\"#") {
            out.push((depth, link.split('"').next().unwrap()));
        }
    }
    out
}

/// The items of `page` that can be linked to, after how many they are in.
fn items(page: &str) -> Vec<(usize, &str)> {
    // Whether each `div` that is open is an item.
    let mut open: Vec<bool> = Vec::new();
    let mut out = Vec::new();
    for tag in between(page, "article", "article").split('<') {
        if tag.starts_with("div") {
            let depth = open.iter().filter(|&&is_item| is_item).count();
            let item = tag.strip_prefix("div class=\"lsd-api-item\"");
            open.push(item.is_some());
            if let Some(id) = item.and_then(|item| item.strip_prefix(" id=\"")) {
                out.push((depth, id.split('"').next().unwrap()));
            }
        } else if tag.starts_with("/div") {
            open.pop().unwrap();
        }
    }
    out
}

#[test]
fn a_page_of_items_only() {
    let (page, said) = build("```{py:function} draw(what)\nDraw it.\n```\n");
    assert!(!said.contains("warning"), "{said}");
    assert_eq!(items(&page), [(0, "py.draw")]);
    assert_eq!(toc(&page), [(1, "py.draw")]);
}

#[test]
fn items_are_nested_in_the_toc() {
    let (page, said) = build("# API\n\n```{py:auto-module} shapes\n```\n");
    assert!(!said.contains("warning"), "{said}");
    let nested = [
        (0, "py.shapes"),
        (1, "py.shapes.Point"),
        (1, "py.shapes.Circle"),
        (2, "py.shapes.Circle.move"),
    ];
    assert_eq!(items(&page), nested);
    let listed: Vec<_> = nested.iter().map(|&(depth, id)| (depth + 1, id)).collect();
    assert_eq!(toc(&page), listed);
    // The names only, without the scope or the signature.
    let entries = between(&page, "nav class=\"lsd-toc-sidebar\"", "nav");
    assert!(entries.contains("</span>move</a>"), "{entries}");
    // An item with members opens them in the menu; one without does not, nor
    // the page's only entry, whose members are shown at once.
    let boxes: Vec<_> = entries
        .split("aria-label=\"Members of ")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(boxes, ["Circle"], "{entries}");
}

#[test]
fn an_item_shown_twice() {
    let directive = "```{py:auto-class} shapes.Circle\n```\n";
    let (page, _) = build(&format!("# API\n\n{directive}\n{directive}"));
    assert_eq!(page.matches("<p>A circle.</p>").count(), 2, "{page}");
    let once = [(0, "py.shapes.Circle"), (1, "py.shapes.Circle.move")];
    assert_eq!(items(&page), once);
    let listed: Vec<_> = once.iter().map(|&(depth, id)| (depth + 1, id)).collect();
    assert_eq!(toc(&page), listed);
}

#[test]
fn types_in_signatures_link() {
    let (page, _) = build("# API\n\n```{py:auto-module} shapes\n```\n");
    let (_, item) = page.split_once("id=\"py.shapes.Circle.move\"").unwrap();
    let signature = between(item, "div class=\"lsd-api-signature\"", "div");
    // Both are there in highlighted code.
    assert!(signature.contains("class=\"hl-"), "{signature}");
    let name = "<span class=\"lsd-api-name\">move</span>";
    assert!(signature.contains(name), "{signature}");
    let link = between(signature, "a href=\"#py.shapes.Point\"", "a");
    let text: String = link
        .split('<')
        .filter_map(|tag| tag.split_once('>'))
        .map(|(_, text)| text)
        .collect();
    assert_eq!(text, "Point", "{signature}");
}
