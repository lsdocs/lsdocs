//! End-to-end builds of projects whose API pages are generated, through the
//! `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-clang",
    feature = "apidoc-lua",
    feature = "apidoc-python",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "sphinx-addons",
    feature = "transform-links",
    feature = "transform-nav"
))]
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output};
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
            "lsdocs-test-pages-{}-{}",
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
            ("nav", "transform-nav"),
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

    fn run(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lsdocs"))
            .args(["build", "--config"])
            .arg(self.0.join("lsdocs.toml"))
            .env_remove("LSDOCS_LOG")
            .output()
            .unwrap()
    }

    /// Builds the project, which must fail; what it reports.
    fn fail(&self) -> String {
        let output = self.run();
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    /// Builds the project, which must succeed without a warning.
    fn build(&self) {
        let output = self.run();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(!stderr.contains("warning"), "{stderr}");
    }

    /// A page of the output.
    fn page(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("site").join(name)).unwrap()
    }

    fn has_page(&self, name: &str) -> bool {
        self.0.join("site").join(name).exists()
    }
}

const PYTHON: &str = "paths = [\"src/geo\"]\n\n[pages]\nroot = \"api\"\nsplit = \"class\"\n";

/// `geo`, with a class and a module `shapes`.
fn geo(settings: &str) -> Project {
    Project::new(
        "apidoc-python",
        settings,
        &[
            (
                "src/geo/__init__.py",
                "\"\"\"Geometry.\"\"\"\nclass Point:\n    \"\"\"A point.\"\"\"\n",
            ),
            (
                "src/geo/shapes.py",
                "\"\"\"The shapes.\"\"\"\nclass Circle:\n    \"\"\"Is round.\"\"\"\n",
            ),
            ("docs/index.md", "# Home\n\n{py:class}`geo.shapes.Circle`\n"),
        ],
    )
}

fn assert_has(html: &str, text: &str) {
    assert!(html.contains(text), "no {text} in {html}");
}

/// Each page is in the navigation, with what is on it.
#[test]
fn pages_for_a_package() {
    let project = geo(PYTHON);
    project.build();
    let home = project.page("index.html");
    // Only the navigation has these.
    for page in ["index", "geo/index", "geo/Point", "geo/shapes/index"] {
        assert_has(&home, &format!("href=\"api/{page}.html\""));
    }
    let circle = "api/geo/shapes/Circle.html#py.geo.shapes.Circle";
    assert_has(&home, &format!("href=\"{circle}\""));
    for (page, text) in [
        ("api/geo/index.html", "Geometry."),
        ("api/geo/Point.html", "A point."),
        ("api/geo/shapes/index.html", "The shapes."),
        ("api/geo/shapes/Circle.html", "id=\"py.geo.shapes.Circle\""),
    ] {
        assert_has(&project.page(page), text);
    }
    // The module only lists the class.
    let shapes = project.page("api/geo/shapes/index.html");
    assert_has(&shapes, "href=\"Circle.html#py.geo.shapes.Circle\"");
    assert!(!shapes.contains("id=\"py.geo.shapes.Circle\""), "{shapes}");
}

/// Navigation that follows the toctree of the home page goes on below the
/// generated index it names.
#[test]
fn pages_below_a_toctree() {
    let project = geo(PYTHON);
    project.write(
        "docs/index.md",
        "# Home\n\n```{toctree}\n:hidden:\n\nguide\napi/index\n```\n",
    );
    project.write("docs/guide.md", "# Guide\n");
    project.build();
    let home = project.page("index.html");
    for page in [
        "guide",
        "api/index",
        "api/geo/index",
        "api/geo/Point",
        "api/geo/shapes/index",
        "api/geo/shapes/Circle",
    ] {
        assert_has(&home, &format!("href=\"{page}.html\""));
    }
}

