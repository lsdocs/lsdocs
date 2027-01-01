//! End-to-end builds of pages with icons and a site's own admonitions
//! (the `extras` plugin), through the `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-python",
    feature = "extras",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "sphinx-addons",
    feature = "transform-links",
    feature = "transform-nav",
    feature = "transform-toc"
))]
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");

const PLUGINS: [(&str, &str); 9] = [
    ("markdown", "parser-myst"),
    ("rst", "parser-rst"),
    ("sphinx", "sphinx-addons"),
    ("extras", "extras"),
    ("python", "apidoc-python"),
    ("toc", "transform-toc"),
    ("links", "transform-links"),
    ("nav", "transform-nav"),
    ("html", "render-html"),
];

/// A file's SVG, a square or a wide one.
const SQUARE: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><path d="M1 1h6v6H1z"/></svg>"#;
const WIDE: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 8"><path d="M2 2h9v3H2z"/></svg>"#;

const MARKDOWN: &str = "\
# Home

An icon {ii}`material/library`, one with a title {ii}`in Rust <simple/rust>` and a
file {ii}`img/shape.svg`.

(shelf)=
## {ii}`material/library` The shelf

See {ref}`shelf` and {ref}`desk`.
";

const RST: &str = "\
Second
======

An icon :ii:`material/library`.

.. _desk:

:ii:`octicons/book-16` The desk
-------------------------------

See :ref:`shelf`.

.. py:automodule:: pkg
";

/// A project in a directory of its own, removed when dropped.
struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    /// A project of `files` with the built-in plugins but `without`.
    fn new(without: &[&str], files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-icons-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let project = Self(dir);
        for (path, text) in files {
            project.write(path, text);
        }
        project.plugins(without, |builtin| format!("builtin = \"{builtin}\"\n"));
        project.write(
            ".config/lsdocs/python/settings.toml",
            "paths = [\"src/pkg\"]\ndoc_style = \"google\"\n",
        );
        project.write("src/pkg/__init__.py", "");
        project
    }

    /// Two pages, in Markdown and reStructuredText, and a module, all with
    /// icons.
    fn with_icons() -> Self {
        let project = Self::new(
            &[],
            &[
                ("docs/index.md", MARKDOWN),
                ("docs/second.rst", RST),
                ("img/shape.svg", SQUARE),
            ],
        );
        project.write(
            "src/pkg/__init__.py",
            "\"\"\"A package :ii:`fontawesome/solid/star`.\"\"\"\n",
        );
        project
    }

    /// Writes `lsdocs.toml`, each plugin started as `how` says of its name.
    fn plugins(&self, without: &[&str], how: impl Fn(&str) -> String) {
        let plugins: String = PLUGINS
            .iter()
            .filter(|(_, builtin)| !without.contains(builtin))
            .map(|(name, builtin)| format!("[[plugins]]\nname = \"{name}\"\n{}\n", how(builtin)))
            .collect();
        self.write("lsdocs.toml", &plugins);
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Sets the settings of `extras`.
    fn extras(&self, text: &str) {
        self.write(".config/lsdocs/extras/settings.toml", text);
    }

    /// Builds the project: whether it succeeded, and what it said.
    fn run(&self) -> (bool, String) {
        let output = Command::new(LSDOCS)
            .args(["build", "--config"])
            .arg(self.0.join("lsdocs.toml"))
            .env_remove("LSDOCS_LOG")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), stderr)
    }

    /// Builds the project, which must succeed without a warning.
    fn build(&self) {
        let (success, stderr) = self.run();
        assert!(success && !stderr.contains("warning"), "{stderr}");
    }

    /// A page of the output.
    fn page(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("site").join(name)).unwrap()
    }

    /// The name and the text of the icons' stylesheet, which there must be
    /// one of.
    fn stylesheet(&self) -> (String, String) {
        let files: Vec<PathBuf> = std::fs::read_dir(self.0.join("site/_assets"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1, "{files:?}");
        let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
        (name, std::fs::read_to_string(&files[0]).unwrap())
    }

    /// Every file of the output by path.
    fn output(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, root, out);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_string_lossy();
                    out.insert(name.replace('\\', "/"), std::fs::read(&path).unwrap());
                }
            }
        }
        let root = self.0.join("site");
        let mut out = BTreeMap::new();
        walk(&root, &root, &mut out);
        out
    }
}

/// The icon of `variable` in a page, without a title.
fn icon(variable: &str) -> String {
    format!(
        "<span class=\"lsd-ii\" style=\"--lsd-ii: var({variable}); --lsd-ii-ratio: 1\" aria-hidden=\"true\"></span>"
    )
}

