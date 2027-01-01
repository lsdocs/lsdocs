# Render Formats Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `lsdocs build --format html,pdf` makes several formats concurrently, `only` is settled for each, and plugins draw their own nodes through `host/render`.

**Architecture:** The host parses once, then gives each format a run of its own (hooks, render, `index`, `audit`) over the same plugins. Requests carry the format, the SDK keeps collections by it, and a result that runs share is computed once by its cache key. Before a renderer draws a document, the SDK sends the nodes that plugins draw to the host, which asks their plugins.

**Tech Stack:** Rust (tokio, serde, MessagePack, blake3), lsdocs-protocol, lsdocs-plugin-sdk with its Python, Node.js and Lua bindings, syntect, insta snapshots.

**Spec:** docs/superpowers/specs/2026-12-31-render-formats-design.md

**Scope:** Steps 1 to 4 of the design's order of work, and their documentation. `render-latex` and `render-pdf` get a plan each when this one is merged: they are separate programs, written against the interfaces this plan makes, and the PDF's starts with the trial of `mitex`.

## Global Constraints

- Without `--format`, a build makes `html`, and its output is the same to the byte as before this plan.
- `--format` takes names with commas between them. All are checked before anything is built.
- `lsdocs serve` and `lsdocs lint` are for `html`.
- A format with `separate` goes to `<output_dir>-<name>`.
- `host/render` stops after 32 levels, with an error that names the kind.
- `draw` requests do not count for `max_concurrency`.
- Tags true in `only` for a format: its name and its markup, each also with `format_` and `builder_` before it; `print` for `latex` and `pdf`.
- The protocol becomes `0.11.0`. The old form of `formats` is not read.
- No migration guides; docs never mention what was before.
- ASCII comments and docs, LF, no `unwrap`/`expect`/`panic` outside tests, Conventional Commits ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`.
- Tasks run through `mise exec -- nur ...`; `nur ci` passes before each pull request. The user merges. One tier of pull requests is open at a time; each starts with `nur bump` of what the tier before changed.

## Review Focus

- A plugin that cannot be cached, in a build of two formats: it runs for each format, and one format's collections never reach the other's hooks. (Tasks 2, 6)
- One format fails while the other runs: the other's files are written, the failed one's old files stay, and the command fails. (Task 7)
- A cached page whose drawing read a file (an icon's SVG) that has changed since: it is drawn again. (Tasks 1, 2, 9)
- A button or an icon inside a heading, a list, a table cell or a tab: drawn once, in its place, and the search index, the title and the table of contents have the same text as before. (Tasks 5, 10)
- `lsdocs build`, then `--format pdf`, then `lsdocs build` again: the third takes all of its results from the cache, and no build deletes the other's files. (Task 7)

## Order

| Tier | Pull requests | Tasks |
|---|---|---|
| 1 | lsdocs-protocol | 1 |
| 2 | lsdocs-plugin-sdk | 2, 3 |
| 3 | lsdocs-sphinx-addons, lsdocs-ext-ref, lsdocs-versions, lsdocs-transform-highlight, lsdocs-extras | 4, 5 |
| 4 | lsdocs-render-html | 10 |
| 5 | lsdocs | 6, 7, 8, 9 |
| 6 | lsdocs.github.io | 11 |

The host comes last, as it takes every plugin in one `nur bump`. So that it does not find a flaw in the protocol then, Tasks 1 to 10 are all built, with `nur link`, before the pull request of tier 1 is opened; each link is undone before its pull request.

Before a repository is worked on, its clone is on the current `main`. lsdocs-extras has a change of its `Cargo.lock` that is not ours and is behind `main`: work in a git worktree of it and leave the change alone.

A fresh reviewer reads each tier before its pull requests are opened.

---

### Task 1: The wire (lsdocs-protocol)

**Files:** Modify `crates/protocol/src/lib.rs`, `spec/wire.md`, `AGENTS.md`, `tools/gen/src/examples.rs`; regenerate `schema/`, `fixtures/`, `api/`.

**Interfaces:** Produces

```rust
pub const PROTOCOL_VERSION: &str = "0.11.0";

