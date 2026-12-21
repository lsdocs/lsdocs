# Directives-first API docs, docstring syntax by path: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The apidoc plugins stop generating pages and only extract, index and serve items to hand-written pages (describe directives, `auto-*`, roles). Extraction runs in the background, cached by each plugin. Every doc comment is parsed in the syntax of the file it is written in (`doc_format`/`doc_style` per path on entries, `auto` once per file). A language's own comment constructs become doctree nodes behind placeholder tokens, and diagnostics map back through `Origin.spans`.

**Architecture:** The protocol's `Origin.lines` becomes `Origin.spans` (text span to source span pairs; protocol `0.9.0`), and the SDK maps diagnostics through them and gains a shutdown callback. lsdocs-apidoc's model gains `docs_map` and `docs_nodes`. The framework (lsdocs-apidoc-plugin):

- drops page generation;
- starts the family's extraction on the first hook request, cached in the stash;
- records `auto-*` placements in `collect`, so `generate` can write their link targets;
- resolves each file's syntax once, and parses each placed doc comment in its file's syntax, putting recorded nodes at their tokens.

The four language plugins accept the entry keys, stop documenting nested entries twice, and hand over constructs as `DocNode`s instead of Markdown.

**Tech Stack:** Rust 2024, lsdocs-protocol, lsdocs-plugin-sdk, lsdocs-doctree, nur tasks (`mise exec -- nur ci`), libclang (apidoc-clang), PyO3 (apidoc-python), a rustdoc nightly (apidoc-rust).

**Spec:** `docs/superpowers/specs/2026-12-19-docstring-syntax-design.md` (lsdocs)

## Global Constraints

- No page is generated. The settings `generate`, `output` and `title` are removed, and so are a family's per-domain tables: a table there is a settings error naming the domain. `private` and `primary` stay.
- The project hook keeps its name `generate`, its stage and priority. It no longer writes `documents`.
- The SDK sends no progress on its own. Extractors call the existing `Context::progress(message, percentage)`, through the framework's `Run`.
- The host logs progress at debug only. Nothing in host or CLI changes for it.
- Every plugin accepts every `doc_format` and every `doc_style`. Languages only declare defaults: Python `rst`/`auto`, TypeScript `md`/`tags`, Rust `md`/`headings`, C and C++ `md`/`tags`.
- No translation layer: no extractor writes a comment construct as text in a markup format.
- Settings resolve per key: entry (longest path holding the file) > plugin-wide > language default.
- Paths compare normalised: `/` separators, no `./` segments, `..` folded lexically, no trailing `/`, both relative to the project directory.
- Placeholder token for node `i`: `"\u{E000}{i}\u{E001}"` (decimal `i`).
- Diagnostics are warnings.
- No migration guides. Breaking changes (`Origin.spans`, protocol `0.9.0`, no pages, removed settings, `Item.docs_lines` replaced by `docs_map`, entry handling) go in PR bodies.
- Terminology: "project" is the input, "output" anything rendered, "site" only HTML websites.
- Each repo's work is on a branch `feat/docstring-syntax`. A tier builds against the tier before with `nur link ../<repo>` and undoes it with `nur unlink <repo>` (never a bare `nur unlink`). Don't commit Cargo.lock changes caused by local `.cargo/config.toml` patches.
- One tier of PRs at a time. The next tier's work is pushed after the user merges the previous tier and its lock bumps. Feature PRs wait for the user's review; only approved mechanical bumps merge on CI.
- Comments and docs: ASCII only. Commits: Conventional Commits, ending with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. PR bodies end with the Claude Code attribution line.

## Review Focus

- A truncated or garbage `extract.msgpack` in the stash: extract in full, with no error and no warning beyond a debug log. Test: Task 7 `corrupt_cache_extracts_in_full`.
- A source file deleted after it was cached: its digest no longer matches, so the next start extracts again. Its items are gone, and an `auto-*` naming one warns "no item named". Test: Task 7 `deleted_file_invalidates_the_cache`.
- The same item placed twice on one page: the second placement warns, as a second page does. Test: Task 6 `item_placed_twice_on_one_page_warns`.
- U+E000 written literally in a docstring, or a token whose index has no recorded node: kept as text, with no panic and no warning. Test: Task 9 `token_with_unknown_index_stays_text`.
- An extractor's `location.file` with `\` separators (Windows) or `./` against an entry `src/pkg`: it matches. Test: Task 8 `location_paths_are_normalised`.

---

## Tier 1

