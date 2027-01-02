//! End-to-end builds through the `lsdocs` binary.
//!
//! The same site is built with its plugins in-process, out-of-process over
//! stdio, and out-of-process over a pipe; all three must produce identical
//! output. Out-of-process plugins are the builtins served by
//! `lsdocs plugin-test <name>`.

// These tests build sites with the built-in plugins.
#![cfg(all(
    feature = "extras",
    feature = "parser-myst",
    feature = "parser-rst",
    feature = "render-html",
    feature = "sphinx-addons",
    feature = "transform-highlight",
    feature = "transform-links",
    feature = "transform-nav",
    feature = "transform-toc"
))]
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");
const PLUGINS: [(&str, &str); 8] = [
    ("markdown", "parser-myst"),
    ("sphinx", "sphinx-addons"),
    ("extras", "extras"),
    ("toc", "transform-toc"),
    ("links", "transform-links"),
    ("nav", "transform-nav"),
    ("highlight", "transform-highlight"),
    ("html", "render-html"),
];

/// A fresh, empty directory under the system temp dir.
fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lsdocs-test-{}-{label}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Writes the sample content into `site/docs`.
fn write_content(site: &Path) {
    let docs = site.join("docs");
    write(
        &docs.join("index.md"),
        "---\ntitle: Home\n---\n# Welcome\n\nHello & 1 < 2. Read [](guide/intro.md).\n\n## Install\n\nSteps.\n\n## Use\n\n```sh\nlsdocs build\n```\n",
    );
    write(
        &docs.join("guide/intro.md"),
        "# Intro\n\nOnly one heading, so no TOC. [Gone](missing.md). {index}`Intro page`.\n",
    );
    write(&docs.join("img/logo.svg"), "<svg/>");
    write(&docs.join(".hidden.md"), "# Not built\n");
}

/// A config running every plugin the given way: `None` for builtins, or
/// `Some("stdio" | "pipe")` for out-of-process.
fn config(transport: Option<&str>) -> String {
    let mut out =
        String::from("[site]\ntitle = \"Test Site\"\nbase_url = \"https://example.com/\"\n");
    for (name, builtin) in PLUGINS {
        out.push_str(&format!("\n[[plugins]]\nname = \"{name}\"\n"));
        match transport {
            None => out.push_str(&format!("builtin = \"{builtin}\"\n")),
            Some(transport) => {
                // Literal (single-quoted) TOML strings keep Windows paths intact.
                out.push_str(&format!(
                    "command = ['{LSDOCS}', 'plugin-test', '{builtin}']\ntransport = \"{transport}\"\n"
                ));
            }
        }
    }
    out
}

fn lsdocs(args: &[&str]) -> Output {
    Command::new(LSDOCS)
        .args(args)
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Builds a site with the given plugin setup and returns its output files.
fn build_site(
    label: &str,
    transport: Option<&str>,
    extra_args: &[&str],
) -> (BTreeMap<String, Vec<u8>>, Output) {
    let site = temp_dir(label);
    write_content(&site);
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config(transport));
    // The inline list is off by default; these tests look for it.
    write(
        &site.join(".config/lsdocs/toc/settings.toml"),
        "inline = true\n",
    );
    let config_arg = config_path.to_string_lossy().into_owned();
    let mut args = vec!["build", "--config", config_arg.as_str()];
    args.extend_from_slice(extra_args);
    let output = lsdocs(&args);
    assert!(
        output.status.success(),
        "{label} build failed:\n{}",
        stderr(&output)
    );
    let files = read_tree(&site.join("site"));
    let _ = std::fs::remove_dir_all(&site);
    (files, output)
}

