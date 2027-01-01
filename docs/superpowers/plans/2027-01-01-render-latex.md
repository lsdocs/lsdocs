# LaTeX Renderer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `lsdocs build --format latex` writes the whole project as one LaTeX book that XeLaTeX and LuaLaTeX compile without an error.

**Architecture:** `render` turns each document into LaTeX that does not know its place in the book, and gives it to a collection, so an unchanged page comes from the cache. An `index` hook puts the pages in the order of the navigation, converts the images and writes the files. What is not about LaTeX (the order, where links go, code as colored runs, the colors) is in a module `print` of the SDK, which `render-pdf` will use too.

**Tech Stack:** Rust, lsdocs-plugin-sdk, resvg 0.51, insta snapshots, TinyTeX in tests only.

**Spec:** docs/superpowers/specs/2026-12-31-render-formats-design.md ("Who draws what", "Highlighted code", "The book", "LaTeX")

**Scope:** Step 5 of the design's order of work, and its documentation. `render-pdf` gets its own plan after this one. Fonts from Fontsource (opt-in, for the website, LaTeX and PDF alike) get a design of their own; until then `preamble` names fonts.

## Global Constraints

- Format `latex`: `separate` (goes to `<output_dir>-latex`), `pages: false`, markup `latex`. Not in a build without `--format latex`.
- Files: `<file>.tex`, one file in `pages/` for each document, `lsdocs.sty`, `images/`.
- For XeLaTeX and LuaLaTeX, not pdfLaTeX. lsdocs never runs TeX.
- Packages, all in TinyTeX: `geometry`, `amsmath`, `fontspec`, `unicode-math`, `xcolor`, `graphicx`, `longtable`, `booktabs`, `multirow`, `array`, `enumitem`, `tcolorbox`, `hyperref`, `bookmark`. Besides them only the font package `dejavu`, used if it is there.
- Settings: `title` (default: the site's), `author`, `file` (default: the title as a file name), `paper` (default `a4`), `contents_depth` (default 3), `numbering` (default true), `preamble`, `warn_raw` (default true).
- Nothing is fetched.
- HTML output stays the same to the byte.
- MSRV 1.89 for the new crate. No migration guides; docs never mention what was before.
- ASCII comments and docs, LF, no `unwrap`/`expect`/`panic` outside tests, Conventional Commits ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`.
- Tasks run through `mise exec -- nur ...`; `nur ci` passes before each pull request. The user merges. One tier of pull requests is open at a time; each starts with `nur bump` of what the tier before changed.
- Each limitation that stays gets an issue.

## Review Focus

- Text that TeX reads as its own: `\`, `%`, `#`, `_`, `~`, and `--option`, `"x"`, `` ` `` which TeX's ligatures would change. It is printed as written, in text, code, headings, captions, alternative text and the title. (Task 3)
- Something valid in one place and an error in another: a code block, a list or a table in a table cell, a footnote or an admonition; a footnote in a heading; an empty list, row or document. (Tasks 4, 7)
- A character that no font has (an emoji, Chinese without a font for it): the book compiles, shows `[U+2705]`, and the log names it. (Tasks 3, 7)
- API pages nested deeper than TeX's six lists, and longer than a page: they break across pages and stay indented. (Tasks 5, 7)
- Names that are bad in TeX or on Windows: pages and images with spaces, `#`, `%` or letters outside ASCII, `a.md` beside `a.rst`, and anchors such as `operator%`. Each has its own file or destination. (Tasks 3, 6, 7)

## Order

| Tier | Pull request | Tasks |
|---|---|---|
| 1 | lsdocs-plugin-sdk | 1, 2 |
| 2 | lsdocs-render-latex (new) | 3 to 7 |
| 3 | lsdocs | 8 |
| 4 | lsdocs.github.io | 9 |

Tasks 1 to 8 are all built, with `nur link`, before the pull request of tier 1 is opened; each link is undone before its pull request. The new repository is made from render-html's, as every plugin has one of its own. Creating it on GitHub needs the user's word, which approving this plan gives; it starts with one commit on `main` (licenses, workflows, an empty crate) so that the rest is a pull request to review. Publishing (PyPI, npm, crates.io) is set up by the user before the first release, as `lsdocs-org/docs/releasing.md` says; nothing here publishes.

A fresh reviewer reads each tier before its pull request is opened. With tier 2, the user gets the compiled PDF of the sample site.

## Settled by trial

Compiled with TinyTeX in both engines, 2027-01-01. `lsdocs.sty` keeps to these:

- Headings relative to the page work: the book sets `\lsdpage{<depth>}` before `\input`, and the page says `\lsdheading{<level in the page>}{<anchor>}{<plain title>}{<title>}`. The anchor goes inside the title, as one after it adds an empty paragraph.
- Code is one paragraph for each line, `\lsdline{...}`, with `\lsdsp` for a space. So it may hold links and colors, wraps, and can be in cells, footnotes and boxes, where verbatim text cannot.
- `\setlistdepth{20}` and redefined lists (`enumitem`) allow deep nesting. API bodies are lists, not boxes, as a box in a box does not break across pages.
- A footnote is a mark in its place and its text after the outermost table or box around it, by the number that the mark kept. Texts inside a box would get letters. A second mark of one footnote repeats the number.
- `longtable` needs `\LTleft=\@totalleftmargin`, or it ignores the indentation. It cannot be in a box or a cell: there a table is a `tabular`.
- Latin Modern has no box drawing, check marks or `<=` as one character. `\iffontchar` finds that, and `\lsdsym{...}` then takes `DejaVuSansMono.ttf`.
- TeX engines put the fonts they use into the PDF by themselves.
- An SVG becomes a PNG with resvg, not a PDF with svg2pdf as the design says. Both make lsdocs about 4 MB larger (of 70), with the text in images, which would disappear without a word if that feature were off. But img-gen uses resvg 0.51, so the social cards will not add it again, while svg2pdf and its successor krilla-svg each bring another version of its parser (usvg 0.45 and 0.47). The price: a diagram is a picture of four times its size in pixels (384 dpi), whose text cannot be selected.

---

### Task 1: The book's order, and where links go (lsdocs-plugin-sdk)

**Files:** Create `crates/plugin-sdk/src/print/mod.rs`, `src/print/outline.rs`, `src/print/links.rs`. Modify `src/lib.rs` (`pub mod print;`).

**Interfaces:** Produces, in `lsdocs_plugin_sdk::print`

```rust
/// transform-nav's collection `nav-tree`, in the same shape as it writes it.
pub const NAV_TREE: Collection<NavTree> = Collection::new("nav-tree");
pub struct NavTree { pub home: Option<NavItem>, pub items: Vec<NavItem> }
pub struct NavItem { pub title: String, pub source: Option<String>, pub section: bool, pub children: Vec<NavItem> }

pub enum Entry {
    /// A group at the top of the tree.
    Part { title: String },
    /// A directory without a page, or a group below the top.
    Heading { title: String, depth: u8 },
    /// Depth 1 is a chapter. `title` is the navigation's, for a page that has no heading.
    Page { source: String, depth: u8, title: Option<String> },
}
pub struct Outline {
    /// The home page, an introduction without a number.
    pub home: Option<String>,
    pub entries: Vec<Entry>,
    /// Pages the tree does not have, which `entries` ends with.
    pub loose: Vec<String>,
}
pub fn outline(tree: Option<&NavTree>, sources: &[String]) -> Outline;

pub enum Target {
    /// In the book. No anchor: the page's start.
    Book { document: String, anchor: Option<String> },
    Url(String),
    /// A file that is no page, with no address: show the text only.
    Nowhere,
}
pub fn link_target(from: &str, link: &Link, site: &SiteInfo) -> Target;
```

- [ ] **Step 1: Failing tests** in `outline.rs`:
  - `follows_the_tree`: home `index.md`; a page `guide/index.md` with the child `guide/install.md`; the group `More` with `faq.md`. Gives `home: index.md`, then `Page guide/index.md 1`, `Page guide/install.md 2`, `Part More`, `Page faq.md 1`.
  - `a_directory_without_a_page_is_a_heading`: `section: true` without `source` at the top is `Heading` with depth 1, its pages have depth 2. A group inside an item is a `Heading` too.
  - `without_a_tree_paths_in_order`: `["b.md", "a/z.md", "index.md"]` gives home `index.md`, then `a/z.md`, `b.md`, all depth 1, `loose` empty.
  - `pages_not_in_the_tree_come_last`: in the order of their paths, depth 1, in `entries` and in `loose`.
  - `a_page_is_in_the_book_once`, and one that the tree has and `sources` does not is left out.
- [ ] **Step 2: Failing tests** in `links.rs`, from `guide/a.md`: a target with document and anchor is `Book`; only an anchor is `Book` in `guide/a.md`; `LinkTarget.url` and `https://x.y`, `mailto:a@b.c` are `Url`; the URL `b.md#c` without a target is `Book { guide/b.md, c }`, `#c` is `Book { guide/a.md, c }`; `../files/x.zip` is `Nowhere`, and with `base_url` `https://e.org/d/` it is `Url("https://e.org/d/files/x.zip")`; with `base_url` `/d/`, a path and no address, `Nowhere`.
- [ ] **Step 3:** Run `nur test`. Expected: does not compile.
- [ ] **Step 4:** Implement. A relative URL goes to a page if `html::rewrite_link` changes it. `NavItem`'s shape is written by hand, as in transform-nav, because it is recursive.
- [ ] **Step 5:** `nur test` passes. Commit `feat: the order and the links of a printed book`.

### Task 2: Code and colors for print (lsdocs-plugin-sdk)

**Files:** Create `crates/plugin-sdk/src/print/code.rs`, `src/print/colors.rs`.

**Interfaces:** Produces, in `lsdocs_plugin_sdk::print`

```rust
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Style { pub color: Option<Rgb>, pub bold: bool, pub italic: bool }
pub struct Rgb(pub u8, pub u8, pub u8);
/// How the default theme shows a scope in light mode; `None`: as what is around it.
pub fn scope_style(scope: &str) -> Option<Style>;
/// The color of an admonition of this kind; an unknown one has that of `note`.
pub fn admonition_color(kind: &str) -> Rgb;

/// A piece of code with one look. Has no line break.
pub struct Run<'a> { pub text: String, pub style: Style, pub link: Option<&'a Link>, pub name: bool }
pub struct Code<'a> {
    pub lines: Vec<Vec<Run<'a>>>,
    pub title: Option<String>,
    /// The number of the first line, if lines are numbered.
    pub first_number: Option<u32>,
    /// From 1, counted from the block's first line.
    pub emphasized: Vec<RangeInclusive<u32>>,
}
impl<'a> Code<'a> {
    /// From a code block, or a `custom:highlight`. `names`: byte ranges of
    /// its text, as `api-signature` has them.
    pub fn of(node: &'a Node, names: &[Range<usize>]) -> Option<Code<'a>>;
}
```

- [ ] **Step 1: Failing tests** `scope_colors`: `comment.line` is `#6e7781` in italics; `keyword`, `storage.type` `#3f6ec6`; `string` `#1c7d4d`; `constant`, `support`, `entity.other.attribute-name` `#a846b9`; `entity.name`, `variable.function` `#6e42c1`; `entity.name.tag` `#d33a2c`; `variable.parameter` `#b45c00`; `invalid` `#cf222e`; `markup.heading` `#3f6ec6` in bold; `punctuation` is `None`. `admonition_colors`: `note` and an unknown kind `#448aff`, `warning` `#ff9100`, `danger` `#ff1744`, `tip` `#00bfa5`, `deprecated` `#ff5252`.
- [ ] **Step 2: Failing tests** `tokens_become_runs`: `[["comment.line", [["punctuation", ["//"]], " a\n b"]], "x"]` is two lines; `//` has the comment's look. `links_cut_runs`: a link over half of a token gives two runs with one style. `other_text_wins`: a block whose children have other text than `value` shows the children, without colors. `names_are_marked`. `a_last_line_break_is_no_line`, and empty code is no line. `info_options`: `linenos lineno-start=5 emphasize-lines=1,3-4 title="a b"` and MkDocs' `linenums="5" hl_lines="1 3-4"` give the same numbers and lines.
- [ ] **Step 3:** Run `nur test`. Expected: does not compile.
- [ ] **Step 4:** Implement. Values are those of `_base.scss`, `_code.scss` and `_admonitions.scss` of render-html's default theme; a comment in each place names the other. As in the theme, a scope's words match in any place (`.hl-variable.hl-function`).
- [ ] **Step 5:** `nur ci` passes. Commit `feat: code as colored runs, and the colors for print`.

### Task 3: The crate, text, and a book of pages (lsdocs-render-latex)

**Files:** Create the repository from `lsdocs-render-html`: workflows, `nurfile`, `scripts/`, `renovate.json`, licenses, `AGENTS.md`, `README.md`, without what is about themes, Sass, TypeScript and Node.js. `crates/render-latex/`: `Cargo.toml`, `pyproject.toml`, `build.rs`, `src/bin/lsdocs-render-latex.rs`, `src/{lib,options,escape,page,inline,book}.rs`, `src/lsdocs.sty`, `tests/{site,executable}.rs`. Modify `scripts/org.nuon`.

**Interfaces:** Produces

```rust
pub fn plugin() -> Plugin;                       // "render-latex"

// escape.rs
pub fn text(s: &str) -> String;                  // for a paragraph, heading, caption
pub fn code(s: &str) -> String;                  // one line, spaces as \lsdsp{}
pub fn url(s: &str) -> String;                   // for \href
/// For file names, destinations and footnotes: characters other than
/// `A-Za-z0-9./-` and a `.` at the start of a part are `=` and two hex digits
/// for each byte.
pub fn name(s: &str) -> String;
pub fn destination(document: &str, anchor: Option<&str>) -> String;   // "guide/a.md:install"

// page.rs
/// What `render` writes for each document, to the collection `latex-pages`.
pub struct Page {
    pub text: String,
    pub title: Option<String>,
    pub starts_with_heading: bool,
    pub excluded: bool,                          // nav_exclude
    pub anchors: Vec<String>,                    // destinations
    pub links: Vec<Place>,                       // destinations it links to
    pub images: Vec<Place>,                      // paths, see Task 6
}
pub struct Place { pub name: String, pub span: Option<Span> }
pub fn page(doc: &Document, options: &Options, ctx: &Context) -> (Page, Vec<Diagnostic>);

// book.rs: Hook::project("book", Stage::Index).formats(&["latex"]),
// reads latex-pages, latex-drawn-files, NAV_TREE and FILES, writes FILES
```

- [ ] **Step 1: Failing tests** `escape.rs`: `text("50% of #1 {a_b} ~ ^ \\ $ &")` has each as its own command or escaped; `text("--a 'b' \"c\" `d`")` is `-{}-a \textquotesingle{}b\textquotesingle{} \textquotedbl{}c\textquotedbl{} \textasciigrave{}d\textasciigrave{}`; a no-break space is `~`, a soft hyphen `\-`; U+FE0F, zero width joiners and control characters are left out; a character from U+0250 up, but for general punctuation, is `\lsdsym{...}`. `code("a  b")` keeps both spaces; after `/ . , _ : (` a line may break. `name("a b#\u{e9}.md")` is `a=20b=23=C3=A9.md`; `name("../x")` has no part that is `..`.
- [ ] **Step 2: Failing tests** `page.rs`, as snapshots: paragraphs, emphasis, strong, sub- and superscript, inline code, line breaks, links (`Url`: `\href`; `Book`: `\lsdlink{destination}{...}`; `Nowhere`: the text), quotes, lists (nested, numbered from 4, with checked items), definition lists, a thematic break, anchors and object targets. `levels_follow_sections`: a page with the sections 1 > 2 > 3, whose headings say 1, 3, 5, writes `\lsdheading` with 0, 1, 2. `a_heading_has_a_plain_title` for the contents and bookmarks. `math`: inline in `\(...\)`, display in `\[...\]`; display that begins with an environment of its own (`align`, `gather`, `equation`, `multline`, each also with `*`) as it is; `a &= b \\ c &= d` in `aligned`; blank lines are left out. `raw`: `latex` is used; `html` is left out, with one warning for the document, and none with `warn_raw = false`.
- [ ] **Step 3: Failing tests** `tests/site.rs`, with `testing::run` over documents and a tree: `files_of_the_book` (names and contents, as snapshots): the main file has the class `book` with `a4paper,oneside`, the title, the author, `\tableofcontents`, the home page through `\lsdintro`, then `\lsdpage{1}\input{pages/guide/a.md}` and so on, `\part{...}` for a group. `a_page_without_a_heading_gets_its_title`. `a_link_to_nothing`: the main file says `\lsdmissing{x.md:gone}`, for which `\lsdlink` prints only the text. `a_page_not_in_the_tree_warns`, and with `nav_exclude` does not. `options`: `paper`, `contents_depth`, `numbering = false`, `file`, and `preamble`, whose text comes after `\usepackage{lsdocs}`; a missing preamble is an error that names the path; a wrong setting is an error that names the setting. `file_names`: the title `A/B: "c"` gives `A-B-c.tex`; no title gives `book.tex`. `a_hidden_collision`: `a.md` and `a.rst` are `pages/a.md.tex` and `pages/a.rst.tex`.
- [ ] **Step 4:** Run `nur test`. Expected: does not compile.
- [ ] **Step 5:** Implement. The cache key is the site's `base_url` and the options that change a page. The preamble is a dependency of the hook. `lsdocs.sty` offers `\lsdocsfallback{<font>}`, which a preamble uses to name the font for what the main one lacks; a character that no font has is `[U+....]` and a warning in the log. After a part, `\lsdendpart` lets a chapter that no group has start at the top again in bookmarks. No text in `lsdocs.sty` comes from the project.
- [ ] **Step 6:** `nur ci` passes. Commits `chore: repository`, `feat: documents as a LaTeX book`.

### Task 4: Tables and footnotes (lsdocs-render-latex)

**Files:** Create `src/{table,footnote}.rs`; modify `src/page.rs`, `src/lsdocs.sty`.

**Interfaces:** `page.rs` gets a place, which decides what may be used:

```rust
#[derive(Clone, Copy, PartialEq)]
pub enum Within { Page, Boxed /* an admonition or a footnote */, Cell }
pub enum Columns { Natural, Shares(Vec<f32>) }   // shares of \linewidth, sum 1
pub fn columns(table: &Table) -> Columns;
```

- [ ] **Step 1: Failing tests** `columns`: cells of one line whose longest add up to at most 60 characters: `Natural`. Else, or if a cell holds blocks, shares by the longest text in each column, each counted as 6 at the least and 40 at the most.
- [ ] **Step 2: Failing tests**, as snapshots: a table with a header, alignment and a stub column; `colspan` and `rowspan` in one table, with the cells below a `rowspan` left empty; rows of different lengths; no rows at all writes nothing; a table `Within::Page` is a `longtable` whose header repeats, others are a `tabular`; a list and a code block in a cell.
- [ ] **Step 3: Failing tests** footnotes: the mark is `\lsdfootmark{name}` in its place, and `\lsdfoottext{name}{...}` comes after its paragraph; from a heading, a caption, a table or an admonition, after the outermost of them; a second reference has a mark only; a footnote that names another; a reference without a definition is its label in a superscript; a definition without a reference is left out; two pages with the label `1` have different names.
- [ ] **Step 4:** Run `nur test`. Expected: FAIL.
- [ ] **Step 5:** Implement, `nur ci` passes. Commit `feat: tables and footnotes`.

### Task 5: Code, admonitions, API items and plugins' nodes (lsdocs-render-latex)

**Files:** Create `src/{code,api}.rs`; modify `src/page.rs`, `src/inline.rs`, `src/lsdocs.sty`.

**Interfaces:** Consumes `print::{Code, Style, admonition_color}`.

- [ ] **Step 1: Failing tests** code, as snapshots: colors as `\lsdtok{3F6EC6}{...}`, bold and italics; a link in a signature; a title and a caption; line numbers from 5; emphasized lines; an empty line keeps its height; a tab is four spaces.
- [ ] **Step 2: Failing tests** admonitions: `\begin{lsdadmonition}{448AFF}{Note}`; `seealso` has the title `See also`; one that folds is open.
- [ ] **Step 3: Failing tests** API: an `api-item` with two signatures and a nested member gives its anchor, `lsdsignature` with the name in bold, and `lsdbody` in `lsdbody`; `api-field` has its title in bold; `toc` and `backlinks` write nothing. `toctree`: nothing for its pages, which are the book's chapters; entries that go to another site stay as a list of links, under the caption if it has one.
- [ ] **Step 4: Failing tests** other `custom` nodes: an inline one follows its `html_tag` (`strong`, `b` bold; `em`, `i`, `cite`, `dfn` italics; `code`, `kbd`, `samp` code; else its children); a block with `html_tag` `pre` (`productionlist`) is code with its links; `h1` to `h6` (`rubric`) is a bold line; `centered` is centered; a directive that nobody handled shows its content with a warning, as in HTML; a node without children warns once for its kind.
- [ ] **Step 5:** Run `nur test`. Expected: FAIL.
- [ ] **Step 6:** Implement, `nur ci` passes. Commit `feat: code, admonitions and API items`.

### Task 6: Images (lsdocs-render-latex)

**Files:** Create `src/images.rs`; modify `src/{page,book}.rs`, `src/lsdocs.sty`, `Cargo.toml` (`resvg` without default features, with `text`, `system-fonts`, `memmap-fonts` and `raster-images`).

**Interfaces:** Produces

```rust
/// The path an image's URL means: from the document, or with a leading `/`
/// from the source directory. `None`: on another site.
pub fn path(from: &str, url: &str) -> Option<String>;
/// Its file in `images/`: `name(path)`, and `.png` after that for an SVG.
/// `None`: no type LaTeX takes.
pub fn file(path: &str) -> Option<String>;
/// A CSS length in TeX: `50%` is `0.5\linewidth`, `200px` is `150bp`.
pub fn length(css: &str) -> Option<String>;
/// An SVG as a PNG, four times its size in pixels, and its size in CSS pixels.
pub fn rasterize(svg: &[u8], dir: &Path) -> Result<(Vec<u8>, f32, f32), String>;
```

- [ ] **Step 1: Failing tests** for the three: `png`, `jpg`, `jpeg`, `pdf` and `svg` have a file, `gif` and `webp` do not; `em`, `ex`, `pt`, `cm`, `mm`, `in`, `px`, `%` and a bare number (pixels); `auto` is `None`.
- [ ] **Step 2: Failing tests** pages: `\lsdimage{<file>}{<width>}{<height>}{<alternative text>}`; a figure with a caption; an image in a line of text. An image that is not in the book is its alternative text.
- [ ] **Step 3: Failing tests** book: an image in the source directory is in `images/` once, though two pages show it; one from a plugin's `files` or a drawing (an icon) comes before one in the source directory; an SVG of 10 by 20 pixels becomes a PNG of 40 by 80, and the main file gives its size, `\lsdimagesize{<file>}{7.5bp}{15bp}`, as the PNG has none that TeX reads; one larger than 8000 pixels on a side then is scaled to that; one that is missing, remote, of another type or not valid SVG is one warning at its place, and `\lsdimage` shows the alternative text as the file is not there; the images are dependencies of the hook, those that are missing included; no image leaves the source directory through `..`.
- [ ] **Step 4:** Run `nur test`. Expected: FAIL.
- [ ] **Step 5:** Implement. `\lsdimage` scales down what is wider than the line. `nur ci` and `nur deny` pass. Commit `feat: images`.

### Task 7: Compile it (lsdocs-render-latex)

**Files:** Create `crates/render-latex/tests/compile.rs`, `crates/render-latex/tests/book/` (documents as JSON). Modify `nurfile`, `.github/workflows/ci.yml`, `README.md`, `AGENTS.md`.

**Interfaces:** Produces `nur test latex`, which runs the ignored tests of `compile.rs` with the TeX on PATH; `fn problems(log: &str) -> Vec<String>`.

- [ ] **Step 1: Failing test** `reads_a_log` (not ignored): finds `! Undefined control sequence`, `Missing character`, `There were undefined references`, `has been referenced but does not exist`, `multiply defined`, and our warning for a character without a font; a clean log has none.
- [ ] **Step 2: The book** has all that Review Focus names: every special character in text, code, a heading, a caption and a title; each block inside each other (cell, footnote, admonition, list, quote); empty list, row and document; API items ten deep and over several pages; all footnote cases of Task 4; formulas in each form of Task 3; page and image names with spaces, `#`, `%`, accents; a link to a missing page; an SVG with text.
- [ ] **Step 3: Tests** `compiles_with_xelatex`, `compiles_with_lualatex`: `latexmk -interaction=nonstopmode` in a folder of its own, both at the same time, `max_print_line=10000` so that lines of the log are whole; exit code 0, `problems` empty, a PDF. `an_unknown_character_compiles`: an emoji gives our warning and a PDF. Without `latexmk` they fail and say what to install.
- [ ] **Step 4:** Run `nur test latex`. Expected: what fails is fixed in `lsdocs.sty` or the renderer, each with a snapshot or a unit test first. Then it passes, and the pages are looked at in the PDF.
- [ ] **Step 5: CI** a job `latex` on Ubuntu, macOS and Windows: TinyTeX by an action pinned to a commit, `tlmgr install` of the packages and `dejavu`, `nur test latex`, the PDF and the log kept as an artifact when it fails.
- [ ] **Step 6:** `nur ci` passes. Commit `test: compile the book in both engines`.

### Task 8: Built into lsdocs (lsdocs)

**Files:** Modify `Cargo.toml`, `crates/cli/Cargo.toml` (feature `render-latex`, on by default), `crates/cli/src/main.rs`, `crates/runtime/src/plugins.rs`, `scripts/org.nuon`, `tests/site/lsdocs.toml`, `tests/site/.config/lsdocs/latex/settings.toml`, `crates/cli/tests/sample_site.rs` and its snapshots, `nurfile`, `.github/workflows/ci.yml`, `README.md`.

- [ ] **Step 1: Failing tests** `sample_site_as_latex`: `build --format latex` of the sample site, each text file as a snapshot, the order as in the navigation. `both_at_once`: `--format html,latex` gives the files that each gives alone. `a_second_build_is_from_the_cache`: no page is rendered again. `html_is_the_default`: `build` makes no `-latex` folder.
  `toctrees_are_the_book`: an `index.rst` with a captioned, a hidden and a nested toctree, and an entry to another site: the caption is a part, the pages are chapters and sections in that order, each once, and the link is in the introduction.
- [ ] **Step 2:** Run them. Expected: FAIL, `no configured plugin renders latex`.
- [ ] **Step 3:** Register the builtin. The snapshot of the HTML does not change.
- [ ] **Step 4:** `nur test latex` compiles the sample site in both engines, with the same checks of the log; a CI job does it on Ubuntu. The renderer's own book covers the other systems.
- [ ] **Step 5:** Compile the documentation of lsdocs.github.io and the API pages of apidoc's examples by hand, and read the PDFs. What is wrong is fixed with a test, or becomes an issue.
- [ ] **Step 6:** `nur ci`, `nur deny`, `nur msrv` pass. Commit `feat: LaTeX output`.

### Task 9: Documentation (lsdocs.github.io)

**Files:** Modify the guide for formats and the lists of plugins; create the page of `render-latex`.

- [ ] **Step 1:** The page: what it writes; the settings; `latexmk -xelatex <file>.tex`; the packages, with the `tlmgr install` line; changing fonts and layout with `preamble`, with an example for Chinese (`\lsdocsfallback`); images, and what becomes of raw HTML; that a formula is TeX's to judge, so one that KaTeX accepts may be an error.
- [ ] **Step 2:** `nur ci` passes with `LSDOCS_BIN` of Task 8. Commit `docs: LaTeX output`.

## Calls made here

- `print` is a module of the SDK, not a crate: two renderers use it, and it adds no dependency.
- There is one tree. sphinx-addons turns toctrees into `nav_children`, transform-nav makes its tree of them, and the book's parts, chapters and contents are that tree, hidden toctrees included. So the list that a toctree also draws on its page is not printed again.
- SVG images become PNG, which changes the design's `svg2pdf` (see "Settled by trial").
- The renderer draws the nodes of sphinx-addons from their `html_tag`. They need no drawing of their own, so that repository does not change.
- `warn_raw` is the name of the setting for raw HTML.
- Every system compiles the renderer's own book, and Ubuntu also the sample site. The design has the sample site on every system.
- Figures stay where they are written and have no numbers, as in HTML.
