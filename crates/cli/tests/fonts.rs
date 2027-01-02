//! Fonts of a site, through the `lsdocs` binary. No test has a network: the
//! proxy is an address where nothing listens.
#![cfg(all(feature = "parser-myst", feature = "render-html"))]
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const SETTINGS: &str = ".config/lsdocs/html/settings.toml";

/// A project in a directory of its own, removed when dropped.
struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Project {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-fonts-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let project = Self(dir);
        project.write("docs/index.md", "# Home\n");
        project.write(
            "lsdocs.toml",
            "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\
             [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
        );
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn lsdocs(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsdocs"));
        command.args(args).current_dir(&self.0);
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
            command.env(name, "http://127.0.0.1:9");
        }
        for name in ["NO_PROXY", "no_proxy", "LSDOCS_LOG"] {
            command.env_remove(name);
        }
        command.output().unwrap()
    }

    /// Builds the site, and returns the home page.
    fn build(&self) -> String {
        let output = self.lsdocs(&["build"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        std::fs::read_to_string(self.0.join("site/index.html")).unwrap()
    }

    /// The fonts' directories in the output, and how many files they have.
    fn fonts(&self) -> Vec<(String, usize)> {
        let list = |dir: &Path| -> Vec<PathBuf> {
            let entries = std::fs::read_dir(dir).into_iter().flatten();
            entries.map(|entry| entry.unwrap().path()).collect()
        };
        let mut fonts: Vec<(String, usize)> = list(&self.0.join("site/_lsdocs/fonts"))
            .iter()
            .map(|dir| {
                let name = dir.file_name().unwrap().to_string_lossy().into_owned();
                (name, list(dir).len())
            })
            .collect();
        fonts.sort();
        fonts
    }
}

/// A new project has the theme's fonts without a network.
#[test]
fn the_default_fonts() {
    let project = Project::new();
    let html = project.build();
    let fonts = project.fonts();
    let names: Vec<&str> = fonts
        .iter()
        .map(|(name, _)| name.split('@').next().unwrap())
        .collect();
    assert_eq!(names, ["roboto-mono", "roboto", "stix-two-math"]);
    assert!(fonts[..2].iter().all(|(_, files)| *files > 10), "{fonts:?}");
    assert!(html.contains("rel=\"preload\""), "{html}");

    // `plain` has none, and nothing of those is left.
    project.write(SETTINGS, "theme = \"plain\"\n");
    assert!(!project.build().contains("fonts/"));
    assert!(!project.0.join("site/_lsdocs/fonts").exists());
}

/// A stylesheet of the project, of which a change reaches pages that are in
/// the cache.
#[test]
fn a_font_of_the_project() {
    let project = Project::new();
    project.write(
        SETTINGS,
        "[theme_settings]\nfont_text = \"fonts/mine.css\"\nfont_code = \"system\"\n\
         font_math = \"system\"\n",
    );
    project.write(
        "fonts/mine.css",
        "@font-face { font-family: Mine; src: url(mine.woff2) }",
    );
    project.write("fonts/mine.woff2", "one");
    let link = |html: &str| {
        let (_, rest) = html
            .split_once("<link rel=\"stylesheet\" href=\"_lsdocs/fonts/")
            .unwrap();
        rest.split('"').next().unwrap().to_owned()
    };
    let first = project.build();
    assert!(first.contains("--lsd-font-text: \"Mine\","), "{first}");
    assert_eq!(project.fonts(), [("mine".to_owned(), 2)]);

    project.write("fonts/mine.woff2", "two");
    let second = project.build();
    assert_ne!(link(&first), link(&second));
    let fonts = project.0.join("site/_lsdocs/fonts");
    assert!(fonts.join(link(&second)).is_file());
    assert_eq!(project.fonts(), [("mine".to_owned(), 2)]);
}

#[test]
fn a_font_that_cannot_be_downloaded() {
    let project = Project::new();
    project.write(
        SETTINGS,
        "[theme_settings]\nfont_code = \"fontsource:Inter@6.0.3\"\n",
    );
    let output = project.lsdocs(&["build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    for part in ["settings.toml: font_code: ", "cannot download Inter 6.0.3"] {
        assert!(stderr.contains(part), "{stderr}");
    }
}

#[test]
fn the_command() {
    let project = Project::new();
    let stdout = |args: &[&str]| {
        let output = project.lsdocs(args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let commands = stdout(&["commands"]);
    assert!(commands.contains("fonts"), "{commands}");
    let fonts = stdout(&["fonts"]);
    assert_eq!(
        fonts.matches("shipped with the theme").count(),
        3,
        "{fonts}"
    );
}