/// What a later build finds changed, with the results of the one before in
/// the cache: a class, a module, a template and a page written by hand.
#[test]
fn later_builds_see_changes() {
    let project = geo(&format!("{PYTHON}templates = \"templates\"\n"));
    project.write(
        "templates/class.md.jinja",
        "# One {{ item.name }}\n\n{{ auto(item) }}\n",
    );
    project.build();
    assert_has(&project.page("api/geo/Point.html"), "One Point");

    project.write(
        "src/geo/shapes.py",
        "\"\"\"The shapes.\"\"\"\nclass Square:\n    \"\"\"Has corners.\"\"\"\n",
    );
    project.write("docs/index.md", "# Home\n");
    project.build();
    assert_has(&project.page("api/geo/shapes/Square.html"), "Has corners.");
    assert!(!project.has_page("api/geo/shapes/Circle.html"));

    project.write("src/geo/io.py", "\"\"\"Reads and writes.\"\"\"\n");
    project.build();
    assert_has(&project.page("api/geo/io/index.html"), "Reads and writes.");

    project.write(
        "templates/class.md.jinja",
        "# Two {{ item.name }}\n\n{{ auto(item) }}\n",
    );
    project.build();
    assert_has(&project.page("api/geo/Point.html"), "Two Point");

    project.write(
        "docs/api/geo/Point.md",
        "# By hand\n\n```{py:auto-class} geo.Point\n```\n",
    );
    project.build();
    let point = project.page("api/geo/Point.html");
    assert_has(&point, "By hand");
    assert_has(&point, "A point.");
    assert!(!point.contains("Two Point"), "{point}");

    std::fs::remove_file(project.0.join("docs/api/geo/Point.md")).unwrap();
    project.build();
    assert_has(&project.page("api/geo/Point.html"), "Two Point");
}

/// A page written elsewhere is where the links go; the generated one stays.
#[test]
fn links_go_to_a_written_page() {
    let project = geo(PYTHON);
    project.write(
        "docs/round.rst",
        "Round\n=====\n\n.. py:auto-class:: geo.shapes.Circle\n",
    );
    project.build();
    assert_has(
        &project.page("index.html"),
        "href=\"round.html#py.geo.shapes.Circle\"",
    );
    assert_has(&project.page("api/geo/shapes/Circle.html"), "Is round.");
}

/// Two pages at one address are an error that names both, whatever their
/// markup.
#[test]
fn pages_at_one_address() {
    let project = geo(PYTHON);
    project.write("docs/a.md", "# One\n");
    project.write("docs/a.rst", "Two\n===\n");
    let stderr = project.fail();
    assert_has(&stderr, "`a.html` is written by both");
    assert_has(&stderr, "`a.md`");
    assert_has(&stderr, "`a.rst`");
    std::fs::remove_file(project.0.join("docs/a.rst")).unwrap();
    // A file that is copied, too.
    project.write("docs/a.html", "<p>Three</p>");
    let stderr = project.fail();
    assert_has(&stderr, "`a.html` is written by both");
    assert_has(&stderr, "the copied file `a.html`");
    std::fs::remove_file(project.0.join("docs/a.html")).unwrap();

    let config = std::fs::read_to_string(project.0.join("lsdocs.toml")).unwrap();
    let second = "[[plugins]]\nname = \"cc\"\nbuiltin = \"apidoc-clang\"\n\n";
    project.write("lsdocs.toml", &format!("{second}{config}"));
    project.write("include/a.h", "int a(void);\n");
    let settings = "paths = [\"include\"]\n\n[pages]\nroot = \"api\"\n";
    project.write(".config/lsdocs/cc/settings.toml", settings);
    let stderr = project.fail();
    assert_has(
        &stderr,
        "plugin `cc` generated a document at `api/index.md`, which plugin `api` generated too",
    );
    project.write(
        ".config/lsdocs/cc/settings.toml",
        &format!("{settings}markup = \"rst\"\n"),
    );
    assert_has(&project.fail(), "`api/index.html` is written by both");
}