### Task 1: `Origin` maps through spans (lsdocs-protocol)

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`Origin`, `PROTOCOL_VERSION`, the `compatible` tests, test `origin_lines_round_trip`)
- Modify: `spec/wire.md` ("Fragments" `origin`; "Versions": what `0.9.0` changed), `AGENTS.md` (the version example)

**Interfaces:**
- Produces:
  - `pub struct OriginSpan { pub text: Span, pub source: Span }`, where `Span` is `lsdocs_protocol::doctree::Span`.
  - `Origin { source: String, offset: u32, spans: Vec<OriginSpan> }`. `spans` replaces `lines`, is serialised as `spans`, and is skipped when empty.
  - `PROTOCOL_VERSION = "0.9.0"`.
  - The doc comment states the spec's mapping rule:
    - Pairs are sorted by `text.start` and do not overlap.
    - An offset inside a pair's `text` maps by its distance from `text.start` when the two spans have equal lengths. Otherwise it maps to `source.start`.
    - A span end at `text.end` maps to `source.end`.
    - An offset in no pair is unmapped.
    - An empty list means the text is contiguous at `offset`.

- [ ] **Step 1:** Rename the test to `origin_spans_round_trip`.
  - `Origin { source: "a.py".into(), offset: 0, spans: vec![OriginSpan { text: Span::new(0, 5), source: Span::new(10, 15) }] }` round-trips through msgpack.
  - `Origin { source: "a.py".into(), offset: 3, spans: vec![] }` serialises to JSON `{"source":"a.py","offset":3}`.
  - Change the compatibility asserts to `compatible("0.9.0", "0.9.2")` and `!compatible("0.8.0", "0.9.0")`.
