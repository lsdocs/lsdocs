//! End-to-end builds of Doxygen and JSDoc doc comments, through the
//! `lsdocs` binary.

// These tests build projects with the built-in plugins.
#![cfg(all(
    feature = "apidoc-clang",
    feature = "apidoc-typescript",
    feature = "parser-myst",
    feature = "parser-pulldown-cmark",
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
    /// A project of `files`, whose Markdown `parser` reads, with the API
    /// plugin `builtin`, named `api`, reading `source`.
    fn new(parser: &str, builtin: &str, source: &str, files: &[(&str, &str)]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-test-dialects-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let project = Self(dir);
        for (path, text) in files {
            project.write(path, text);
        }
        let config: String = [
            ("markdown", parser),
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

/// The item of `page` with the id `id`: up to the next item.
fn item<'a>(page: &'a str, id: &str) -> &'a str {
    let open = format!("<div class=\"lsd-api-item\" id=\"{id}\"");
    assert!(page.contains(&open), "no {id}: {page}");
    let rest = &page[page.find(&open).unwrap() + open.len()..];
    let end = rest
        .find("<div class=\"lsd-api-item\"")
        .or_else(|| rest.find("</article>"));
    &rest[..end.unwrap()]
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

const DOXYGEN: &str = r"/** Closes. */
void close(int fd);
/**
 * @brief Opens *it*, like \c fopen.
 *
 * -# first
 * -# second
 *
 * @li one
 * @li two
 *
 * It takes @f$ x^2 @f$ steps.
 * @code{.py}
 * f = open(1)  # \c kept
 * @endcode
 * @param[in] a The \b a.
 *
 * Text after the parameter.
 * @retval 0 Fine.
 * @retval 1 Bad.
 * @pre It is closed.
 * @note Take care.
 *
 * Text after the note.
 * @par Speed
 * It is fast.
 * @todo Finish.
 * @see @ref close
 */
int open_a(int a);
";

const DOXYGEN_PAGE: &str =
    "# API\n\n```{c:auto-function} open_a\n```\n\n```{c:auto-function} close\n```\n";

#[test]
fn doxygen_comment() {
    let project = Project::new(
        "parser-myst",
        "apidoc-clang",
        "src/a.h",
        &[("src/a.h", DOXYGEN), ("docs/index.md", DOXYGEN_PAGE)],
    );
    project.build();
    let page = project.page("index.html");
    let item = item(&page, "c.open_a");
    let shown = text(item);
    let code = "f = open(1) # \\c kept";
    assert!(shown.contains(code), "{shown}");
    let prose = shown.replace(code, "").replace("\\( x^2 \\)", "");
    for raw in ['@', '\\', '\u{E000}'] {
        assert!(!prose.contains(raw), "{raw:?} in {prose}");
    }
    in_order(
        item,
        &[
            "<em>it</em>",
            "<code>fopen</code>",
            "<ol",
            "<li",
            "<li",
            "</ol>",
            "<ul",
            "<li",
            "<li",
            "</ul>",
            "x^2",
        ],
    );
    in_order(&shown, &["Return values", "0 Fine.", "1 Bad."]);
    for part in [
        "Precondition It is closed.",
        "Note Take care.",
        "Speed It is fast.",
        "Todo Finish.",
        "a (in) The a .",
    ] {
        assert!(shown.contains(part), "no {part:?} in {shown}");
    }
    // Both paragraphs are the body's: no section holds them.
    for after in ["Text after the parameter.", "Text after the note."] {
        assert!(item.contains(&format!("<p>{after}</p>")), "{item}");
        assert!(
            !shown.contains(&format!("The a . {after}"))
                && !shown.contains(&format!("Take care. {after}")),
            "{shown}"
        );
    }
    in_order(item, &["See also", "href=\"#c.close\""]);
}

#[test]
fn jsdoc_comment() {
    let source = r"/** Closes. */
export function close(): void;
/**
 * Opens, like {@code a<b>}.
 *
 * @param {string} [name=me] - Who.
 * @param at - When, see {@link close}.
 *
 * Text after the parameter.
 * @throws {@link close} Never.
 * @defaultValue 3
 * @author Me
 * @todo Finish.
 * @beta
 * @example <caption>By name</caption>
 * open('x');
 * @see {@link close}
 */
export function open(name?: string, at?: number): void;
";
    let project = Project::new(
        "parser-myst",
        "apidoc-typescript",
        "src/b.ts",
        &[
            ("src/b.ts", source),
            (
                "docs/index.md",
                "# API\n\n```{ts:auto-function} b.open\n```\n\n```{ts:auto-function} b.close\n```\n",
            ),
        ],
    );
    project.build();
    let page = project.page("index.html");
    let item = item(&page, "ts.b.open");
    let shown = text(item);
    for raw in ["@", "\\", "\u{E000}", "caption", "beta"] {
        assert!(!shown.contains(raw), "{raw:?} in {shown}");
    }
    assert!(item.contains("<code>a&lt;b&gt;</code>"), "{item}");
    for part in [
        "name ( string , optional, default: me ) Who.",
        "Default: 3",
        "Todo Finish.",
    ] {
        assert!(shown.contains(part), "no {part:?} in {shown}");
    }
    // A tag's text runs to the next tag.
    in_order(
        item,
        &[
            "<strong>at</strong>",
            "<p>Text after the parameter.</p>",
            "</dl>",
        ],
    );
    // The example is code, under its caption.
    in_order(&shown, &["Example", "By name"]);
    in_order(item, &["By name", "<pre", "open", "</pre>"]);
    in_order(item, &["Raises", "href=\"#ts.b.close\"", "Never."]);
    in_order(item, &["See also", "href=\"#ts.b.close\""]);
}

/// Layouts seen in real headers: a group's comment above, no leading stars, more stars at the end,
/// code indented under its text, and a group tag after a section with code.
#[test]
fn layouts_of_comments() {
    let source = r"/** \defgroup io Input */
/**
    Frees it.

    A second paragraph.
      * one
      * two

    Example:
        @code
        if (x) {
            use(x); // #include
        }
        @endcode

    \param[inout] x The x.
    \return Zero.
    \return Or one.
    \note ```
    raw
    ```
    \ingroup io
**/
int release(int x);
";
    let project = Project::new(
        "parser-myst",
        "apidoc-clang",
        "src/a.h",
        &[
            ("src/a.h", source),
            ("docs/index.md", "# API\n\n```{c:auto-group} io\n```\n"),
        ],
    );
    project.build();
    let page = project.page("index.html");
    let item = item(&page, "c.release");
    assert!(item.contains("A second paragraph."), "{item}");
    in_order(item, &["<ul", "<li>one</li>", "<li>two</li>", "</ul>"]);
    assert!(
        item.contains("if (x) {\n    use(x); // #include\n}\n</code>"),
        "{item}"
    );
    let shown = text(item);
    in_order(&shown, &["x (in, out) The x.", "Zero. Or one."]);
    for raw in ["@", "\\", "*", "ingroup"] {
        assert!(!shown.contains(raw), "{raw:?} in {shown}");
    }
}

#[test]
fn private_remarks_hide_only_themselves() {
    let source = "/**\n * Adds.\n * @privateRemarks Slow.\n * @example ```ts\n * add();\n * ```\n * @group math\n */\nexport function add(): void;\n";
    let project = Project::new(
        "parser-myst",
        "apidoc-typescript",
        "src/b.ts",
        &[
            ("src/b.ts", source),
            ("docs/index.md", "# API\n\n```{ts:auto-group} math\n```\n"),
        ],
    );
    project.build();
    let page = project.page("index.html");
    let shown = text(item(&page, "ts.b.add"));
    in_order(&shown, &["Adds.", "Example", "add();"]);
    for hidden in ["Slow", "group", "math"] {
        assert!(!shown.contains(hidden), "{hidden:?} in {shown}");
    }
}

/// Another Markdown parser reads the comments too (on a reStructuredText
/// page: it has no directives), without the dialect's
/// markup: the sections and references are not the parser's.
#[test]
fn dialects_without_their_parser() {
    let page = "API\n===\n\n.. c:auto-function:: open_a\n\n.. c:auto-function:: close\n";
    let project = Project::new(
        "parser-pulldown-cmark",
        "apidoc-clang",
        "src/a.h",
        &[("src/a.h", DOXYGEN), ("docs/index.rst", page)],
    );
    project.build();
    let page = project.page("index.html");
    let shown = text(&page);
    in_order(&shown, &["Return values", "0 Fine.", "1 Bad."]);
    for part in [
        "Precondition It is closed.",
        "Note Take care.",
        "Todo Finish.",
        "like \\c fopen",
    ] {
        assert!(shown.contains(part), "no {part:?} in {shown}");
    }
    in_order(&page, &["See also", "href=\"#c.close\""]);
}

/// Doxygen's internal text is left out, not its item; with `private`, it
/// is shown.
#[test]
fn internal_text_is_left_out() {
    let project = Project::new(
        "parser-myst",
        "apidoc-clang",
        "src",
        &[
            ("docs/index.md", "# A\n\n```{c:auto-function} f\n```\n"),
            (
                "src/a.h",
                "/** Adds.\n * \\internal\n * Slow.\n * \\endinternal\n * \\param x The x. */\nint f(int x);\n",
            ),
        ],
    );
    project.build();
    let page = project.page("index.html");
    let shown = text(item(&page, "c.f"));
    assert!(
        shown.contains("Adds.") && shown.contains("The x."),
        "{shown}"
    );
    assert!(
        !shown.contains("Slow.") && !shown.contains("internal"),
        "{shown}"
    );
    project.write(
        ".config/lsdocs/api/settings.toml",
        "paths = [\"src\"]\nprivate = true\n",
    );
    project.build();
    let page = project.page("index.html");
    in_order(item(&page, "c.f"), &["Adds.", "Slow.", "The x."]);
}

/// A tag mentioned in code does not hide its item.
#[test]
fn mentioned_tag_does_not_hide() {
    let project = Project::new(
        "parser-myst",
        "apidoc-typescript",
        "src/a.ts",
        &[
            ("docs/index.md", "# A\n\n```{ts:auto-module} a\n```\n"),
            (
                "src/a.ts",
                "/** Reads `@internal` tags. */\nexport function f(): void {}\n/** Hidden.\n * @internal */\nexport function g(): void {}\n",
            ),
        ],
    );
    project.build();
    let page = project.page("index.html");
    assert!(text(item(&page, "ts.a.f")).contains("Reads @internal tags."));
    assert!(!page.contains("Hidden."), "{page}");
}

/// Comments document other items than the one below them: by name, in a
/// group's braces, by copying, or not at all.
#[test]
fn doxygen_comments_from_elsewhere() {
    let source = r"#define API extern
/** \defgroup io Input
 * @{ */
/** Reads.
 * \param n How many. */
API int get(int n);
/** \copydoc get */
int again(int n);
int named(int n);
/** @} */
/** \fn int named(int n)
 * Documented below. */
/** \cond */
/** Hidden.
 * \ingroup io */
int hidden(int n);
/** \endcond */
/** Not in it. */
int other(int n);
";
    let project = Project::new(
        "parser-myst",
        "apidoc-clang",
        "src/a.h",
        &[
            ("src/a.h", source),
            ("docs/index.md", "# API\n\n```{c:auto-group} io\n```\n"),
        ],
    );
    project.build();
    let page = project.page("index.html");
    for id in ["c.get", "c.again"] {
        in_order(&text(item(&page, id)), &["Reads.", "How many."]);
    }
    let named = text(item(&page, "c.named"));
    assert!(named.contains("Documented below."), "{named}");
    for left_out in ["Hidden.", "Not in it.", "copydoc", "defgroup", "@}"] {
        assert!(!page.contains(left_out), "{left_out:?} in {page}");
    }
}

/// `{@inheritDoc}` shows what the item overrides, or what it names.
#[test]
fn jsdoc_comments_are_inherited() {
    let source = "export class Base {\n  /** Runs it.\n   * @param n - How often. */\n  run(n: number): void {}\n}\n\
                  export class Sub extends Base {\n  /** {@inheritDoc} */\n  run(n: number): void {}\n  \
                  /** {@inheritDoc Base.run} */\n  go(n: number): void {}\n}\n";
    let project = Project::new(
        "parser-myst",
        "apidoc-typescript",
        "src/b.ts",
        &[
            ("src/b.ts", source),
            ("docs/index.md", "# API\n\n```{ts:auto-class} b.Sub\n```\n"),
        ],
    );
    project.build();
    let page = project.page("index.html");
    for id in ["ts.b.Sub.run", "ts.b.Sub.go"] {
        let shown = text(item(&page, id));
        in_order(&shown, &["Runs it.", "How often."]);
        assert!(!shown.contains("inheritDoc"), "{shown}");
    }
}

/// Names in doc comments link if they are items, `\ref` finds the sections
/// and anchors of any header, and a label wins over a page's heading.
#[test]
fn doxygen_links() {
    let shapes = r"/** Runs like stop(), not like unknown().
 * See \ref usage, \ref tail and \ref run().
 *
 * | a | b |
 * |---|---|
 * | 1 \internal hidden \endinternal | 2 |
 */
void run();
void stop();
struct Base {
  /** Flushes, unlike halt().
   * \section life Life of it
   * Long. */
  virtual void flush();
  void halt();
};
struct Derived : Base {
  void flush() override;
};
";
    let usage = r"/** Helps.
 * \section usage Using run()
 * So.
 *
 * \anchor tail
 *
 * The end. */
void help();
";
    let project = Project::new(
        "parser-myst",
        "apidoc-clang",
        "include",
        &[
            ("include/shapes.hpp", shapes),
            ("include/usage.hpp", usage),
            ("docs/index.md", "# Home\n\n## Usage\n\nAnother.\n"),
        ],
    );
    project.write(
        ".config/lsdocs/api/settings.toml",
        "paths = [\"include\"]\n\n[pages]\nroot = \"api\"\n",
    );
    project.build();
    let shapes = project.page("api/cpp/shapes.hpp/index.html");
    let run = item(&shapes, "cpp.run");
    in_order(
        run,
        &[
            "href=\"#cpp.stop\"><code>stop()</code></a>, not like unknown().",
            "usage.hpp/index.html#usage\">Using run()</a>",
            "usage.hpp/index.html#tail\">tail</a>",
            "href=\"#cpp.run\"",
            "<td>1",
            "<td>2</td>",
        ],
    );
    assert!(!run.contains("hidden"), "{run}");
    // The override has the comment of the base, and links as it does.
    for id in ["cpp.Base.flush", "cpp.Derived.flush"] {
        let flush = item(&shapes, id);
        in_order(flush, &["unlike <a href=\"#cpp.Base.halt\">", "Life of it"]);
    }
    let usage = project.page("api/cpp/usage.hpp/index.html");
    in_order(
        item(&usage, "cpp.help"),
        &[
            "<section id=\"usage\">",
            "Using <a href=",
            "id=\"tail\"",
            "The end.",
        ],
    );
}