fn read_tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &rel, out);
            } else {
                out.insert(rel, std::fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out
}

#[test]
fn generated_pages_have_no_edit_link() {
    // genindex.html is generated (sphinx-addons' `site` hook):
    // the host marks it `generated`, so the default theme links no source
    // file to edit.
    let site = temp_dir("generated");
    write_content(&site);
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config(None));
    write(
        &site.join(".config/lsdocs/html/settings.toml"),
        "theme_settings = { edit_url = \"https://example.com/edit/{path}\" }
",
    );
    let config_arg = config_path.to_string_lossy().into_owned();
    let output = lsdocs(&["build", "--config", config_arg.as_str()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let files = read_tree(&site.join("site"));
    let _ = std::fs::remove_dir_all(&site);
    let page = |path: &str| String::from_utf8(files[path].clone()).unwrap();
    let index = page("index.html");
    assert!(
        index.contains("href=\"https://example.com/edit/index.md\""),
        "{index}"
    );
    let genindex = page("genindex.html");
    assert!(genindex.contains("lsd-article"), "{genindex}");
    assert!(!genindex.contains("lsd-edit"), "{genindex}");
}

#[test]
fn in_process_and_out_of_process_builds_match() {
    let (in_process, _) = build_site("builtin", None, &[]);
    let (stdio, _) = build_site("stdio", Some("stdio"), &[]);
    let (pipe, _) = build_site("pipe", Some("pipe"), &[]);

    // The theme's assets, whose names carry hashes, are listed apart.
    let (assets, files): (Vec<_>, Vec<_>) = in_process
        .keys()
        .map(String::as_str)
        .partition(|path| path.starts_with("_lsdocs/"));
    assert!(
        assets.iter().any(|path| path.ends_with(".css")),
        "{assets:?}"
    );
    assert_eq!(
        files,
        [
            "genindex.html",
            "guide/intro.html",
            "img/logo.svg",
            "index.html",
            "sitemap.xml"
        ]
    );

    let index = String::from_utf8(in_process["index.html"].clone()).unwrap();
    assert!(index.contains("<title>Home | Test Site</title>"), "{index}");
    assert!(index.contains("Hello &amp; 1 &lt; 2."), "{index}");
    assert!(
        index.contains("<div class=\"lsd-toc\">"),
        "the TOC is missing:\n{index}"
    );
    assert!(
        index.contains("<a href=\"#install\">Install</a>"),
        "{index}"
    );
    // A cross-reference takes the linked page's title.
    assert!(
        index.contains("<a href=\"guide/intro.html\">Intro</a>"),
        "{index}"
    );
    // Navigation, and the sitemap from render-html's `files` hook.
    assert!(
        index.contains("<a href=\"index.html\" aria-current=\"page\">Home</a>"),
        "{index}"
    );
    let sitemap = String::from_utf8(in_process["sitemap.xml"].clone()).unwrap();
    assert!(
        sitemap.contains("<loc>https://example.com/guide/intro.html</loc>"),
        "{sitemap}"
    );
    let intro = String::from_utf8(in_process["guide/intro.html"].clone()).unwrap();
    assert!(
        !intro.contains("<div class=\"lsd-toc\">"),
        "single-heading pages get no TOC:\n{intro}"
    );

    assert_eq!(in_process, stdio, "stdio output differs from in-process");
    assert_eq!(in_process, pipe, "pipe output differs from in-process");
}

#[test]
fn the_cache_skips_unchanged_pages() {
    let site = temp_dir("cache");
    write_content(&site);
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config(None));
    let config_arg = config_path.to_string_lossy().into_owned();
    let build = |extra: &[&str]| {
        let mut args = vec!["build", "--config", config_arg.as_str()];
        args.extend_from_slice(extra);
        let output = lsdocs(&args);
        assert!(output.status.success(), "{}", stderr(&output));
        (read_tree(&site.join("site")), stderr(&output))
    };

    // How many results the build log says came from the cache.
    let hits = |log: &str| -> usize {
        log.split(" result(s) from the cache")
            .next()
            .filter(|s| s.len() < log.len())
            .and_then(|s| s.rsplit('(').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    let (first, log) = build(&[]);
    assert_eq!(hits(&log), 0, "{log}");
    assert!(site.join(".lsdocs-cache").is_dir());
    // Unchanged: every result comes from the cache, and the site is the same.
    let (second, log) = build(&[]);
    let all = hits(&log);
    assert!(all > 0, "{log}");
    assert_eq!(first, second);
    // Diagnostics in cached results are reported again.
    assert!(log.contains("warning[broken-link]"), "{log}");

    // A reworded page is processed again; the other page's results, whose
    // inputs did not change, still come from the cache.
    write(
        &site.join("docs/guide/intro.md"),
        "# Intro\n\nChanged. [Gone](missing.md).\n",
    );
    let (third, log) = build(&[]);
    assert!((1..all).contains(&hits(&log)), "{all} vs. {log}");
    let intro = String::from_utf8(third["guide/intro.html"].clone()).unwrap();
    assert!(intro.contains("Changed."), "{intro}");
    // The search index still lists the cached page (its entry is kept
    // with its cached render result) and the changed page's new text.
    let index: serde_json::Value = serde_json::from_slice(&third["_lsdocs/search.json"]).unwrap();
    let pages: Vec<_> = index["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["url"].as_str().unwrap())
        .collect();
    assert_eq!(pages, ["guide/intro.html", "index.html"]);
    assert_eq!(index["pages"][1]["sections"][1]["title"], "Install");
    assert!(
        index["pages"][0]["sections"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Changed."),
        "{index}"
    );

    let (_, log) = build(&["--no-cache"]);
    assert_eq!(hits(&log), 0, "{log}");
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn broken_links_are_warnings() {
    let (_, output) = build_site("broken-link", None, &[]);
    let log = stderr(&output);
    assert!(
        log.contains(
            "warning[broken-link]: guide/intro.md:3:30: link target `guide/missing.md` does not exist"
        ),
        "{log}"
    );
}

#[test]
fn trace_rpc_logs_messages_as_json() {
    let (_, output) = build_site("trace", Some("stdio"), &["--trace-rpc"]);
    let log = stderr(&output);
    assert!(
        log.contains(r#"[0,1,"initialize",[{"#),
        "no initialize request in:\n{log}"
    );
    assert!(
        log.contains(r#"[2,"exit",[]]"#),
        "no exit notification in:\n{log}"
    );
}

#[test]
fn init_then_build() {
    let dir = temp_dir("init");
    let dir_arg = dir.to_string_lossy().into_owned();
    let output = lsdocs(&["init", &dir_arg]);
    assert!(output.status.success(), "{}", stderr(&output));

    // Refuses to overwrite.
    let again = lsdocs(&["init", &dir_arg]);
    assert!(!again.status.success());
    assert!(
        stderr(&again).contains("already exists"),
        "{}",
        stderr(&again)
    );

    let config = dir.join("lsdocs.toml").to_string_lossy().into_owned();
    let output = lsdocs(&["build", "-c", &config, "--output-dir", "public"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(dir.join("public/index.html").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_errors_are_reported() {
    let dir = temp_dir("bad-config");
    write(&dir.join("docs/index.md"), "# Hi\n");
    let config = dir.join("lsdocs.toml");
    write(
        &config,
        "[[plugins]]\nname = \"x\"\nbuiltin = \"no-such-plugin\"\n",
    );
    let config_arg = config.to_string_lossy().into_owned();
    let output = lsdocs(&["build", "-c", &config_arg]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(
        err.contains("plugin `x`: no builtin named `no-such-plugin` (available: apidoc-clang, apidoc-lua, apidoc-python, apidoc-rust, apidoc-typescript, ext-links, ext-ref, extras, parser-myst, parser-pulldown-cmark, parser-rst, render-html, render-latex, sphinx-addons, transform-highlight, transform-links, transform-nav, transform-toc, versions)"),
        "{err}"
    );

    write(&config, "[site]\ntitel = \"typo\"\n");
    let output = lsdocs(&["build", "-c", &config_arg]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("titel"), "{}", stderr(&output));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apidoc_clang_takes_family_settings() {
    let dir = temp_dir("apidoc-clang-settings");
    write(&dir.join("docs/index.md"), "# Hi\n\n{cpp:func}`add`\n");
    let config = dir.join("lsdocs.toml");
    write(
        &config,
        "[[plugins]]\nname = \"md\"\nbuiltin = \"parser-myst\"\n\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n\n\
         [[plugins]]\nname = \"clang\"\nbuiltin = \"apidoc-clang\"\n",
    );
    let settings = dir.join(".config/lsdocs/clang/settings.toml");
    let config_arg = config.to_string_lossy().into_owned();
    // A family's settings: `primary` names a domain.
    write(&settings, "paths = []\nprimary = \"cpp\"\n");
    let output = lsdocs(&["build", "-c", &config_arg]);
    assert!(output.status.success(), "{}", stderr(&output));
    // Pages are not generated: `output` is not a setting at all.
    write(&settings, "paths = []\noutput = \"api\"\n");
    let output = lsdocs(&["build", "-c", &config_arg]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("unknown setting `output`"),
        "{}",
        stderr(&output)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_crashing_plugin_fails_the_build_cleanly() {
    let dir = temp_dir("crash");
    write(&dir.join("docs/index.md"), "# Hi\n");
    let config = dir.join("lsdocs.toml");
    // A "plugin" that exits immediately without speaking the protocol.
    write(
        &config,
        &format!("[[plugins]]\nname = \"broken\"\ncommand = ['{LSDOCS}', '--version']\n"),
    );
    let config_arg = config.to_string_lossy().into_owned();
    let output = lsdocs(&["build", "-c", &config_arg]);
    assert!(!output.status.success());
    let err = stderr(&output);
    assert!(err.contains("plugin `broken`"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_file_changes_invalidate_cached_results() {
    let site = temp_dir("config");
    write(&site.join("docs/page.md"), "# Page\n\n## One\n\n### Two\n");
    let config_path = site.join("lsdocs.toml");
    write(
        &config_path,
        "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\n\
         [[plugins]]\nname = \"toc\"\nbuiltin = \"transform-toc\"\n\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
    );
    let config_arg = config_path.to_string_lossy().into_owned();
    let build = || {
        let output = lsdocs(&["build", "--config", config_arg.as_str()]);
        assert!(output.status.success(), "{}", stderr(&output));
        std::fs::read_to_string(site.join("site/page.html")).unwrap()
    };
    // The inline toc is off by default; with it on, it lists `Two` (depth 3,
    // the default).
    let toc = |page: &str| {
        page.split("<div class=\"lsd-toc\">")
            .nth(1)
            .and_then(|list| list.split("</div>").next())
            .is_some_and(|list| list.contains("href=\"#two\""))
    };
    assert!(!toc(&build()));
    // A settings file appearing is a change of settings.
    let settings = site.join(".config/lsdocs/toc/settings.toml");
    write(&settings, "inline = true\n");
    assert!(toc(&build()));
    // And so is editing it.
    write(&settings, "inline = true\ndepth = 2\n");
    assert!(!toc(&build()));
    write(&settings, "inline = true\ndepth = 3\n");
    assert!(toc(&build()));
    // An unknown setting fails the build, naming the file.
    write(&settings, "detph = 2\n");
    let output = lsdocs(&["build", "--config", config_arg.as_str()]);
    let log = stderr(&output);
    let _ = std::fs::remove_dir_all(&site);
    assert!(!output.status.success());
    assert!(
        log.contains("settings.toml") && log.contains("`detph`"),
        "{log}"
    );
}

/// What the last build wrote and this one does not is deleted, across
/// separate builds (from the output manifest), cache or no cache; other
/// files in the output directory are left alone.
#[test]
fn later_builds_delete_what_earlier_ones_wrote() {
    let site = temp_dir("prune");
    write(&site.join("docs/a.md"), "# A\n");
    write(&site.join("docs/b.md"), "# B\n");
    write(&site.join("docs/img.svg"), "<svg/>");
    let config_path = site.join("lsdocs.toml");
    write(
        &config_path,
        "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
    );
    let config_arg = config_path.to_string_lossy().into_owned();
    let build = |extra: &[&str]| {
        let mut args = vec!["build", "--config", config_arg.as_str()];
        args.extend_from_slice(extra);
        let output = lsdocs(&args);
        assert!(output.status.success(), "{}", stderr(&output));
    };
    let out = site.join("site");
    build(&[]);
    assert!(out.join("b.html").is_file() && out.join("img.svg").is_file());
    write(&out.join("mine.txt"), "not lsdocs'");
    std::fs::remove_file(site.join("docs/b.md")).unwrap();
    build(&["--no-cache"]);
    assert!(!out.join("b.html").exists());
    std::fs::remove_file(site.join("docs/img.svg")).unwrap();
    build(&[]);
    let left = read_tree(&out);
    let _ = std::fs::remove_dir_all(&site);
    assert!(!left.contains_key("img.svg"));
    assert!(left.contains_key("a.html") && left.contains_key("mine.txt"));
}

/// Makes `link` a link to the directory `to`.
fn link_dir(to: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, link).unwrap();
    // A junction: symbolic links need a privilege.
    #[cfg(windows)]
    {
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, to])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

/// Directories go with their last file, but not those with files that are
/// not lsdocs', nor links that somebody made.
#[test]
fn later_builds_delete_directories_they_leave_empty() {
    let site = temp_dir("prune-dirs");
    write(&site.join("docs/index.md"), "# Home\n");
    let pages = [
        "empty/deep/a",
        "empty/b",
        "mine/a",
        "linked/a",
        "linked/deep/b",
    ];
    for page in pages {
        write(&site.join(format!("docs/{page}.md")), "# Page\n");
    }
    let config_path = site.join("lsdocs.toml");
    write(
        &config_path,
        "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
    );
    let out = site.join("site");
    let elsewhere = site.join("elsewhere");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    link_dir(&elsewhere, &out.join("linked"));
    let build = || {
        let output = lsdocs(&["build", "--config", &config_path.to_string_lossy()]);
        assert!(output.status.success(), "{}", stderr(&output));
    };
    build();
    assert!(elsewhere.join("deep/b.html").is_file());
    write(&out.join("mine/mine.txt"), "not lsdocs'");
    for page in pages {
        std::fs::remove_file(site.join(format!("docs/{page}.md"))).unwrap();
    }
    build();
    assert!(!out.join("empty").exists());
    assert!(out.join("mine/mine.txt").is_file());
    assert!(!out.join("mine/a.html").exists());
    assert!(out.join("linked").is_dir());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn included_files_invalidate_cached_results() {
    let site = temp_dir("deps");
    let docs = site.join("docs");
    write(
        &docs.join("page.rst"),
        "Page\n====\n\n.. include:: part.txt\n\n.. literalinclude:: code.py\n",
    );
    write(&docs.join("part.txt"), "Included *one*.\n");
    write(&docs.join("code.py"), "x = 1\n");
    let config_path = site.join("lsdocs.toml");
    write(
        &config_path,
        "[[plugins]]\nname = \"rst\"\nbuiltin = \"parser-rst\"\n\n\
         [[plugins]]\nname = \"sphinx\"\nbuiltin = \"sphinx-addons\"\n\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
    );
    let config_arg = config_path.to_string_lossy().into_owned();
    let build = || {
        let output = lsdocs(&["build", "--config", config_arg.as_str()]);
        assert!(output.status.success(), "{}", stderr(&output));
        let page = std::fs::read_to_string(site.join("site/page.html")).unwrap();
        (page, stderr(&output))
    };
    let (page, _) = build();
    assert!(
        page.contains("<em>one</em>") && page.contains("x = 1"),
        "{page}"
    );
    // Unchanged: from the cache.
    let (_, log) = build();
    assert!(log.contains("from the cache"), "{log}");
    // A changed included file is read again, though the page did not change.
    write(&docs.join("part.txt"), "Included *two*.\n");
    write(&docs.join("code.py"), "x = 2\n");
    let (page, _) = build();
    assert!(
        page.contains("<em>two</em>") && page.contains("x = 2"),
        "{page}"
    );
    // A missing file that appears counts as a change too.
    write(
        &docs.join("page.rst"),
        "Page\n====\n\n.. include:: later.txt\n",
    );
    let output = lsdocs(&["build", "--config", config_arg.as_str()]);
    assert!(stderr(&output).contains("later.txt"), "{}", stderr(&output));
    write(&docs.join("later.txt"), "Now *here*.\n");
    let (page, _) = build();
    assert!(page.contains("<em>here</em>"), "{page}");
    let _ = std::fs::remove_dir_all(&site);
}

/// A site documenting a Python package, its plugins in-process or out of
/// process: the API plugin asks the host to parse docstrings
/// (`host/parse`), which must work across a connection too.
fn api_site(transport: Option<&str>) -> BTreeMap<String, Vec<u8>> {
    api_site_with(transport, false)
}

/// [`api_site`], with transform-links configured before the API plugin
/// when `links_first`.
fn api_site_with(transport: Option<&str>, links_first: bool) -> BTreeMap<String, Vec<u8>> {
    let site = temp_dir(&format!("api-{}", transport.unwrap_or("builtin")));
    write(
        &site.join("src/pkg/__init__.py"),
        "\"\"\"The *package*.\"\"\"\n\ndef run(x: int = 1) -> str:\n    \"\"\"Run it, see :py:func:`run`.\n\n    Args:\n        x: How often.\n    \"\"\"\n",
    );
    write(
        &site.join("docs/index.md"),
        "# Home\n\nCall {py:func}`pkg.run`.\n\n```{py:auto-module} pkg\n```\n",
    );
    write(
        &site.join(".config/lsdocs/python/settings.toml"),
        "paths = [\"src/pkg\"]\n",
    );
    let mut config = String::new();
    let mut plugins = vec![
        ("markdown", "parser-myst"),
        ("rst", "parser-rst"),
        ("python", "apidoc-python"),
        ("links", "transform-links"),
        ("html", "render-html"),
    ];
    if links_first {
        plugins.swap(2, 3);
    }
    for (name, builtin) in plugins {
        config.push_str(&format!("\n[[plugins]]\nname = \"{name}\"\n"));
        match transport {
            None => config.push_str(&format!("builtin = \"{builtin}\"\n")),
            Some(t) => config.push_str(&format!(
                "command = ['{LSDOCS}', 'plugin-test', '{builtin}']\ntransport = \"{t}\"\n"
            )),
        }
    }
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config);
    let config_arg = config_path.to_string_lossy().into_owned();
    let output = lsdocs(&["build", "--config", config_arg.as_str()]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
    let files = read_tree(&site.join("site"));
    let _ = std::fs::remove_dir_all(&site);
    files
}

#[test]
fn api_pages_build_the_same_out_of_process() {
    let in_process = api_site(None);
    let files: Vec<_> = in_process
        .keys()
        .map(String::as_str)
        .filter(|path| !path.starts_with("_lsdocs/"))
        .collect();
    // Only the hand-written page: nothing is generated.
    assert_eq!(files, ["index.html"]);
    let page = String::from_utf8(in_process["index.html"].clone()).unwrap();
    assert!(page.contains("<em>package</em>"), "{page}");
    assert!(page.contains("How often."), "{page}");
    assert!(page.contains("href=\"#py.pkg.run\""), "{page}");
    assert_eq!(in_process, api_site(Some("stdio")), "stdio differs");
    assert_eq!(in_process, api_site(Some("pipe")), "pipe differs");
}

#[test]
fn progress_is_logged_unless_quiet() {
    let (_, output) = build_site("progress", None, &[]);
    let log = stderr(&output);
    for phase in ["start", "parse", "transform", "render", "write"] {
        assert!(
            log.contains(&format!("INFO {phase}: ")),
            "no {phase} in:\n{log}"
        );
    }
    // Not a terminal: no colors and, without `-v`, no times.
    assert!(!log.contains('\x1b'), "{log}");

    let (_, output) = build_site("quiet", None, &["--quiet"]);
    let log = stderr(&output);
    assert!(!log.contains("INFO"), "{log}");
    assert!(log.contains("built 3 document(s)"), "{log}");
}

/// MyST's `eval-rst` and reStructuredText's `include :parser:` hand text
/// to the other parser through `host/parse`, whose sections nest where
/// the text was; in-process and over stdio alike.
#[test]
fn parsers_hand_text_to_each_other() {
    for transport in [None, Some("stdio")] {
        let site = temp_dir("handoff");
        let docs = site.join("docs");
        write(
            &docs.join("index.md"),
            "# MyST page\n\n```{eval-rst}\nFrom **rst**.\n\nRst section\n-----------\n\nInside.\n```\n",
        );
        write(
            &docs.join("guide.rst"),
            "Guide\n=====\n\n.. include:: part.md\n   :parser: markdown\n\nAfter.\n",
        );
        write(&docs.join("part.md"), "# Part\n\nFrom **markdown**.\n");
        let plugin = |name: &str, builtin: &str| match transport {
            None => format!("\n[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n"),
            Some(t) => format!(
                "\n[[plugins]]\nname = \"{name}\"\ncommand = ['{LSDOCS}', 'plugin-test', '{builtin}']\ntransport = \"{t}\"\n"
            ),
        };
        let config_path = site.join("lsdocs.toml");
        write(
            &config_path,
            &[
                plugin("rst", "parser-rst"),
                plugin("markdown", "parser-myst"),
                plugin("html", "render-html"),
            ]
            .concat(),
        );
        let config_arg = config_path.to_string_lossy().into_owned();
        let build = || {
            let output = lsdocs(&["build", "--config", config_arg.as_str()]);
            assert!(output.status.success(), "{}", stderr(&output));
            assert!(!stderr(&output).contains("warning"), "{}", stderr(&output));
            let read = |page: &str| std::fs::read_to_string(site.join("site").join(page)).unwrap();
            (read("index.html"), read("guide.html"))
        };
        let (index, guide) = build();
        assert!(index.contains("<strong>rst</strong>"), "{index}");
        assert!(index.contains("<h2>Rst section"), "{index}");
        assert!(guide.contains("<strong>markdown</strong>"), "{guide}");
        assert!(guide.contains("<h2>Part"), "{guide}");
        // The included Markdown file is a dependency of the rst page.
        write(&docs.join("part.md"), "# Part\n\nNow **changed**.\n");
        let (_, guide) = build();
        assert!(guide.contains("<strong>changed</strong>"), "{guide}");
        let _ = std::fs::remove_dir_all(&site);
    }
}

#[test]
fn warnings_fail_the_build_with_w() {
    let site = temp_dir("fail-on-warning");
    write(
        &site.join("lsdocs.toml"),
        "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\n\
         [[plugins]]\nname = \"sphinx\"\nbuiltin = \"sphinx-addons\"\n\n\
         [[plugins]]\nname = \"links\"\nbuiltin = \"transform-links\"\n\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
    );
    write(
        &site.join("docs/index.md"),
        "# Home\n\nSee {ref}`nowhere`.\n",
    );
    let config = site.join("lsdocs.toml").to_string_lossy().into_owned();

    // A warning alone does not fail the build.
    let output = lsdocs(&["build", "--config", &config]);
    let log = stderr(&output);
    assert!(output.status.success(), "{log}");
    assert!(
        log.contains("warning[missing-reference]: index.md:3:5: no target for `std:ref` `nowhere`"),
        "{log}"
    );

    // With -W it does, after building everything; the results come from
    // the cache this time, and the reference is still reported.
    let output = lsdocs(&["build", "--config", &config, "-W"]);
    let log = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{log}");
    assert!(log.contains("missing-reference"), "{log}");
    assert!(site.join("site/index.html").exists());
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn graph_flag_prints_order() {
    let site = temp_dir("graph");
    let config_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/site/lsdocs.toml");
    // Build into a scratch directory, so any write would show there.
    let out = site.join("out");
    let output = lsdocs(&[
        "build",
        "--graph",
        "--config",
        &config_path.to_string_lossy(),
        "--output-dir",
        &out.to_string_lossy(),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!out.exists(), "--graph must not write the output directory");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let first = stdout.lines().next().unwrap();
    assert_eq!(first, "1. generate document sphinx/only (priority 600)");
    assert!(
        stdout.lines().any(|l| l.starts_with("  after: ")),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(&site);
}

/// The line of `--graph` output listing `hook` (`plugin/id`); a hook
/// missing from the graph fails the unwrap.
fn position(graph: &str, hook: &str) -> usize {
    graph
        .lines()
        .position(|l| {
            l.split_once(". ")
                .and_then(|(_, rest)| rest.split(' ').nth(2))
                .is_some_and(|label| label == hook)
        })
        .unwrap()
}

#[test]
fn api_items_are_indexed_before_every_draft_hook() {
    // apidoc's `collect` and `generate` run in the `generate` stage, so
    // the items are extracted and indexed before every `draft` and `edit`
    // hook, and its `place` puts doc comments in place before the hooks
    // that expand what they hold.
    let site = temp_dir("apidoc-generate-stage");
    write(&site.join("docs/index.md"), "# Home\n");
    let mut config = String::new();
    for (name, builtin) in [
        ("markdown", "parser-myst"),
        ("python", "apidoc-python"),
        ("rust", "apidoc-rust"),
        ("extras", "extras"),
        ("links", "transform-links"),
    ] {
        config.push_str(&format!(
            "\n[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n"
        ));
    }
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config);
    let output = lsdocs(&[
        "build",
        "--graph",
        "--config",
        &config_path.to_string_lossy(),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stage = |hook: &str| {
        let line = stdout.lines().nth(position(&stdout, hook)).unwrap();
        line.split_once(". ")
            .unwrap()
            .1
            .split(' ')
            .next()
            .unwrap()
            .to_owned()
    };
    let generators = [
        "python/collect",
        "python/generate",
        "rust/collect",
        "rust/generate",
    ];
    for hook in generators {
        assert_eq!(stage(hook), "generate", "{hook}:\n{stdout}");
    }
    let last = generators
        .iter()
        .map(|h| position(&stdout, h))
        .max()
        .unwrap();
    for later in [
        "python/place",
        "rust/place",
        "extras/expand",
        "python/apply",
        "rust/apply",
        "links/collect",
    ] {
        assert!(last < position(&stdout, later), "{later}:\n{stdout}");
    }
    for place in ["python/place", "rust/place"] {
        assert!(
            position(&stdout, place) < position(&stdout, "extras/expand"),
            "{place}:\n{stdout}"
        );
    }
    let _ = std::fs::remove_dir_all(&site);
}

/// Builds `files` (paths under the site) with the builtins `plugins` in
/// process, and returns the output files.
fn small_site(label: &str, files: &[(&str, &str)], plugins: &[(&str, &str)]) -> Output2 {
    let site = temp_dir(label);
    for (path, text) in files {
        write(&site.join(path), text);
    }
    let mut config = String::new();
    for (name, builtin) in plugins {
        config.push_str(&format!(
            "\n[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n"
        ));
    }
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config);
    let config_arg = config_path.to_string_lossy().into_owned();
    let output = lsdocs(&["build", "--config", config_arg.as_str()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let files = read_tree(&site.join("site"));
    let _ = std::fs::remove_dir_all(&site);
    (files, stderr(&output))
}

/// A built site's files and the build's stderr.
type Output2 = (BTreeMap<String, Vec<u8>>, String);

fn page(files: &BTreeMap<String, Vec<u8>>, path: &str) -> String {
    String::from_utf8(files[path].clone()).unwrap()
}

#[test]
fn todolist_copies_expanded_buttons() {
    // extras' `expand` (draft, 600) runs before sphinx-addons' `collect`
    // (draft, 700), which copies each todo for `todolist`: the copy
    // holds the expanded button, not a directive no plugin handles.
    let (files, stderr) = small_site(
        "todo-button",
        &[
            (
                ".config/lsdocs/sphinx/settings.toml",
                "todo_include_todos = true\n",
            ),
            (
                "docs/index.md",
                "# Home\n\n````{todo}\n```{button-link} https://example.com\nGo\n```\n````\n\n```{todolist}\n```\n",
            ),
        ],
        &[
            ("markdown", "parser-myst"),
            ("sphinx", "sphinx-addons"),
            ("extras", "extras"),
            ("links", "transform-links"),
            ("html", "render-html"),
        ],
    );
    assert!(!stderr.contains("warning"), "{stderr}");
    let index = page(&files, "index.html");
    assert_eq!(
        index.matches("https://example.com").count(),
        2,
        "the todo and its copy in the list:\n{index}"
    );
}

#[test]
fn toctree_captions_reach_the_menu() {
    let (files, stderr) = small_site(
        "captions",
        &[
            (
                "docs/index.md",
                "# Home\n\n```{toctree}\n:caption: Learn & use\n\nguide/index\nshapes\n```\n",
            ),
            (
                "docs/guide/index.md",
                "# Guide\n\n## First\n\nText.\n\n## Second\n\n```{toctree}\ninstall\n```\n",
            ),
            ("docs/guide/install.md", "# Install\n"),
            ("docs/shapes.md", "# Shapes\n"),
        ],
        &[
            ("markdown", "parser-myst"),
            ("sphinx", "sphinx-addons"),
            ("toc", "transform-toc"),
            ("links", "transform-links"),
            ("nav", "transform-nav"),
            ("html", "render-html"),
        ],
    );
    assert!(!stderr.contains("warning"), "{stderr}");
    // The caption is a row that opens its pages; it has no page to go to.
    // The landing page's row goes to the page, and has a box for the pages
    // below it.
    let guide = page(&files, "guide/index.html");
    let caption = "aria-label=\"Pages in Learn &amp; use\" checked>\
                   <label class=\"lsd-tier-open lsd-tier-row\"";
    assert!(guide.contains(caption), "{guide}");
    assert!(!guide.contains(">Learn &amp; use</a>"), "{guide}");
    let landing = "<a href=\"index.html\" aria-current=\"page\">Guide</a>\
                   <input class=\"lsd-tier-toggle\"";
    assert!(guide.contains(landing), "{guide}");
    assert!(
        guide.contains("aria-label=\"Pages in Guide\" checked>"),
        "{guide}"
    );
    assert_eq!(guide.matches("id=\"lsd-contents\"").count(), 1, "{guide}");
    // On another page of the group, the landing page's list is closed.
    let shapes = page(&files, "shapes.html");
    assert!(shapes.contains(caption), "{shapes}");
    assert!(
        shapes.contains("aria-label=\"Pages in Guide\">"),
        "{shapes}"
    );
}

#[test]
fn button_refs_resolve_after_expand() {
    // `expand` (extras) runs in `generate`, before transform-links' stage,
    // so the link a `button-ref` makes is resolved like any other, even
    // with transform-links configured first.
    let (files, stderr) = small_site(
        "button-ref",
        &[
            ("docs/a.md", "(target)=\n# Target page\n\nText.\n"),
            ("docs/b.md", "# B\n\n```{button-ref} target\n```\n"),
        ],
        &[
            ("markdown", "parser-myst"),
            ("links", "transform-links"),
            ("extras", "extras"),
            ("html", "render-html"),
        ],
    );
    assert!(!stderr.contains("warning"), "{stderr}");
    let b = page(&files, "b.html");
    assert!(b.contains("href=\"a.html#target\""), "{b}");
    assert!(b.contains("Target page"), "{b}");
}

#[test]
fn expanded_docstring_refs_resolve() {
    // A cross-reference in a docstring apidoc expands (in `draft`) is
    // resolved, even with transform-links configured first.
    let files = api_site_with(None, true);
    let page = page(&files, "index.html");
    assert!(page.contains("see <a"), "{page}");
    assert!(page.contains("href=\"#py.pkg.run\""), "{page}");
}

#[test]
fn index_page_lists_pages_with_auto_directives() {
    // The docstrings `auto-*` directives place are on the page (apidoc's
    // `place`, `draft` at 500) before sphinx-addons collects it (700) and
    // generates the index page (800), with apidoc-python configured after
    // sphinx-addons: an `:index:` role in one has its entry.
    let (files, stderr) = small_site(
        "genindex-after-generated",
        &[
            (
                "src/pkg/__init__.py",
                "\"\"\"The package.\n\n:index:`Widget factory`\n\"\"\"\n",
            ),
            (
                "docs/index.md",
                "# Home\n\nWelcome.\n\n```{py:auto-module} pkg\n```\n",
            ),
            (
                ".config/lsdocs/python/settings.toml",
                "paths = [\"src/pkg\"]\n",
            ),
        ],
        &[
            ("markdown", "parser-myst"),
            ("rst", "parser-rst"),
            ("sphinx", "sphinx-addons"),
            ("python", "apidoc-python"),
            ("links", "transform-links"),
            ("html", "render-html"),
        ],
    );
    assert!(!stderr.contains("warning"), "{stderr}");
    let genindex = page(&files, "genindex.html");
    assert!(genindex.contains("Widget factory"), "{genindex}");
    assert!(genindex.contains("href=\"index.html#"), "{genindex}");
}

#[test]
fn every_api_index_is_built_before_any_apply() {
    // With two apidoc plugins, each one's `apply` may resolve to an item
    // the other documents (a cross-language role in a docstring), so every
    // `generate` runs in an earlier stage than every `apply`.
    let site = temp_dir("two-apidoc-graph");
    write(&site.join("docs/index.md"), "# Home\n");
    let mut config = String::new();
    for (name, builtin) in [
        ("markdown", "parser-myst"),
        ("python", "apidoc-python"),
        ("rust", "apidoc-rust"),
        ("links", "transform-links"),
    ] {
        config.push_str(&format!(
            "\n[[plugins]]\nname = \"{name}\"\nbuiltin = \"{builtin}\"\n"
        ));
    }
    let config_path = site.join("lsdocs.toml");
    write(&config_path, &config);
    let output = lsdocs(&[
        "build",
        "--graph",
        "--config",
        &config_path.to_string_lossy(),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8(output.stdout).unwrap();
    // A hook missing from the graph fails the unwrap.
    let at = |hook: &str| position(&stdout, hook);
    for generate in ["python/generate", "rust/generate"] {
        for apply in ["python/apply", "rust/apply"] {
            assert!(
                at(generate) < at(apply),
                "{generate} after {apply}:\n{stdout}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn docstring_lint_findings_point_into_python_files() {
    // Line 4 of the file ends in two spaces, inside run's docstring.
    let module = "\"\"\"The package.\"\"\"\n\ndef run() -> None:\n    \"\"\"Run it.  \n\n    More.\n    \"\"\"\n";
    let (_, stderr) = small_site(
        "docstring-lint",
        &[
            ("src/pkg/__init__.py", module),
            ("docs/index.md", "# Home\n\n```{py:auto-module} pkg\n```\n"),
            (
                ".config/lsdocs/python/settings.toml",
                "paths = [\"src/pkg\"]\n",
            ),
        ],
        &[
            ("markdown", "parser-myst"),
            ("rst", "parser-rst"),
            ("python", "apidoc-python"),
            ("html", "render-html"),
        ],
    );
    let finding = stderr.lines().find(|l| l.contains("trailing-whitespace"));
    let finding = finding.unwrap_or_default().replace('\\', "/");
    assert!(finding.contains("src/pkg/__init__.py:4:15"), "{stderr}");
}

#[test]
fn tab_set_in_a_docstring_expands() {
    // extras' `expand` (`draft` at 600) runs after apidoc's `place` (500).
    let (files, stderr) = small_site(
        "docstring-tabs",
        &[
            (
                "src/pkg/__init__.py",
                "\"\"\"The package.\n\n.. tab-set::\n\n   .. tab-item:: Linux\n\n      Use apt.\n\"\"\"\n",
            ),
            ("docs/index.md", "# Home\n\n```{py:auto-module} pkg\n```\n"),
            (
                ".config/lsdocs/python/settings.toml",
                "paths = [\"src/pkg\"]\n",
            ),
        ],
        &[
            ("extras", "extras"),
            ("markdown", "parser-myst"),
            ("rst", "parser-rst"),
            ("python", "apidoc-python"),
            ("html", "render-html"),
        ],
    );
    assert!(!stderr.contains("warning"), "{stderr}");
    let page = page(&files, "index.html");
    assert!(page.contains("data-label=\"Linux\""), "{page}");
}

/// A project of two pages with the HTML renderer and, in Python, one of
/// `text` and `broken`. `None` without Python.
fn project_of_formats(label: &str) -> Option<PathBuf> {
    let candidates = std::env::var("LSDOCS_PYTHON")
        .into_iter()
        .chain(["python3".to_owned(), "python".to_owned()]);
    let python = candidates.into_iter().find(|p| {
        Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    let Some(python) = python else {
        eprintln!("skipped: no Python found");
        return None;
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/plugins/renders_formats.py");
    let site = temp_dir(label);
    write(&site.join("docs/index.md"), "# Home\n");
    write(&site.join("docs/b.md"), "# B\n");
    write(
        &site.join("lsdocs.toml"),
        &format!(
            "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\n\
             [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n\n\
             [[plugins]]\nname = \"formats\"\ncommand = ['{python}', '{}']\n",
            script.display()
        ),
    );
    Some(site)
}

/// `lsdocs build` of the project in `site` with `args`: whether it
/// succeeded, and its stderr with `/` in paths.
fn build_formats(site: &Path, args: &[&str]) -> (bool, String) {
    let config = site.join("lsdocs.toml");
    let mut all = vec!["build", "-c", config.to_str().unwrap()];
    all.extend(args);
    let output = lsdocs(&all);
    (output.status.success(), stderr(&output).replace('\\', "/"))
}

#[test]
fn format_picks_what_is_built() {
    let Some(site) = project_of_formats("format") else {
        return;
    };
    let (ok, stderr) = build_formats(&site, &[]);
    assert!(ok, "{stderr}");
    assert!(stderr.contains("built 2 document(s)"), "{stderr}");
    assert!(site.join("site/index.html").exists());
    assert!(!site.join("site/index.txt").exists());

    let (ok, stderr) = build_formats(&site, &["--format", "text"]);
    assert!(ok, "{stderr}");
    // One format: the line there always was.
    assert!(stderr.contains("built 2 document(s) and copied 0 asset(s) into"));
    assert!(!stderr.contains("text: "), "{stderr}");
    let text = std::fs::read_to_string(site.join("site/b.txt")).unwrap();
    assert_eq!(text, "b.md\n");
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn formats_with_commas() {
    let Some(site) = project_of_formats("formats") else {
        return;
    };
    let (ok, stderr) = build_formats(&site, &["--format", "text,html,text", "--format=html"]);
    assert!(ok, "{stderr}");
    assert!(site.join("site/index.html").exists());
    assert!(site.join("site/index.txt").exists());
    assert_eq!(stderr.matches("text: 2 document(s)").count(), 1, "{stderr}");
    assert_eq!(stderr.matches("html: 2 document(s)").count(), 1, "{stderr}");
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn a_wrong_name_builds_nothing() {
    let Some(site) = project_of_formats("wrong-format") else {
        return;
    };
    let (ok, stderr) = build_formats(&site, &["--format", "html,pdf"]);
    assert!(!ok);
    assert!(
        stderr.contains(
            "no configured plugin renders `pdf`; formats: html, text, broken; to get a \
             PDF, build `latex`"
        ),
        "{stderr}"
    );
    assert!(!site.join("site").exists());
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn fail_on_warning_covers_every_format() {
    let Some(site) = project_of_formats("format-warning") else {
        return;
    };
    let (ok, stderr) = build_formats(&site, &["-W"]);
    assert!(ok, "{stderr}");
    // The warning is about `text`.
    let (ok, stderr) = build_formats(&site, &["-W", "--format", "html,text"]);
    assert!(!ok);
    assert!(stderr.contains("plain text only"), "{stderr}");
    // Everything is built all the same.
    assert!(site.join("site/index.txt").exists());
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn each_format_has_a_line() {
    let Some(site) = project_of_formats("format-lines") else {
        return;
    };
    let (ok, stderr) = build_formats(&site, &["--format", "broken,text,html"]);
    // One that fails fails the command, and the others are built.
    assert!(!ok);
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|l| {
            ["broken: ", "text: ", "html: "]
                .iter()
                .any(|f| l.starts_with(f))
        })
        .collect();
    assert_eq!(lines.len(), 3, "{stderr}");
    let (broken, text, html) = (lines[0], lines[1], lines[2]);
    assert!(broken.starts_with("broken: failed: "), "{stderr}");
    assert!(broken.contains("no handler for `render`"), "{stderr}");
    for line in [text, html] {
        assert!(line.contains(": 2 document(s), "), "{stderr}");
        assert!(line.contains(" file(s) in "), "{stderr}");
        assert!(line.ends_with("/site"), "{stderr}");
    }
    assert!(
        text.starts_with("text: 2 document(s), 2 file(s) in"),
        "{stderr}"
    );
    assert!(site.join("site/index.html").exists());

    // Alone, it is the build's error.
    let (ok, stderr) = build_formats(&site, &["--format", "broken"]);
    assert!(!ok);
    assert!(stderr.contains("error: "), "{stderr}");
    assert!(!stderr.contains("built "), "{stderr}");
    let _ = std::fs::remove_dir_all(&site);
}

#[test]
fn graph_is_of_one_format() {
    let Some(site) = project_of_formats("format-graph") else {
        return;
    };
    let config = site.join("lsdocs.toml");
    let config = config.to_str().unwrap();
    let graph = |format: &str| lsdocs(&["build", "-c", config, "--graph", "--format", format]);
    let html = graph("html");
    assert!(html.status.success());
    let html = String::from_utf8(html.stdout).unwrap();
    assert!(html.contains("html/files"), "{html}");
    let text = graph("text");
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(!text.contains("html/files"), "{text}");
    for (format, message) in [
        ("html,text", "`--graph` prints the hooks of one format"),
        ("txet", "no configured plugin renders `txet`"),
    ] {
        let output = graph(format);
        assert!(!output.status.success());
        assert!(stderr(&output).contains(message), "{}", stderr(&output));
    }

    // So are the collections.
    let shapes = |format: &str| {
        let output = lsdocs(&["shapes", "-c", config, "--format", format]);
        assert!(output.status.success(), "{}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(shapes("html").contains("html-search-entries"));
    assert!(!shapes("text").contains("html-search-entries"));
    let _ = std::fs::remove_dir_all(&site);
}