/// The format a request is for.
pub struct FormatInfo { pub name: String, pub markup: String }

/// A format a plugin renders.
pub struct RenderFormat {
    pub name: String,
    /// Defaults to `name`.
    pub markup: Option<String>,
    pub separate: bool,      // default false
    pub pages: bool,         // default true
}
impl RenderFormat { pub fn info(&self) -> FormatInfo; }
impl From<&str> for RenderFormat;    // the name, and the defaults
// RenderCapability.formats: Vec<RenderFormat>

// Data::Format(Empty)                       on the wire {"format": {}}
// HookDecl.formats: Vec<String>             empty: all
// HookDocumentParams, HookProjectParams, CollectionParams: format: FormatInfo
// RenderParams.format: FormatInfo
// RenderResult.dependencies: Vec<String>    as in ParseResult
// NodeDefinition.draws: Vec<String>         markups
// InitializedParams.drawn: BTreeMap<String, Vec<String>>
//     for a renderer: by markup, the kinds that plugins draw

/// Parameters of `draw` (host to plugin) and `host/render` (plugin to host).
pub struct DrawParams { pub format: FormatInfo, pub source: String, pub nodes: Vec<Node> }
/// Result of both.
pub struct DrawResult {
    /// For each node what stands for it; `None`: not drawn.
    pub drawn: Vec<Option<Vec<Node>>>,
    pub files: Vec<FileEntry>,
    pub diagnostics: Vec<Diagnostic>,
    pub dependencies: Vec<String>,
}
// request::Draw = "draw", request::HostRender = "host/render"
```

- [ ] **Step 1: Failing tests** `a_format_has_defaults`: `{"name": "pdf"}` reads as `pages: true`, `separate: false`, and `info()` is `{name: "pdf", markup: "pdf"}`; with `"markup": "typst"` its markup is `typst`. `format_is_a_read`: `Data::Format` is `{"format": {}}`, and its `kind_pattern` is `None`. `draw_answers_line_up`: a `DrawResult` with `drawn: [null, [raw]]` goes to MessagePack and back.
- [ ] **Step 2:** Run `nur test`. Expected: does not compile.
- [ ] **Step 3:** Implement, with the `schema` derives and `skip_serializing_if` of the fields beside them.
- [ ] **Step 4:** `spec/wire.md`: the fields; a section "Several formats at once" (collections are by format and name; a hook that declares no `format` read must not depend on it, as its result may be shared); a section `host/render` with the steps and the limit of the design, and that `files` may be read by `index` hooks, which get the entries of hooks before render. Version notes for `0.11.0`.
- [ ] **Step 5:** `nur gen`, read the diff, `nur ci` passes. Commit `feat!: formats of a build, and drawing nodes through the host`.

### Task 2: Formats in the SDK (lsdocs-plugin-sdk)

**Files:** Modify `crates/plugin-sdk/src/hooks.rs`, `src/lib.rs`, `src/cli.rs`; `crates/plugin-sdk-bindings/src/lib.rs`; `bindings/{python,node,lua}` and their type stubs.

**Interfaces:** Consumes Task 1. Produces

```rust
// Renderer::formats(&self) -> Vec<RenderFormat>
impl<S> Hook<S> {
    /// Only for these formats.
    pub fn formats(self, names: &[&str]) -> Self;
    /// Reads the format, so `Context::format` has it.
    pub fn reads_format(self) -> Self;
}
impl Context {
    /// The format of the request. An error in a hook that does not declare
    /// `reads_format`; a renderer and a drawing always have it.
    pub fn format(&self) -> PluginResult<&FormatInfo>;
}
// Collections are keyed by (format name, collection name).
// testing::run_hooks and friends run for `html`;
pub fn testing::context_for(setup: &Setup, format: FormatInfo) -> Context;
```

- [ ] **Step 1: Failing tests** `collections_are_kept_by_format`: after `collection` with `nav` for `html` and for `pdf`, a hook run for each reads its own entries, and a second delivery for `pdf` leaves those of `html`. `concurrent_hooks_read_their_own`: 50 hooks of each format at once on a multi-thread runtime, each sees only its format's. `format_needs_a_declaration`: `ctx.format()` in a hook without `reads_format` is an error whose text has `reads_format`. `a_hook_declares_its_formats`: `.formats(&["html"])` is `"formats": ["html"]` in the capabilities.
- [ ] **Step 2:** Run `nur test`. Expected: does not compile.
- [ ] **Step 3:** Implement. `Context` holds the request's format and gives it to `Collections::read` and `raw`; the cache of decoded entries has the format in its key too.
- [ ] **Step 4:** Bindings: `formats` of a renderer takes names or objects (`{name, markup, separate, pages}`), a hook takes `formats` and `reads_format` in the style of its other options, and the context has `format`. A test in each binding does what `collections_are_kept_by_format` does.
- [ ] **Step 5:** `nur ci` passes. Commit `feat!: hooks and collections for each format`.

### Task 3: Drawing nodes (lsdocs-plugin-sdk)

**Files:** Create `crates/plugin-sdk/src/draw.rs`, `crates/plugin-sdk/src/html.rs`; modify `src/lib.rs`, the bindings and stubs.

**Interfaces:** Produces

```rust
pub trait Draw: Send + Sync + 'static {
    /// What stands for `node`; `None` if the plugin does not draw it.
    fn draw(&self, node: &Custom, out: &mut Drawing, ctx: &Context)
        -> impl Future<Output = PluginResult<Option<Vec<Node>>>> + Send;
}
impl Plugin {
    /// Draws the nodes of `kind` (`"custom:button"`) in `markups`.
    pub fn draw(self, kind: &str, markups: &[&str], handler: impl Draw) -> Self;
}
pub struct Drawing { /* the page's source; files; diagnostics; dependencies */ }
impl Drawing {
    pub fn source(&self) -> &str;
    pub fn raw(&self, text: impl Into<String>) -> Node;   // in the request's markup
    pub fn file(&mut self, file: FileEntry);
    pub fn depends_on(&mut self, path: impl Into<String>);
    pub fn diagnostic(&mut self, diagnostic: Diagnostic);
}
// Renderer::draws_itself(&self, ctx: &Context) -> Vec<String>   default: none
// Renderer::render gets the document with its nodes drawn
impl Context {
    /// For a renderer: the files that the drawings of this document name.
    pub fn drawn_files(&self) -> &[FileEntry];
}
pub mod html {
    pub fn escape(text: &str) -> String;
    pub fn output_path(source: &str) -> String;
    pub fn link_href(from: &str, link: &Link) -> String;
}
pub fn testing::context_with_plugins(plugin: &Plugin, setup: &Setup, others: Vec<Plugin>) -> Context;
```

`html` is what render-html's `body.rs` has under these names, `rewrite_link` included, with its tests.

- [ ] **Step 1: Failing tests** in `draw.rs`: `a_page_is_one_request`: a document with a drawn node in a paragraph, in a list and in a table cell makes one `host/render` with three nodes in document order, and each answer is in its place. `the_outermost_node_is_sent`: a drawn node within a drawn node is not sent on its own. `no_request_without_drawn_nodes`. `a_renderer_keeps_its_own`: kinds in `draws_itself` are not sent. `null_leaves_the_node`. `a_short_answer_is_an_error`: `drawn` of another length fails that document. `what_drawing_read_is_kept`: dependencies and diagnostics of the answer are in the `RenderResult`, and its files in `ctx.drawn_files()`. `drawing_needs_a_definition`: `.draw` of a kind that `defines` lacks fails `setup`.
- [ ] **Step 2:** Run `nur test`. Expected: does not compile.
- [ ] **Step 3:** Implement. `.draw` fills `draws` of the kind's `NodeDefinition`. The plugin's `draw` request calls the handler of each node in order. The renderer's part runs in `Plugin::render`, before the trait's `render`.
- [ ] **Step 4:** Bindings: `draw(kind, markups, handler)`, whose handler gets the node and a context with `source`, `format`, `raw(text)`, `file(...)`, `depends_on(path)`, and gives a list of nodes or nothing. A test in each draws a button with a link in it.
- [ ] **Step 5:** `nur ci` passes. Commit `feat: plugins draw their nodes`.

### Task 4: The plugins of one tier (sphinx-addons, ext-ref, versions, transform-highlight)

**Files:** Modify `lsdocs-sphinx-addons/crates/sphinx-addons/src/{lib,directives,tests}.rs`; `lsdocs-ext-ref/crates/ext-ref/src/lib.rs`; `lsdocs-versions/crates/versions/src/lib.rs`; `lsdocs-transform-highlight/crates/transform-highlight/src/lib.rs`.

**Interfaces:** Consumes Task 2. Produces the attribute `tokens` of `custom:highlight`, in place of `html`: a list of tokens, each a string or `[scope, [tokens]]`, where `scope` is syntect's (`"storage.type.function.rust"`).

- [ ] **Step 1: sphinx-addons, failing test** `only_follows_the_format`: of `only:: html`, `latex`, `pdf`, `typst`, `print`, `builder_html`, `not html` and `format_latex or format_pdf`, the format `html` keeps 1, 6; `latex` (markup `latex`) keeps 2, 5, 7, 8; `pdf` (markup `typst`) keeps 3, 4, 5, 7, 8. The setting `tags` adds to each.
- [ ] **Step 2:** `settle_only` and `only` take the format's tags from `fn format_tags(format: &FormatInfo) -> Vec<String>`; the hook has `.reads_format()`. Run `nur test`, then `nur ci`. Commit `feat: only for each format`.
- [ ] **Step 3: ext-ref, failing test** `a_bad_inventory_is_told_in_every_format`: the warning comes from `targets`, and `files` is declared for `html` and gives none. Implement, `nur ci`, commit `feat: objects.inv is for HTML`.
- [ ] **Step 4: versions:** the test of its declarations has `"formats": ["html"]` for `files`. Implement, `nur ci`, commit `feat: the list of versions is for HTML`.
- [ ] **Step 5: transform-highlight, failing tests** `tokens_keep_the_code`: the texts of the tokens, joined, are the block's value, for each language in the sample list. `tokens_make_syntects_html`: a test helper that writes each scope as `<span class="hl-... hl-...">` and escapes the texts gives the same string as `ClassedHTMLGenerator`, for a sample of Rust, Python, C++, JSON, TOML, Bash, HTML with a script in it, and Markdown with code in it. `brackets_side_by_side_stay_apart`: `()()` in Rust has two tokens of the same scope.
- [ ] **Step 6:** Build the tree from the operations of `ParseState::parse_line`, over lines with their endings; leave out a scope with nothing in it, as syntect does. `nur ci`, commit `feat!: highlighted code is tokens`.

### Task 5: Tabs, buttons and icons (lsdocs-extras)

**Files:** Create `crates/extras/src/draw.rs`; modify `src/lib.rs`, `src/icons.rs`, `src/tests.rs`.

**Interfaces:** Consumes Task 3. Produces definitions of `custom:tab-set` and `custom:tab-item`, and drawings in `html`, `latex` and `typst` of these two, `custom:button` and `custom:icon`.

- [ ] **Step 1: Failing tests** for `html`: the strings that render-html writes today, taken from its tests and `body.rs`: `<lsd-tabs class="lsd-tabs">`, `<div class="lsd-tab" data-label=... role="group" aria-label=...>`, the row of a button with `align`, `color`, `outline`, `expand` and a link to a page in another directory, and an icon with and without a title. For `latex` and `typst`: a tab set is its items' nodes; a tab is a paragraph with its label in `strong`, then its children; a button is a paragraph with its `link`; an icon is an `image` node of the SVG, whose bytes are in the answer's `files` under `_icons/<name of its variable>.svg`, with the title as its `alt`.
- [ ] **Step 2: Failing test** `a_changed_svg_is_a_dependency`: drawing an icon from a file of the project for print has the file in `dependencies`.
- [ ] **Step 3:** Implement. The `stylesheet` hook gets `.formats(&["html"])`.
- [ ] **Step 4:** `nur ci` passes. Commit `feat: extras draws its own nodes`.

### Task 6: A plan for each format (lsdocs, `runtime`)

**Files:** Modify `crates/runtime/src/{graph,collections,plugins,plugin}.rs`.

**Interfaces:** Consumes Task 1. Produces

```rust
/// What a build of one format runs.
pub struct FormatPlan {
    pub format: RenderFormat,
    /// The client that renders it; none in a build without output.
    pub renderer: Option<usize>,
    graph: BuildGraph, collections: CollectionPlan,
    /// For each kind drawn in the markup, the client that draws it.
    pub drawn: BTreeMap<String, usize>,
}
impl Plugins {
    /// `formats` are those of the session, checked at start.
    pub async fn start(config, init, root, builtins, formats: &[String], output: bool) -> Result<Self, PluginError>;
    pub fn plans(&self) -> &[FormatPlan];      // in the order given
}
pub fn build_graph(plugins: &[PluginHooks], format: &str) -> Result<BuildGraph, GraphError>;
pub fn plan_collections(plugins: &[PluginHooks], format: &str) -> Result<CollectionPlan, CollectionError>;
```

- [ ] **Step 1: Failing tests** `hooks_of_other_formats_are_left_out`: the graph for `pdf` lacks a hook for `html`, and `HookRef`s still index the plugin's declared hooks. `their_collections_are_not_unread`: a collection that only an `html` hook reads makes no warning in a build of `pdf`. `unread_is_for_all_formats`: `initialized` names a collection only if no format of the session reads it. `index_reads_files`: an `index` hook may read `files`, one that also writes it included, without waiting for other `index` hooks; a hook of an earlier stage and `audit` may not. `an_unknown_format_lists_the_known`: `pfd` with renderers of `html` and `pdf` fails with `no configured plugin renders \`pfd\`; formats: html, pdf`; `pdf` without its renderer adds `add the plugin render-pdf (pip install lsdocs-render-pdf)`. `two_drawers_of_a_kind`: the clash of definitions reports it, as for any node.
- [ ] **Step 2:** Run `cargo test -p lsdocs-runtime`. Expected: does not compile.
- [ ] **Step 3:** Implement. `graph()` and `collections()` of `Plugins` go; callers use a plan. Requests get the format as an argument.
- [ ] **Step 4:** The tests pass. Commit `feat: a build graph for each format`.