/// The languages of one plugin each have a directory; what a header puts in
/// no namespace is on a page for the header.
#[test]
fn pages_for_c_and_cpp() {
    let project = Project::new(
        "apidoc-clang",
        "paths = [\"include\"]\n\n[pages]\nroot = \"api\"\nsplit = \"class\"\nmarkup = \"rst\"\n",
        &[
            ("include/vec.h", "/// Adds.\nint vec_add(int a, int b);\n"),
            (
                "include/geo.hpp",
                "/// Starts.\nvoid start();\nnamespace geo {\n/// Is round.\nstruct Circle {};\n}\n",
            ),
            (
                "docs/index.md",
                "# Home\n\n{c:func}`vec_add` {cpp:struct}`geo::Circle`\n",
            ),
        ],
    );
    project.build();
    let home = project.page("index.html");
    assert_has(&home, "href=\"api/c/vec.h/index.html#c.vec_add\"");
    assert_has(&home, "href=\"api/cpp/geo/Circle.html#cpp.geo.Circle\"");
    for (page, text) in [
        ("api/c/vec.h/index.html", "Adds."),
        ("api/cpp/geo.hpp/index.html", "Starts."),
        ("api/cpp/geo/Circle.html", "Is round."),
    ] {
        assert_has(&project.page(page), text);
    }
}

/// Another build, with the cache of the first, sees a stub that is added
/// beside a module only read for a re-export.
#[test]
fn stub_added_after_a_build() {
    let project =
        geo("paths = [\"src/geo\"]\n\n[pages]\nroot = \"api\"\ntitle = \"Python *API*\"\n");
    project.write("src/geo/__init__.py", "from ._in.x import area\n");
    project.write(
        "src/geo/_in/x.py",
        "def area():\n    \"\"\"From the module.\"\"\"\n",
    );
    project.build();
    assert_has(&project.page("api/index.html"), "Python *API*");
    assert_has(&project.page("api/geo/index.html"), "From the module.");
    project.write(
        "src/geo/_in/x.pyi",
        "def area():\n    \"\"\"From the stub.\"\"\"\n",
    );
    project.build();
    assert_has(&project.page("api/geo/index.html"), "From the stub.");
}

/// A Lua module that holds a class of another file, and one that is a
/// `---@meta` file.
#[test]
fn pages_for_lua() {
    let project = Project::new(
        "apidoc-lua",
        "paths = [\"lua\"]\n\n[pages]\nroot = \"api\"\nsplit = \"class\"\n",
        &[
            (
                "lua/geo/init.lua",
                "--- Geometry.\n\nlocal M = { Circle = require(\"geo.circle\") }\n\n\
                 --- The area of a [circle](lua://Circle).\n---@param c Circle\n---@return number\n\
                 function M.area(c) end\n\nreturn M\n",
            ),
            (
                "lua/geo/circle.lua",
                "--- Is round.\n---@class Circle\n---@field r number The radius.\nlocal Circle = {}\n\n\
                 --- Makes it larger.\n---@param by number\nfunction Circle:grow(by) end\n\nreturn Circle\n",
            ),
            (
                "lua/host.lua",
                "---@meta host\n\n--- Stops the host.\nfunction stop() end\n",
            ),
            (
                "docs/index.md",
                "# Home\n\n{lua:meth}`Circle:grow` {lua:func}`geo.area` {lua:func}`stop`\n",
            ),
        ],
    );
    project.build();
    let home = project.page("index.html");
    for link in [
        "api/geo/circle/Circle.html#lua.Circle.grow",
        "api/geo/index.html#lua.geo.area",
        "api/host/index.html#lua.stop",
    ] {
        assert_has(&home, &format!("href=\"{link}\""));
    }
    for (page, text) in [
        ("api/geo/index.html", "Geometry."),
        (
            "api/geo/index.html",
            "href=\"circle/Circle.html#lua.Circle\"",
        ),
        // In the table of what the module holds.
        ("api/geo/index.html", "Is round."),
        ("api/geo/circle/Circle.html", "Is round."),
        ("api/geo/circle/Circle.html", "Makes it larger."),
        ("api/geo/circle/Circle.html", "The radius."),
        ("api/host/index.html", "Stops the host."),
    ] {
        assert_has(&project.page(page), text);
    }
}