/// The part of `page` from `start` to the next `end`.
fn part<'a>(page: &'a str, start: &str, end: &str) -> &'a str {
    assert!(page.contains(start), "no {start}: {page}");
    let rest = &page[page.find(start).unwrap()..];
    &rest[..rest.find(end).unwrap()]
}

#[test]
fn icons_reach_the_page() {
    let project = Project::with_icons();
    project.build();
    let (home, second) = (project.page("index.html"), project.page("second.html"));
    let (name, css) = project.stylesheet();

    let library = icon("--lsd-ii-material-library");
    assert!(home.contains(&format!("An icon {library}, one")), "{home}");
    assert!(home.contains("role=\"img\" aria-label=\"in Rust\" title=\"in Rust\""));
    assert!(part(&home, "<h2", "</h2>").contains(&library), "{home}");
    assert!(second.contains(&format!("An icon {library}.")), "{second}");
    assert!(part(&second, "<h2", "</h2>").contains(&icon("--lsd-ii-octicons-book-16")));
    // In a doc comment.
    assert!(
        second.contains("A package <span class=\"lsd-ii\""),
        "{second}"
    );

    for page in [&home, &second] {
        let link = format!("<link rel=\"stylesheet\" href=\"_assets/{name}\">");
        assert_eq!(page.matches(&link).count(), 1, "{page}");
    }
    // After the theme's stylesheets.
    let icons = home.find("href=\"_assets/");
    let last_theme = home
        .match_indices("<link rel=\"stylesheet\" href=\"_lsdocs/")
        .last();
    assert!(last_theme.unwrap().0 < icons.unwrap(), "{home}");
    for variable in [
        "--lsd-ii-material-library",
        "--lsd-ii-simple-rust",
        "--lsd-ii-octicons-book-16",
        "--lsd-ii-fontawesome-solid-star",
        "--lsd-ii-file-shape-",
    ] {
        assert_eq!(css.matches(&format!("  {variable}")).count(), 1, "{css}");
    }
    assert!(css.contains("CC-BY-4.0"), "{css}");

    // The names are in no title, link, table of contents or search result.
    let search = project.page("_lsdocs/search.json");
    assert!(
        search.contains("The shelf") && search.contains("The desk"),
        "{search}"
    );
    for text in [&home, &second, &search] {
        for name in ["material/library", "octicons/book-16", "simple/rust"] {
            assert!(!text.contains(name), "{name}: {text}");
        }
    }
    for (page, id, title) in [
        (&second, "index.html#shelf", "The shelf"),
        (&home, "second.html#desk", "The desk"),
    ] {
        let link = part(page, &format!("href=\"{id}\""), "</a>");
        assert_eq!(link.rsplit('>').next().unwrap().trim(), title, "{link}");
    }
}

#[test]
fn a_changed_svg_is_rebuilt() {
    let project = Project::with_icons();
    project.build();
    let (name, css) = project.stylesheet();
    assert!(css.contains("M1 1h6v6H1z"), "{css}");

    // Nothing changed: the same files.
    let before = project.output();
    project.build();
    assert_eq!(before, project.output());

    project.write("img/shape.svg", WIDE);
    project.build();
    let (new_name, css) = project.stylesheet();
    assert_ne!(name, new_name);
    assert!(css.contains("M2 2h9v3H2z") && !css.contains("M1 1h6v6H1z"));
    let home = project.page("index.html");
    assert!(home.contains(&new_name) && home.contains("--lsd-ii-ratio: 2\""));

    std::fs::remove_file(project.0.join("img/shape.svg")).unwrap();
    let (success, stderr) = project.run();
    assert!(success, "{stderr}");
    assert!(
        stderr.contains("warning[unknown-icon]") && stderr.contains("img/shape.svg"),
        "{stderr}"
    );
}

const ADMONITIONS: &str = r##"
[admonitions.reading-list]
icon = "material/library"
color = "#2b9b46"

[admonitions.note]
override = true
title = "Aside"
icon = "img/shape.svg"

[admonitions.seealso]
override = true
title = "More"

[admonitions.versionadded]
override = true
title = "Ignored"
color = "teal"
"##;

/// The same admonitions in both markups, and an alert.
const MARKDOWN_ADMONITIONS: &str = "\
# Home

```{reading-list}
:collapsible: open

One.
```

```{note}
:collapsible:

Two.
```

```{seealso}
Three.
```

```{versionadded} 1.2
Four.
```

> [!NOTE]
> Five.
";

const RST_ADMONITIONS: &str = "\
Home
====

.. reading-list::
   :collapsible: open

   One.

.. note:: Two.
   :collapsible:

.. seealso:: Three.

.. versionadded:: 1.2
   Four.

.. py:automodule:: pkg
";

/// Checks what [`ADMONITIONS`] makes of the admonitions of `page`.
fn check_admonitions(page: &str) {
    let admonition = |start: &str| part(page, start, "</p>\n</d").to_owned();
    let list = admonition("<details class=\"lsd-admonition\" data-kind=\"reading-list\" open>");
    assert!(list.contains(">Reading list</summary>") && list.contains("One."));
    let note = admonition("<details class=\"lsd-admonition\" data-kind=\"note\">");
    assert!(note.contains(">Aside</summary>") && note.contains("Two."));
    let more = admonition("<div class=\"lsd-admonition\" data-kind=\"seealso\">");
    assert!(more.contains(">More</p>") && more.contains("Three."));
    // The title of this one is the version, whatever the settings say.
    let added = admonition("<div class=\"lsd-admonition\" data-kind=\"versionadded\">");
    assert!(added.contains("1.2") && added.contains("Four."), "{added}");
    assert!(!page.contains("Ignored"), "{page}");
}

#[test]
fn custom_admonitions() {
    let project = |without: &[&str], files: &[(&str, &str)]| {
        let project = Project::new(without, files);
        project.write("img/shape.svg", SQUARE);
        project.write(
            "src/pkg/__init__.py",
            "\"\"\"A package.\n\nNote:\n    Six.\n\n.. reading-list::\n\n   Seven.\n\"\"\"\n",
        );
        project.extras(ADMONITIONS);
        project.build();
        let (_, css) = project.stylesheet();
        for rule in [
            "[data-kind=\"reading-list\"] {\n  --lsd-kind: #2b9b46;\n  \
             --lsd-kind-icon: var(--lsd-ii-material-library);\n}",
            "[data-kind=\"note\"] {\n  --lsd-kind-icon: var(--lsd-ii-file-shape-",
            "[data-kind=\"versionadded\"] {\n  --lsd-kind: teal;\n}",
        ] {
            assert!(css.contains(rule), "{rule}: {css}");
        }
        project
    };
    let markdown = ("docs/index.md", MARKDOWN_ADMONITIONS);

    let both = project(&[], &[markdown, ("docs/second.rst", RST_ADMONITIONS)]);
    let (home, second) = (both.page("index.html"), both.page("second.html"));
    check_admonitions(&home);
    check_admonitions(&second);
    // The alert, and the note of a doc comment.
    for (page, text) in [(&home, "Five."), (&second, "Six.")] {
        let note = part(
            page,
            "<div class=\"lsd-admonition\" data-kind=\"note\">",
            "</div>",
        );
        assert!(note.contains(">Aside</p>") && note.contains(text), "{note}");
    }
    assert!(second.contains("Seven."), "{second}");

    let one = project(&["parser-rst", "apidoc-python"], &[markdown]);
    check_admonitions(&one.page("index.html"));
    let one = project(&["parser-myst"], &[("docs/index.rst", RST_ADMONITIONS)]);
    check_admonitions(&one.page("index.html"));
}

#[test]
fn a_taken_admonition_fails_the_build() {
    let project = Project::new(&[], &[("docs/index.md", "# Home\n")]);
    for (name, message) in [
        ("note", "override = true"),
        ("versionadded", "override = true"),
        // No admonition, so nothing to override.
        ("figure", "is defined by both"),
    ] {
        project.extras(&format!("[admonitions.{name}]\n"));
        let (success, stderr) = project.run();
        assert!(!success, "{name}: {stderr}");
        assert!(
            stderr.contains(name) && stderr.contains(message),
            "{stderr}"
        );
    }
}

#[test]
fn icons_out_of_process() {
    let project = Project::with_icons();
    project.extras("[admonitions.note]\noverride = true\nicon = \"material/library\"\n");
    project.write(
        "docs/index.md",
        &format!("{MARKDOWN}\n> [!NOTE]\n> Here.\n"),
    );
    project.build();
    let in_process = project.output();

    let external = Project::with_icons();
    external.extras("[admonitions.note]\noverride = true\nicon = \"material/library\"\n");
    external.write(
        "docs/index.md",
        &format!("{MARKDOWN}\n> [!NOTE]\n> Here.\n"),
    );
    external.plugins(&[], |builtin| {
        format!("command = ['{LSDOCS}', 'plugin-test', '{builtin}']\n")
    });
    external.build();
    let out = external.output();
    assert_eq!(
        in_process.keys().collect::<Vec<_>>(),
        out.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in &in_process {
        assert!(out[path] == *bytes, "{path} differs");
    }
}