- [ ] **Step 2:** Run `cargo test -p lsdocs-protocol origin_spans`. Expected: compile error (no `OriginSpan`).
- [ ] **Step 3:** Implement as in Interfaces, then update `spec/wire.md` and `AGENTS.md`.
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat!: Origin maps text through spans (protocol 0.9.0)`, push, and open the PR. The body names the breaking change and that every peer needs `0.9.0`.

## Tier 2 (after Task 1 merges)

### Task 2: The SDK maps diagnostics through spans (lsdocs-plugin-sdk)

**Files:**
- Modify: `crates/plugin-sdk/src/fragment.rs` (`apply_origin`, `map_offset`, the doc of `finish`, tests)

**Interfaces:**
- Consumes: Task 1's `OriginSpan`.
- Produces: `pub fn map_offset(text: &str, spans: &[OriginSpan], at: u32, end: bool) -> Option<u32>`.
  - A start offset (`end == false`) maps through the pair with `text.start <= at < text.end`.
  - An end offset maps through the pair with `text.start < at <= text.end`.
  - Equal lengths map linearly. Otherwise a start maps to `source.start` and an end to `source.end`.
  - An end offset past the last pair, with only whitespace in `text` after that pair, maps to the last pair's `source.end`. This keeps today's rule for diagnostics at the end of the text.
  - Anything else is `None`.
  - `apply_origin` uses `map_offset(.., s.start, false)` and `map_offset(.., s.end, true)` when `spans` is non-empty, and drops fixes as today.

- [ ] **Step 1:** Rewrite the `lines` tests as span tests:
  - `maps_through_equal_spans`: spans `[(0,4)->(100,104), (5,9)->(200,204)]` on text `"abcd\nefgh"`. `at 6` start maps to `201`, and `at 9` end maps to `204`.
  - `token_maps_to_the_whole_construct`: spans `[(0,3)->(10,13), (3,8)->(13,25), (8,10)->(25,27)]`, where the middle pair is a 5-byte token for a 12-byte `{@link Foo}`. A start at `4` maps to `13`, an end at `8` maps to `25`, and a start at `9` maps to `26`.
  - `offset_in_no_span_is_unmapped`: spans `[(0,2)->(0,2), (4,6)->(10,12)]`. A start at `3` is `None`.
  - `trailing_whitespace_maps_to_the_last_end`: text `"ab\n  "` with spans `[(0,2)->(50,52)]`. An end at `5` maps to `52`.
  - Keep the `finish` test: a diagnostic `Span::new(4, 8)` with the token spans above comes back as `Span::new(13, 25)`, named by `origin.source`, with no fixes.
- [ ] **Step 2:** Run `cargo test -p lsdocs-plugin-sdk fragment`. Expected: compile errors on `lines`.
- [ ] **Step 3:** Implement `map_offset` and `apply_origin` as in Interfaces.
- [ ] **Step 4:** Run `cargo test -p lsdocs-plugin-sdk fragment`. Expected: PASS.
- [ ] **Step 5:** Commit `feat!: map fragment diagnostics through Origin.spans`.

### Task 3: A shutdown callback (lsdocs-plugin-sdk)

**Files:**
- Modify: `crates/plugin-sdk/src/lib.rs` (`Plugin` builder; `serve_on`'s `request::Shutdown` handler, about line 1584)

**Interfaces:**
- Produces:
  - `Plugin::on_shutdown(self, f: impl Fn(&Context) + Send + Sync + 'static) -> Self`.
  - `pub fn shutdown(&self, ctx: &Context)`, which runs the callback if one is set.
  - `serve_on` calls `plugin.shutdown(ctx)` before answering `shutdown` (when a session exists).
  - In-process builtins are not covered: the runtime does not send them `shutdown`. That is a known limitation of the framework (Task 11's README).

- [ ] **Step 1:** Write `shutdown_runs_the_callback_before_answering` next to `served_over_rpc`. A plugin with `on_shutdown` sets an `AtomicBool`. After `host.request::<request::Shutdown>(&()).await` returns, the flag is `true`.
- [ ] **Step 2:** Run it. Expected: compile error (no `on_shutdown`).
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat: a shutdown callback for plugins`. Push Tasks 2 and 3 as one PR (it needs the protocol bump: `nur bump lsdocs-protocol`).

## Tier 3 (after Tier 2 merges): the other repos on the new SDK

### Task 4: Parsers and plugins on protocol 0.9.0 (lsdocs-rst, lsdocs-markdown, and the rest)

**Files:**
- Modify: `lsdocs-rst/crates/parser-rst/src/lint_tests.rs` (`fn origin(source, offset, lines: Vec<u32>)` becomes `spans: Vec<OriginSpan>`). The call at line 204 becomes the equal-length spans that start each line at `10`, `30` and `50`.
- Modify: `Cargo.lock` in lsdocs-rst, lsdocs-markdown, lsdocs-transform-highlight, lsdocs-transform-links, lsdocs-transform-nav, lsdocs-transform-toc, lsdocs-render-html, lsdocs-ext-ref, lsdocs-extras, lsdocs-sphinx-addons and lsdocs-versions (`nur bump lsdocs-plugin-sdk`, which brings lsdocs-protocol).

The parsers construct `Origin` with `..Default::default()` and leave the mapping to the SDK's `fragment::finish`, so only the rst test helper changes.

- [ ] **Step 1:** In each repo, run `nur bump lsdocs-plugin-sdk`, then `mise exec -- nur ci`. Expected in lsdocs-rst: the compile error in `lint_tests.rs`. Expected elsewhere: exit 0.
- [ ] **Step 2:** Fix `lint_tests.rs` as above. Run `mise exec -- nur ci` in lsdocs-rst. Expected: exit 0.
- [ ] **Step 3:** In lsdocs-rst, commit `test: Origin.spans in lint tests` and `chore: bump lsdocs-plugin-sdk (protocol 0.9.0)`. In every other repo, commit `chore: bump lsdocs-plugin-sdk (protocol 0.9.0)`. Open one PR per repo. These are the mechanical bumps the user approves to merge on CI.

## Tier 4 (after Tier 3 merges): lsdocs-apidoc

All of Tier 4 is one branch and one PR. The tasks run in order.

### Task 5: Doc maps and doc nodes in the model (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc/src/model.rs` (`Item`), `crates/apidoc/src/docstring.rs` (`locate`), `crates/apidoc/src/lib.rs` (exports)

**Interfaces:**
- Produces, all in `lsdocs_apidoc`, which stays free of lsdocs dependencies:
  - `pub struct DocSpan { pub text: [u32; 2], pub source: [u32; 2] }`: start and end, end exclusive.
  - `Item.docs_map: Vec<DocSpan>` replaces `docs_lines`. Each pair maps a run of `docs` text to the bytes of `location.file` it came from. A token's pair has the construct's whole source as `source`. It is skipped when empty.
  - `pub fn docs_map_of_lines(docs: &str, line_starts: &[u32]) -> Vec<DocSpan>`: one equal-length pair per line, for extractors that know only line starts. It replaces their `docs_lines`.
  - `pub enum DocNode`, with serde `tag = "kind"`, `rename_all = "kebab-case"`:
    - `Role { domain: String, role: String, target: String, title: Option<String> }`
    - `Link { url: String, title: Option<String> }`
    - `CodeBlock { language: Option<String>, code: String }`
    - `Strong(String)`, `Emphasis(String)`, `InlineCode(String)`
    - `Paragraph(String)`
  - `DocNode::is_block(&self) -> bool`: true for `CodeBlock` and `Paragraph`.
  - `pub struct RecordedNode { pub node: DocNode, pub original: String }`: the node and the construct's text as written (`{@link Foo}`), kept for when the node cannot go where its token is.
  - `Item.docs_nodes: Vec<RecordedNode>`, skipped when empty. Index `i` is the node of token `i`.
  - `pub fn placeholder(i: usize) -> String`.
  - `docstring::locate(docs: &str, map: &[DocSpan], piece: &str) -> Vec<DocSpan>`: the pairs covering `piece`, with `text` relative to the piece. Empty if the piece is not found, as today.

- [ ] **Step 1:** Port the `locate` tests to `DocSpan`s (same inputs, through `docs_map_of_lines`). Add these tests:
  - `locate_keeps_a_token_pair`: a piece containing a token gets its pair with `source` unchanged and `text` shifted.
  - `doc_node_round_trips_through_json`: `DocNode::Role { domain: "ts", role: "obj", target: "Foo", title: None }` serialises to `{"kind":"role","domain":"ts","role":"obj","target":"Foo"}` and back.
  - `placeholder(12)` is `"\u{E000}12\u{E001}"`.
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc`. Expected: compile errors.
- [ ] **Step 3:** Implement. In apidoc-plugin, `render.rs` `origin()` builds `Origin { source, offset: 0, spans }` from `locate`'s pairs, converting `[u32; 2]` to `Span`.
- [ ] **Step 4:** Run `cargo test --workspace`. Expected: PASS.
- [ ] **Step 5:** Commit `feat!: doc maps and doc nodes on items`.

### Task 6: No pages; placements in `collect` (lsdocs-apidoc-plugin)

**Files:**
- Modify: `crates/apidoc-plugin/src/lib.rs` (`FRAMEWORK_SETTINGS`, `Options`, `State`, the `collect` and `generate` hooks, crate docs table), `src/render.rs` (remove `pages`, `Pages`, `Renderer::documents`, the index page), `src/domain.rs` (a `placed` walk beside `described`; auto lookup), `src/family.rs` (per-domain tables are errors), `src/tests.rs`

**Interfaces:**
- Produces:
  - `pub(crate) struct Placement { domain: String, name: String, construct: String, scope: Vec<String>, members: bool }`, written by `collect` to a new collection `apidoc-<name>-placed`. The page is the entry's source. `collect` also reads the auto directives.
  - `pub(crate) fn placed(language: &impl Language, document: &Document) -> Vec<Placement>` in `domain.rs`, which walks scopes as `described` does.
  - `pub(crate) fn find_auto<'s>(state: &'s State, vocabulary: &Vocabulary, domain: &str, name: &str, scope: &[String], construct: &str) -> Result<&'s Item, AutoMiss>`, with `enum AutoMiss { NoItem, WrongConstruct(String) }`. It is the lookup and fit check `expand_page` does today, moved out and shared by `generate` and `apply`.
  - `State` gains `extracted: Opaque<Index>`: every extracted item, with `page` and `anchor` empty, used only for auto lookup by scope. `index` holds only described and placed items, and roles resolve against it.
  - `pub(crate) fn placed_items(item: &Item, members: bool) -> Vec<&Item>`: the items `Renderer::block` shows. `block` uses it too, so the two never disagree.
  - The `generate` hook:
    - reads `described` and `placed`, and writes `index`, `LINK_TARGETS` and `LINK_ROLES` (no `writes_documents()`);
    - indexes every placement's `placed_items` at its page with anchor `lsdocs_apidoc::anchor(domain, path)`, plus `Family::also_in` as today;
    - lets the first placement in document order own an item, and warns on a later one at its page: "`<domain>:auto-<construct>`: `<name>` is already placed on `<page>`";
    - leaves misses unreported, since `apply` reports them as today.

- [ ] **Step 1:** Replace the generated-page tests in `src/tests.rs` with these:
  - `writes_no_documents`: a test language with items, and one page with `py:auto-function:: pkg.f`. The run's `documents` is empty.
  - `removed_settings_are_errors`: each of `generate`, `output` and `title` fails settings with "unknown setting". `[cpp]` in a family of two is an error naming `cpp`.
  - `placed_item_is_a_link_target`: a `link-targets` entry for `pkg.f` with `page == "guide.md"` and anchor `py.pkg.f`.
  - `unplaced_item_is_no_link_target`: `{py:func}` naming `pkg.g`, which no page places, stays a `pending_reference`.
  - `item_placed_twice_warns`: pages `a.md` and `b.md` both place `pkg.f`. One warning, on `b.md`, naming `a.md`. The target is `a.md`.
  - `item_placed_twice_on_one_page_warns`: the same, with both placements on `a.md`.
  - `members_are_placed_with_their_parent`: `py:auto-class:: pkg.C` with `:members:` gives a target for `pkg.C.m` on that page.
  - Keep the auto tests: wrong construct warns, a missing name warns.
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: FAIL. Documents are written and the settings are still accepted.
- [ ] **Step 3:** Implement as in Interfaces. Delete the page code and its tests' snapshots.
- [ ] **Step 4:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: PASS.
- [ ] **Step 5:** Commit `feat!: no generated pages; auto placements are link targets`.

### Task 7: Background extraction and its cache (lsdocs-apidoc-plugin)

**Files:**
- Create: `crates/apidoc-plugin/src/extraction.rs` (start once, await, refresh, cancel), `src/stash_cache.rs` (load and store)
- Modify: `src/lib.rs` (`Language`, `Extracted`, the hooks, `on_shutdown`), `src/family.rs` (`Family::extract`, `Family::cache_key`), `src/tests.rs`

**Interfaces:**
- Consumes: Task 3's `Plugin::on_shutdown`.
- Produces:
  - `pub struct Run`: `pub fn progress(&self, message: &str, percentage: Option<u8>)`, which is sync and safe from a blocking thread; it forwards over a channel to a task calling `Context::progress`. Also `pub fn cancelled(&self) -> bool`.
  - `Language::extract(&self, options: &Value, root: &Path, run: &Run) -> Result<Extracted, String>`, and the same on `Family`. Extractors check `run.cancelled()` between files and return `Err` when it is set.
  - `Language::cache_key(&self) -> String`, default empty. `Family::cache_key` joins its languages' keys.
  - `pub(crate) struct Extractor<F>`, held by the three hooks:
    - `async fn get(&self, ctx: &Context) -> Result<Arc<Extract>, String>` starts the extraction once, on `spawn_blocking`, and awaits it. Each hook's first call starts it: `collect` calls `start(ctx)`, which does not wait; `generate` and `apply` call `get`.
    - `async fn refresh(&self, ctx: &Context) -> Result<Arc<Extract>, String>`, called by `generate`, re-extracts when a file's digest changed since the extraction.
    - `fn cancel(&self)` sets the flag. `on_shutdown` calls it.
  - `pub(crate) struct Extract { items: Vec<Item>, files: Vec<(String, Digest)>, diagnostics: Vec<Diagnostic> }`, where `Digest` is the builder's choice.
  - `stash_cache::load(dir: &Path, key: &str) -> Option<Extract>` returns the cache only if `key` matches and every file's digest does. A missing file counts as changed. An unreadable cache is `None`, with a debug log.
  - `stash_cache::store(dir: &Path, key: &str, extract: &Extract) -> io::Result<()>` writes `extract.msgpack.tmp` and renames it to `extract.msgpack`. Nothing is stored for a cancelled or failed extraction.
  - The key is a hash of the plugin's version, `ctx.settings()` as JSON, and `cache_key()`.
  - `generate` lists every file of the extraction with `out.depends_on` and reports the extraction's diagnostics, once per extraction.

- [ ] **Step 1:** Write tests with a test family whose `extract` counts its calls in an `AtomicUsize` and reads files listed in its settings:
  - `hooks_wait_for_a_running_extraction`: `extract` blocks on a barrier; `apply` returns only after the barrier is released.
  - `no_hook_no_extraction`: a session that only initialises has a count of `0`.
  - `unchanged_start_loads_the_cache`: two sessions on one stash give a count of `1`.
  - `changed_file_extracts_again`, `changed_setting_extracts_again`, `changed_cache_key_extracts_again`: each gives a count of `2`.
  - `corrupt_cache_extracts_in_full`: garbage bytes in `extract.msgpack` give a count of `1` and no warnings.
  - `deleted_file_invalidates_the_cache`: the next session extracts again, and an `auto-*` for its item warns "no item named".
  - `generate_reextracts_after_an_edit`: in one session, run a build, edit the file, build again. The count is `2`, and the second build's page, unchanged, shows the new docstring.
  - `shutdown_during_extraction_stores_nothing`: cancel while `extract` waits, then release it. There is no `extract.msgpack`, and an earlier one is left as it was.
  - `progress_reaches_the_host`: `run.progress("x", Some(50))` from `extract` shows up as an `Event::Progress` in the test events.
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin extraction`. Expected: compile errors.
- [ ] **Step 3:** Implement as in Interfaces. Update the test languages in `src/tests.rs` to the new `extract` signature.
- [ ] **Step 4:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: PASS.
- [ ] **Step 5:** Commit `feat!: extract in the background, cached in the stash`.

### Task 8: Syntax by path on entries (lsdocs-apidoc-plugin)

**Files:**
- Create: `crates/apidoc-plugin/src/syntax.rs`
- Modify: `src/lib.rs` (`Language::entries_option`), `src/render.rs` (the format and style come from the item's file, not `Options`), `src/tests.rs`

**Interfaces:**
- Produces:
  - `Language::entries_option(&self) -> &str`, default `"paths"`.
  - `pub(crate) fn normalise(path: &str) -> String`: the rule in Global Constraints.
  - `pub(crate) struct Entries` and `pub(crate) fn read_entries(options: &Value, option: &str) -> Result<Entries, String>`. It reads `path`, `doc_format` and `doc_style` from table entries and `path` from string entries, and ignores every other field. An unknown `doc_style` is an error naming the entry.
  - `pub(crate) struct FileSyntax { format: String, style: DocStyle }`.
  - `Entries::resolve(&self, file: &str, plugin: (Option<&str>, Option<DocStyle>), default: (&str, DocStyle)) -> FileSyntax`. Each key resolves separately: the longest entry path holding `file`, then the plugin-wide value, then the default. A `None` file takes the plugin-wide values, then the default.
  - `State.syntax: Opaque<BTreeMap<String, FileSyntax>>` is filled per extraction, keyed by normalised `location.file`.

- [ ] **Step 1:** Write tests:
  - `longest_entry_wins`: entries `src/pkg` (`rst`) and `src/pkg/legacy` (`numpy`). File `src/pkg/legacy/a.py` gets format `rst` from the outer entry and style `numpy`.
  - `each_key_resolves_on_its_own`.
  - `plugin_wide_then_default`.
  - `location_paths_are_normalised`: `.\src\pkg\a.py` and `./src/pkg/../pkg/a.py` both match entry `src/pkg/`.
  - `unknown_style_is_a_settings_error`.
  - `rst_page_places_markdown_docs`: an `rst` page places an item whose file is `md`. Its docstring `*x*` becomes `Emphasis`, parsed by the Markdown parser, which the test sees in its parser calls.
  - `item_without_location_takes_plugin_wide`.
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin syntax`. Expected: compile errors.
- [ ] **Step 3:** Implement. `render.rs` asks `State.syntax` for each item's file when it splits sections and calls `host/parse`.
- [ ] **Step 4:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: PASS.
- [ ] **Step 5:** Commit `feat: doc_format and doc_style per path on entries`.

### Task 9: `auto` once per file, and doc nodes at their tokens (lsdocs-apidoc-plugin)

**Files:**
- Modify: `crates/apidoc-plugin/src/syntax.rs` (`resolve_styles`), `src/render.rs` (put `docs_nodes` at their tokens), `src/tests.rs`

**Interfaces:**
- Consumes: Task 5's `DocNode`, `RecordedNode`, `placeholder` and `docs_map`; Task 8's `FileSyntax`.
- Produces:
  - `pub(crate) fn resolve_styles(items: &[Item], syntax: &mut BTreeMap<String, FileSyntax>) -> Vec<Diagnostic>`, run right after each extraction, over every item, private ones included. Its diagnostics are reported by `generate` (Task 7's once-per-extraction path).
    - For a file whose style is `auto`, the style is the one most of its sectioned docstrings use (`docstring::detect`). A tie goes to the one first in source order.
    - A file with no sectioned docstrings is `plain`.
    - Each docstring whose detected style differs warns, naming the file, the style chosen, and the entry (`<entries_option>` entry for the file's folder) that would set it.
    - A docstring with no sections takes the file's style without a word.
  - `pub(crate) fn put_nodes(nodes: Vec<Node>, docs_nodes: &[RecordedNode]) -> (Vec<Node>, Vec<Diagnostic>)` in `render.rs`:
    - It replaces each token in `Text` nodes with the node's doctree form: `Role` becomes the same `role` node a hand-written role is, so `apply`'s role pass, which runs after the auto directives expand, resolves it with scope, fallback, `()` and `~`, `Link` a link, `CodeBlock` a code block, `Strong`/`Emphasis`/`InlineCode` the inline nodes, and `Paragraph` a paragraph.
    - A block node whose token stands alone in a paragraph replaces the paragraph.
    - A block node inside a sentence warns, and its token is replaced by `RecordedNode::original` as text.
    - A token whose index has no node stays as text, silently.

- [ ] **Step 1:** Write tests:
  - `auto_takes_the_files_majority`: in one file, the first sectioned docstring is NumPy and the other two are Google. The file is Google, and only the NumPy one warns.
  - `tie_goes_to_first_in_source_order`.
  - `file_without_sections_is_plain`.
  - `apply_uses_the_files_resolved_style`: a page places a member of a `numpy` file and it parses as NumPy. The outlier warning comes from `generate` only, not again from `apply`.
  - `role_token_resolves_like_a_written_role`: `{py:func}`-equivalent `DocNode::Role` to a placed item links to its anchor.
  - `code_block_token_replaces_its_paragraph`.
  - `block_node_inside_a_sentence_keeps_its_text`: a warning, and the paragraph contains `\code x\endcode` as text.
  - `token_with_unknown_index_stays_text`.
  - `diagnostic_after_a_token_points_into_the_source`: a Markdown lint finding after a token on the same line maps to the right byte of the source file.
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: FAIL on the new tests.
- [ ] **Step 3:** Implement as in Interfaces.
- [ ] **Step 4:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: PASS.
- [ ] **Step 5:** Commit `feat: auto style once per file; doc nodes at their tokens`.

### Task 10: Framework docs and PR (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc-plugin/src/lib.rs` (crate docs: no pages, the settings table without `output`/`title`/`generate`, hooks, background extraction, the stash cache), `crates/apidoc-plugin/Cargo.toml` (description: "domain directives and roles", no "generated pages"), `README.md` (Known limitations and TODO)

README changes:

- Remove from Known limitations: "One page per module". Remove from TODO: "A page per item".
- Add to Known limitations:
  - The language server does not rebuild when a source file is saved.
  - A newly added source file is not noticed until another file the extraction read changes, or the build is clean.
  - Any change to the index re-runs `apply` on every page with the plugin's directives or roles.
  - An in-process builtin is not sent `shutdown`, so an extraction running at exit is not cancelled.
  - Progress is logged at debug only.

- [ ] **Step 1:** Write the docs as above.
- [ ] **Step 2:** Run `mise exec -- nur ci`. Expected: exit 0, doc tests included.
- [ ] **Step 3:** Commit `docs: directives-first apidoc`. Push the branch and open the PR. The body lists the breaking changes from Global Constraints.

## Tier 5 (after Tier 4 merges): the language plugins and lsdocs

The five tasks of this tier touch separate repos and can run in parallel. Each starts with `nur bump lsdocs-apidoc-plugin`.

### Task 11: apidoc-python

**Files:** `crates/apidoc-python/src/lib.rs` (`paths` takes strings or `{ path, doc_format, doc_style }`), `src/extract.rs` (nested entries override; progress), `src/tests.rs`, `README.md`

- Nested entries: a folder entry inside another documents nothing new, so `legacy` is no longer a second top-level package beside `pkg.legacy`. It only overrides the syntax keys.
- `docs_lines` becomes `docs_map_of_lines(..)`.
- Progress: `run.progress("Reading Python files", Some(read * 100 / found))` per file. Check `run.cancelled()` per file.

- [ ] **Step 1:** Write tests:
  - `paths_take_syntax_tables`: the entry is accepted, and the item's file resolves to `numpy`.
  - `nested_entry_is_no_second_package`: only `pkg.legacy` exists, no `legacy`.
- [ ] **Step 2:** Run `cargo test`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat!: syntax keys on paths; nested paths override`, then open the PR.

### Task 12: apidoc-typescript

**Files:** `crates/apidoc-typescript/src/extract.rs` (`Entry::Named` takes `doc_format`/`doc_style`, and `module` becomes optional; nested entries override; `{@link}` becomes `DocNode::Role { domain: "ts", role: "obj" }`, or `Link` for a URL, with tokens and `docs_map` pairs), `src/lib.rs`, `src/tests.rs`, `README.md`

- [ ] **Step 1:** Write tests:
  - `index_ts_is_named_once`: with `["src", { path = "src/index.ts", module = "my-pkg" }]`, there is one module `my-pkg` and no `index`.
  - `link_becomes_a_role_node`: `docs` contains `placeholder(0)` where `{@link Foo}` was. `docs_nodes[0].node` is `Role { domain: "ts", role: "obj", target: "Foo", title: None }`, `docs_nodes[0].original` is `{@link Foo}`, and its `docs_map` pair's source covers the 11 bytes of `{@link Foo}`.
  - `linkplain_with_label_keeps_the_title`.
- [ ] **Step 2:** Run `cargo test`. Expected: FAIL.
- [ ] **Step 3:** Implement. Remove the `{ts:obj}` writer (the `extract.rs` code near line 298).
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat!: syntax keys on paths; links become role nodes`, then open the PR.

### Task 13: apidoc-rust

**Files:** `crates/apidoc-rust/src/cargo.rs` (`CrateEntry` accepts `doc_format`/`doc_style`; a path-only entry inside a crate's directory that is not itself a crate is an override), `src/docs.rs` (intra-doc links become `Role { domain: "rs", role: "obj" }` or a `Link` for a URL; fenced code becomes `CodeBlock` with hidden lines dropped and `rust` by default; the re-export note becomes `Paragraph`), `src/lib.rs` (`cache_key`: the `NIGHTLY` toolchain's version; progress; cancel kills the cargo child), `src/tests.rs`, `README.md`

- [ ] **Step 1:** Write tests:
  - `a_crate_inside_another_crates_directory_stays_a_crate`: the README's `crates = ["../crates/my-crate", { path = "..", package = "other" }]` documents both.
  - `path_only_entry_is_an_override`.
  - `intra_doc_link_becomes_a_role_node`.
  - `fenced_code_becomes_a_code_block_without_hidden_lines`.
  - `reexport_note_is_a_paragraph_node`.
  - `cache_key_names_the_nightly`.
  - `cancel_kills_cargo`: cancelling while `cargo rustdoc` runs returns `Err` and no child is left running.
- [ ] **Step 2:** Run `cargo test`. Expected: FAIL.
- [ ] **Step 3:** Implement. Spans that no entry path holds take their crate entry's values (spec "Where a doc comment is written"). Progress counts cargo's JSON `compiler-artifact` messages against the unit count when cargo reports one; otherwise there is no percentage.
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat!: syntax keys on crates; Rust constructs become nodes`, then open the PR.

### Task 14: apidoc-clang

**Files:** `crates/apidoc-clang/src/extract.rs` (`Entry` accepts `doc_format`/`doc_style`; a header is named from the outermost entry holding it; a nested directory adds no include directory; progress over headers; cancel between headers), `src/text.rs` (`markdown()` is replaced by a converter to `DocNode`s and tokens: `\ref`/`\link` become `Role { domain: <item's domain>, role: "obj" }`, `\code`...`\endcode` becomes `CodeBlock`, and `\b`/`\e`/`\c` become `Strong`/`Emphasis`/`InlineCode`), `src/tests.rs`, `README.md`

- [ ] **Step 1:** Write tests:
  - `nested_entry_language_still_applies`.
  - `header_named_from_outermost_entry`.
  - `ref_becomes_a_role_node`.
  - `code_block_becomes_a_code_block_node`.
  - `bold_word_becomes_strong`: `\b foo` becomes token `0` and `Strong("foo")`.
  - `cpp_ref_to_c_function_links_on_a_written_page`, ported from the generated-page version.
- [ ] **Step 2:** Run `cargo test`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat!: syntax keys on paths; Doxygen constructs become nodes`, then open the PR.

### Task 15: lsdocs (protocol bump, example, end-to-end tests)

**Files:** `Cargo.lock` (`nur bump`), `examples/plugins/txt-parser/txt_parser.py` (`PROTOCOL_VERSION = "0.9.0"`), `crates/cli/tests/build.rs` (the apidoc tests near lines 604, 804, 965, 999 and 1055 read generated `api/` pages; they move to hand-written pages that place the items with `auto-*`), `tests/site` (any API pages become hand-written), `crates/cli/tests/snapshots/` (`nur snapshots`; read the new snapshots before accepting them)

- [ ] **Step 1:** Run `nur bump`, then `mise exec -- nur ci`. Expected: the apidoc tests fail on missing generated pages.
- [ ] **Step 2:** Rewrite those tests and the sample site as above. Keep what each test checks: stage order, two plugins' `apply` seeing each other's items, cross-references.
- [ ] **Step 3:** Run `nur snapshots`, read each changed snapshot, then run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 4:** Commit `test: API pages are hand-written` and `chore: protocol 0.9.0`, then open the PR.

## Tier 6 (after Tier 5 merges)

### Task 16: lsdocs.github.io

**Files:**
- `docs/content/plugins/index.md`, "API documentation": pages are written with the directives; no generated pages; per-path `doc_format`/`doc_style` on entries; `auto` per file; the framework settings table without `generate`, `output` and `title`.
- Each language plugin's settings table: the entry keys.
- Any authoring page that shows generated API pages.

Use no migration wording.

- [ ] **Step 1:** Edit as above.
- [ ] **Step 2:** Run the site's `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 3:** Commit `docs: directives-first API documentation`, then open the PR.
