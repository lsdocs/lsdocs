//! End-to-end: a project linking to another project's inventory
//! (`ext-ref`) and to URL templates (`ext-links`), and exporting its own
//! `objects.inv`.

#![cfg(all(
    feature = "ext-links",
    feature = "ext-ref",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "sphinx-addons",
    feature = "transform-links"
))]
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lsdocs_ext_ref::inventory::{self, Entry, Inventory};

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");

fn write(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn lsdocs(args: &[&str]) -> Output {
    Command::new(LSDOCS)
        .args(args)
        .env_remove("LSDOCS_LOG")
        .env_remove("LSDOCS_VERSION")
        .output()
        .unwrap()
}

fn entry(domain: &str, objtype: &str, name: &str, uri: &str) -> Entry {
    Entry {
        name: name.into(),
        domain: domain.into(),
        objtype: objtype.into(),
        priority: 1,
        uri: uri.into(),
        dispname: None,
    }
}

/// The project: `index.rst` and `guide.md`, with the other project's
/// inventory in `other.inv`.
fn project() -> PathBuf {
    let root = std::env::temp_dir().join(format!("lsdocs-test-{}-ext-ref", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let plugins = [
        ("rst", "parser-rst"),
        ("markdown", "parser-myst"),
        ("sphinx", "sphinx-addons"),
        ("links", "transform-links"),
        ("refs", "ext-ref"),
        ("extlinks", "ext-links"),
        ("html", "render-html"),
    ];
    let mut config = String::from("[project]\nname = \"Mine\"\nversion = \"3.0\"\n");
    for (name, builtin) in plugins {
        config.push_str(&format!(
            "\n[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n"
        ));
        // `sphinx` and `refs` both define these roles; `refs` settles it.
        if name == "refs" {
            config.push_str(
                "overrides = [{ role = \"std:doc\" }, { role = \"std:ref\" }, { role = \"std:term\" }]\n",
            );
        }
    }
    write(&root.join("lsdocs.toml"), config);
    write(
        &root.join(".config/lsdocs/refs/settings.toml"),
        "[sphinx-inventories.other]\nurl = \"https://other.test/\"\ninventory = \"other.inv\"\n",
    );
    write(
        &root.join(".config/lsdocs/extlinks/settings.toml"),
        "[links.issue]\nurl = \"https://x.test/%s\"\ncaption = \"#%s\"\n",
    );
    let other = Inventory {
        project: "Other".into(),
        version: "1".into(),
        entries: vec![
            entry("py", "function", "other.f", "api.html#other.f"),
            Entry {
                priority: -1,
                dispname: Some("Setting up".into()),
                ..entry("std", "label", "setup", "setup.html#setup")
            },
        ],
        skipped: 0,
    };
    write(&root.join("other.inv"), inventory::write(&other));
    write(
        &root.join("docs/index.rst"),
        "Home\n====\n\n.. _local:\n\nLocal\n-----\n\n\
         Call :py:func:`other.f`, read :ref:`setup`, not :ref:`nowhere`; see :issue:`7`.\n",
    );
    write(&root.join("docs/guide.md"), "# Guide\n\nSee {issue}`7`.\n");
    root
}

fn html(root: &Path, page: &str) -> String {
    std::fs::read_to_string(root.join("site").join(page)).unwrap()
}

#[test]
fn a_project_links_out_reports_misses_and_exports() {
    let root = project();
    let config = root.join("lsdocs.toml").to_string_lossy().into_owned();

    let output = lsdocs(&["build", "--config", &config]);
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{log}");

    let index = html(&root, "index.html");
    assert!(
        index.contains("href=\"https://other.test/api.html#other.f\""),
        "{index}"
    );
    assert!(
        index.contains("href=\"https://other.test/setup.html#setup\""),
        "{index}"
    );
    assert!(index.contains("Setting up"), "{index}");
    assert!(index.contains("href=\"https://x.test/7\""), "{index}");
    // The miss keeps its text.
    assert!(index.contains("not nowhere;"), "{index}");
    // The same link from MyST.
    let guide = html(&root, "guide.html");
    assert!(guide.contains("href=\"https://x.test/7\""), "{guide}");
    assert!(guide.contains("#7</a>"), "{guide}");

    // Only the reference nothing resolves is reported.
    assert_eq!(log.matches("missing-reference").count(), 1, "{log}");
    assert!(log.contains("`nowhere`"), "{log}");

    // This project's inventory.
    let inv = inventory::parse(&std::fs::read(root.join("site/objects.inv")).unwrap()).unwrap();
    assert_eq!(
        (inv.project.as_str(), inv.version.as_str()),
        ("Mine", "3.0")
    );
    let has = |domain: &str, objtype: &str, name: &str| {
        inv.entries
            .iter()
            .any(|e| e.domain == domain && e.objtype == objtype && e.name == name)
    };
    assert!(has("std", "label", "local"), "{:#?}", inv.entries);
    assert!(has("std", "doc", "index"), "{:#?}", inv.entries);
    assert!(has("std", "doc", "guide"), "{:#?}", inv.entries);

    // The miss fails the build with -W.
    let output = lsdocs(&["build", "--config", &config, "-W"]);
    assert_eq!(output.status.code(), Some(1));
    let _ = std::fs::remove_dir_all(&root);
}