### Task 7: Several formats at once (lsdocs, `host`)

**Files:** Create `crates/host/src/formats.rs` (one format's run, out of `run_pipeline`); modify `crates/host/src/{lib,schedule,cache,manifest,entries}.rs`.

**Interfaces:** Consumes Task 6. Produces

```rust
// BuildOptions.formats: Vec<String>            default ["html"]
// BuildReport.formats: Vec<FormatReport>       in the order given
pub struct FormatReport {
    pub name: String, pub output_dir: PathBuf,
    pub documents: usize, pub assets: usize, pub written: usize,
    /// Why it was not made.
    pub error: Option<HostError>,
}
impl Cache {
    /// The entry for `key`, or what `run` makes, stored. If another task is
    /// making it, waits for that one; if that one fails, runs `run`.
    pub async fn get_or_make<T, F>(&self, key: &str, run: F) -> Result<T, HostError>;
    /// A cache in memory, for one build.
    pub fn in_memory(...) -> Self;
}
```

- [ ] **Step 1: Failing tests** in `formats.rs`, with test renderers of `html` and `pdf` (`pages: false`): `two_formats_are_as_two_builds`: the files of `html,pdf` are those of a build of each. `formats_overlap`: each renderer waits, with a time limit, until the other has started. `shared_work_is_done_once`: a counting hook without `reads_format` runs once for each document, one with it twice, with the cache and with `cache: false`. `collections_do_not_mix`: a hook that removes a page's content for `pdf` leaves the titles in the collection of `html`. `one_fails_the_other_is_written`, which also checks that the failed format's old files stay. `the_same_warning_once`: a warning of both is shown once, one of `pdf` only ends with ` (pdf)`, and with one format nothing is added. `the_first_named_has_the_path`: when both write `a.pdf`, `output-path-clash`, whichever is ready first.
- [ ] **Step 2: Failing tests** for files: `a_book_has_only_its_own_files`: no copied files, no other plugin's `files`; `its_index_hook_reads_them`. `separate_goes_beside`: `<output_dir>-latex`. `formats_keep_each_others_files`, over two sessions. `a_build_of_pdf_keeps_htmls_cache`: html, pdf, html, and the third has no miss; an entry that only a format nobody renders used is deleted.
- [ ] **Step 3:** Run `cargo test -p lsdocs-host`. Expected: does not compile.
- [ ] **Step 4:** Implement:
  - Parse and normalize once; each run has a copy of the documents. The runs are joined with `futures_util::future::join_all` on the build's task, as their hooks and renders are tasks already.
  - In a build of one format, its error is the error of `Session::build`, as now. In one of several, `build` gives a report with the errors in `formats`.
  - A run ends with its files in memory and its report. Files are then written format by format, in the order given: that is where clashes are found. A file is deleted only if no format of this build wrote it and the manifest has it for none of the others.
  - The format's name and markup go into the key of a hook that declares `Data::Format`, and of a render.
  - `cache: false` with more than one format uses `Cache::in_memory`.
  - Keys used are kept by format in `.lsdocs-cache/used.json` (`{"html": [...]}`). A build replaces the lists of its own formats with the keys it used, and `prune` deletes the entries that no list has.
  - The manifest's `Build` has `format: String`; its layout is version 3.
  - A build without output has the format `html`, with the markup `html` if nothing renders it.
- [ ] **Step 5:** The tests pass, run several times for the concurrent ones (`for i in 1..20`). Commit `feat: several formats at once`.

### Task 8: `--format` (lsdocs, `cli`)

**Files:** Modify `crates/cli/src/{main,serve,lint}.rs`; test `crates/cli/tests/build.rs`.

- [ ] **Step 1: Failing tests** `format_picks_what_is_built`; `formats_with_commas`, in which a name given twice counts once; `a_wrong_name_builds_nothing`: exit code 1, the message of Task 6, no output directory; `fail_on_warning_covers_every_format`; `each_format_has_a_line`: with several, a line for each in the order given, such as `html: 12 pages in site`, `pdf: failed: ...`; with one, the output of today. `graph_is_of_one_format`: `--graph --format pdf` prints that graph, and two names are an error.
- [ ] **Step 2:** `#[arg(long, global = true, value_delimiter = ',', default_value = "html")] format: Vec<String>` on `build`. `serve` and `lint` use the default.
- [ ] **Step 3:** The tests pass. Commit `feat(cli): --format`.

### Task 9: `host/render` (lsdocs, `runtime` and `host`)

**Files:** Create `crates/runtime/src/draw.rs`; modify `crates/runtime/src/plugin.rs` (`Events`, `router`), `crates/host/src/formats.rs`; test `crates/runtime/tests/lifecycle.rs`.

**Interfaces:** Consumes Tasks 1, 6. Produces `Events::host_render(params: DrawParams) -> Result<DrawResult, String>` and `PluginClient::draw(params: DrawParams) -> Result<DrawResult, PluginError>`, which takes no permit.

- [ ] **Step 1: Failing tests** `nodes_go_to_their_plugins`: kinds of two plugins, mixed, are one `draw` to each, and the answers are in the order of the nodes. `answers_are_drawn_too`: a tab set whose answer has tabs, one with a button in a list, makes three rounds, each with one request for a plugin. `a_node_that_draws_itself_stops`: error with the kind and `32`. `null_is_passed_on`. `a_plugin_that_renders_and_draws`: with `max_concurrency = 1` it finishes, in-process and as a child process, within a time limit. `a_drawer_that_fails_fails_the_document`, and names the plugin. `a_removed_parser_is_not_kept`: the plugins are held weakly, as for `host/parse`.
- [ ] **Step 2: Failing tests** in the host: `a_drawing_plugins_settings_are_in_the_key`: a change of its settings renders again only pages of a format it draws in; if a drawing plugin cannot be cached, renders are not. `a_file_read_by_a_drawing`: the `dependencies` of a render are stored with its entry, and a change renders that page again.
- [ ] **Step 3:** Implement: take the outermost drawn nodes of each answer, in rounds, until none is left.
- [ ] **Step 4:** The tests pass. Commit `feat: host/render`.
- [ ] **Step 5:** `nur bump` of every plugin, `nur ci`. The sample site's snapshots do not change. Build lsdocs.github.io with the program of `main` and with this one, and compare the two output directories file by file: no difference. Time both with an empty and a full cache, five runs each, and put the medians in the pull request.

### Task 10: render-html

**Files:** Modify `crates/render-html/src/{body,code,lib,theme,search}.rs`, `Cargo.toml` (`lsdocs-extras-plugin` for tests); test `tests/site.rs`.

**Interfaces:** Consumes Tasks 3, 4, 5.

- [ ] **Step 1:** Before any change, `tests/site.rs` gets a page with tabs in tabs, a button in a list and in a table cell, an icon in a heading that has a label, and highlighted code with links and names in it, in all themes. Accept its snapshots, the search index included, and commit `test: a page of nodes that plugins draw`. They do not change in this task.
- [ ] **Step 2: Failing test** `tokens_become_spans`: `["storage.type.rust", ["fn"]]` is `<span class="hl-storage hl-type hl-rust">fn</span>`, within `<pre class="highlight"><code class="language-rust">`; texts are escaped.
- [ ] **Step 3:** `code.rs` gets `pub(crate) fn html(tokens: &Value, language: &str) -> Option<String>`, and `Code::html` is its result. Marks work on it as they do now.
- [ ] **Step 4:** Delete the code of `tab-set`, `tab-item`, `button` and `icon` from `body.rs`, and use the SDK's `html` in place of `escape`, `output_path`, `link_href` and `rewrite_link`. The tests get extras through `testing::context_with_plugins`.
- [ ] **Step 5:** `formats()` is `html`; the hook `files` has `.formats(&["html"])`. The renderer writes `ctx.drawn_files()` to a collection of its own, `html-drawn-files`, and the hook `files` makes one entry of `files` for each path, as several pages may have the same file.
- [ ] **Step 6: Failing tests** `a_theme_draws_a_node`: `nodes/button.html` in a theme and in `overrides` is used for `custom:button`, with `attrs` and `content` (its children as HTML), and the plugin is not asked. `a_node_nobody_draws`: a `custom` node without children, `html_tag` or drawing is one warning in a page for each kind, with the kind and `html`.
- [ ] **Step 7:** Implement: the themes' `nodes/` are loaded with the other templates, count for the theme's digest, and are what `draws_itself` gives.
- [ ] **Step 8:** `nur ci`, `nur deny`, `nur msrv` pass and Step 1's snapshots are unchanged. Commit `feat!: plugins draw their nodes, themes may`.

### Task 11: Documentation and the rest

**Files:** lsdocs.github.io: the guides of the command line, themes, plugins and the Sphinx directives; the plugin reference of each language. lsdocs: this plan's boxes.

- [ ] **Step 1:** A guide "Output formats": `--format`, where files go, what several at once do, `only` with the table of tags, and that `only:: latex` is not in a PDF.
- [ ] **Step 2:** In the guide for plugins, "Draw a node", with one example in Rust, Python, Node.js and Lua that is run by the docs' tests, and "Format" in the page on hooks. In the guide for themes, `nodes/<kind>.html`.
- [ ] **Step 3:** `nur ci` passes. Commit `docs: output formats and drawing nodes`.
- [ ] **Step 4:** Close lsdocs-protocol#60 with the pull request of Task 9; lsdocs-sphinx-addons#45 keeps its half about images, and its text says so; comment on lsdocs#32 which of its questions are settled. Each limitation found on the way gets an issue.
- [ ] **Step 5:** Write the plan for `render-latex`.
