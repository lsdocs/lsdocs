//! End-to-end builds of packages that re-export what their modules define,
//! through the `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-python",
    feature = "apidoc-typescript",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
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
    /// A project of `files` with the API plugin `builtin`, named `api`.
    fn new(builtin: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-reexports-{}-{}",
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
        std::fs::read_to_string(self.0.join("site").join(name)).unwrap()
    }
}

/// How many times `html` has `text`. (An item's link to itself is
/// `<a class="lsd-anchor" href="#id">`, any other `<a href="#id">`.)
fn count(html: &str, text: &str) -> usize {
    html.matches(text).count()
}

/// `geo` exports a class of a private module, one of a public module, and a
/// function by the name of its module.
#[test]
fn python_package() {
    let project = Project::new(
        "apidoc-python",
        &[
            (
                ".config/lsdocs/api/settings.toml",
                "paths = [\"src/geo\"]\n",
            ),
            (
                "src/geo/__init__.py",
                "from ._impl import Circle\nfrom .shapes import Square\nfrom .solve import solve\n",
            ),
            (
                "src/geo/_impl.py",
                "class Circle:\n    \"\"\"Is round.\"\"\"\n",
            ),
            (
                "src/geo/shapes.py",
                "class Square:\n    \"\"\"Has corners.\"\"\"\n",
            ),
            (
                "src/geo/solve.py",
                "def solve():\n    \"\"\"Solves it.\"\"\"\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{py:auto-module} geo\n```\n\n\
                 {py:class}`geo.Circle` {py:class}`geo.Square` {py:mod}`geo.solve` {py:func}`geo.solve`\n",
            ),
            (
                "docs/modules.md",
                "# Modules\n\n```{py:auto-module} geo.shapes\n```\n\n```{py:auto-module} geo.solve\n```\n",
            ),
        ],
    );
    project.build();
    let (index, modules) = (project.page("index.html"), project.page("modules.html"));
    assert_eq!(count(&index, "Is round."), 1, "{index}");
    assert_eq!(count(&index, "id=\"py.geo.Circle\""), 1, "{index}");
    for (docs, id) in [
        ("Has corners.", "py.geo.shapes.Square"),
        ("Solves it.", "py.geo.solve.solve"),
    ] {
        assert_eq!(count(&index, docs), 0, "{index}");
        assert_eq!(count(&modules, docs), 1, "{modules}");
        assert_eq!(count(&modules, &format!("id=\"{id}\"")), 1, "{modules}");
        // Where the package lists it, and the role.
        let link = format!("href=\"modules.html#{id}\"");
        assert_eq!(count(&index, &link), 2, "{index}");
    }
    assert_eq!(count(&index, "<a href=\"#py.geo.Circle\""), 1, "{index}");
    let module = "href=\"modules.html#py.geo.solve\"";
    assert_eq!(count(&index, module), 1, "{index}");

    // Shown by the package if no other page has them.
    project.write("docs/modules.md", "# Modules\n");
    project.write(
        "docs/index.md",
        "# API\n\n```{py:auto-module} geo\n```\n\n{py:class}`geo.Square` {py:func}`geo.solve`\n",
    );
    project.build();
    let index = project.page("index.html");
    for docs in ["Is round.", "Has corners.", "Solves it."] {
        assert_eq!(count(&index, docs), 1, "{index}");
    }
    for id in ["py.geo.shapes.Square", "py.geo.solve.solve"] {
        assert_eq!(count(&index, &format!("<a href=\"#{id}\"")), 1, "{index}");
    }
}

/// The entry file of a package is enough.
#[test]
fn typescript_package() {
    let project = Project::new(
        "apidoc-typescript",
        &[
            (
                ".config/lsdocs/api/settings.toml",
                "paths = [{ path = \"src/index.ts\", module = \"geo\" }]\n",
            ),
            (
                "src/index.ts",
                "export { Circle as Round } from \"./impl.js\";\nexport * from \"./shapes\";\n",
            ),
            (
                "src/impl.ts",
                "/** Is round. */\nexport class Circle {}\n/** Is left out. */\nexport class Oval {}\n",
            ),
            (
                "src/shapes/index.ts",
                "/** Has corners. */\nexport class Square {}\nexport default Square;\n",
            ),
            (
                "docs/index.md",
                "# API\n\n```{ts:auto-module} geo\n```\n\n{ts:class}`geo.Round` {ts:class}`geo.Square`\n",
            ),
        ],
    );
    project.build();
    let index = project.page("index.html");
    for (docs, id) in [
        ("Is round.", "ts.geo.Round"),
        ("Has corners.", "ts.geo.Square"),
    ] {
        assert_eq!(count(&index, docs), 1, "{index}");
        assert_eq!(count(&index, &format!("id=\"{id}\"")), 1, "{index}");
        assert_eq!(count(&index, &format!("<a href=\"#{id}\"")), 1, "{index}");
    }
    assert_eq!(count(&index, "Is left out."), 0, "{index}");

    // An edit of a file only read for the entry is noticed.
    project.write("src/impl.ts", "/** Is a disc. */\nexport class Circle {}\n");
    project.build();
    assert_eq!(count(&project.page("index.html"), "Is a disc."), 1);
}

/// Aliases of a `tsconfig.json` and a `package.json` lead to files, also
/// once they are added or changed after a build.
#[test]
fn typescript_path_aliases() {
    let project = Project::new(
        "apidoc-typescript",
        &[
            (".git/HEAD", ""),
            (
                ".config/lsdocs/api/settings.toml",
                "paths = [{ path = \"src/index.ts\", module = \"geo\" }]\n",
            ),
            (
                "src/index.ts",
                "export * from \"@/shapes\";\nexport { late } from \"#late\";\n",
            ),
            (
                "src/shapes.ts",
                "/** Has corners. */\nexport class Square {}\n",
            ),
            (
                "lib/shapes.ts",
                "/** Has four corners. */\nexport class Square {}\n",
            ),
            ("docs/index.md", "# API\n\n```{ts:auto-module} geo\n```\n"),
        ],
    );
    let shows = |parts: &[(&str, usize)]| {
        project.build();
        let index = project.page("index.html");
        for (part, times) in parts {
            assert_eq!(count(&index, part), *times, "{part}: {index}");
        }
    };
    let alias = |dir: &str| {
        let paths = format!("{{ \"@/*\": [\"./{dir}/*\"], }}");
        let config =
            format!("{{\n  // Ours.\n  \"compilerOptions\": {{ \"paths\": {paths} }},\n}}\n");
        project.write("tsconfig.json", &config);
    };
    let square = "id=\"ts.geo.Square\"";
    shows(&[(square, 0), ("Came late.", 0)]);
    alias("src");
    shows(&[(square, 1), ("Has corners.", 1)]);
    alias("lib");
    shows(&[(square, 1), ("Has corners.", 0), ("Has four corners.", 1)]);
    project.write("package.json", "{\"imports\": {\"#*\": \"./src/*.js\"}}\n");
    project.write("src/late.ts", "/** Came late. */\nexport const late = 1;\n");
    shows(&[(square, 1), ("Came late.", 1)]);
}
