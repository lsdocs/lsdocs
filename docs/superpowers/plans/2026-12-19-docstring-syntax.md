# Docstring Syntax by Path Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Projects set `doc_format` and `doc_style` per file or folder on their `paths`/`crates` entries; every doc comment is parsed in the syntax of the file it is written in, `auto` decides once per file, nested entries override instead of documenting twice, and extractors hand over a language's own comment constructs as doctree nodes behind placeholder tokens.

**Architecture:** The protocol's `Origin` maps fragment text to its source through points (text offset, source offset) instead of line starts, and the SDK maps diagnostics through them. lsdocs-apidoc's model gains placeholder nodes and points per item; the framework reads the syntax keys from each plugin's entries, resolves each file's format and style once (in `generate`, kept in `State`), parses each docstring piece with host/parse in its file's format and puts recorded nodes where their tokens are. The four plugins accept the keys, stop documenting nested entries twice, and (clang, TypeScript, Rust) replace their Markdown output with placeholder nodes.

**Tech Stack:** Rust 2024, lsdocs-protocol, lsdocs-plugin-sdk, lsdocs-doctree, nur tasks (`mise exec -- nur ci`), libclang (apidoc-clang), PyO3 (apidoc-python).

**Spec:** `docs/superpowers/specs/2026-12-19-docstring-syntax-design.md` (lsdocs)

## Global Constraints

- Conventions are defaults, not limits: every plugin accepts every `doc_format` and every `doc_style`; languages only declare defaults (Python `rst`/`auto`, TypeScript `md`/`tags`, Rust `md`/`headings`, C and C++ `md`/`tags`).
- No translation layer: no extractor writes a comment construct as text in a markup format.
- Settings resolve per key: entry (longest path holding the file) > plugin-wide (or the family domain's table) > language default.
- Paths compare normalised: `/` separators, no `./` segments, `..` folded lexically, no trailing `/`; both relative to the project directory.
- Placeholder token for node `i`: `"\u{E000}{i}\u{E001}"` (decimal `i`).
- Diagnostics are warnings.
- No migration guides; breaking changes (`Origin.lines` → `points`, `Item.docs_lines` → `docs_points`, entry handling) go in PR bodies.
- Terminology: "project" is the input, "output" anything rendered, "site" only HTML websites.
- Each repo's work is on a branch `feat/docstring-syntax`; a tier builds against the tier before with `nur link ../<repo>` and undoes it with `nur unlink <repo>` (never a bare `nur unlink`). Don't commit Cargo.lock changes caused by local `.cargo/config.toml` patches.
- One tier of PRs at a time; the next tier's work starts after the user merges the previous tier and its lock bumps.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; PR bodies end with `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.

## Review Focus

- A Python file whose first sectioned docstring is NumPy but most are Google: the file is Google, and only the NumPy one warns. Test: Task 5 `auto_takes_the_files_majority`.
- A hand-written `py:auto-function` placing a member of a file set to `numpy` on a written page: it parses as NumPy, and the outlier warning is not repeated by the page. Test: Task 5 `apply_uses_the_files_resolved_style`.
- A placeholder token inside an inline sentence whose node is a block (`\code` mid-sentence): a warning, and the construct's original text stays. Test: Task 6 `block_node_inside_a_sentence_keeps_its_text`.
- A diagnostic reported after a placeholder on the same line points at the right column of the source file. Test: Task 2 `points_map_after_a_placeholder`, Task 6 `diagnostic_after_a_token_points_into_the_source`.
- The apidoc-rust README's `crates = ["../crates/my-crate", { path = "..", package = "other" }]` documents both crates. Test: Task 9 `a_crate_inside_another_crates_directory_stays_a_crate`.

---

## Tier 1

### Task 1: `Origin` maps through points (lsdocs-protocol)

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`Origin`, test `origin_lines_round_trip`)

**Interfaces:**
- Produces: `Origin { source: String, offset: u32, points: Vec<[u32; 2]> }`. `points` replaces `lines`: each `[text_offset, source_offset]` maps text from `text_offset` on (to the next point) to `source_offset` plus the distance from `text_offset`; sorted by `text_offset`; empty means contiguous at `offset`. Serialised as `points`, skipped when empty.

- [ ] **Step 1:** Rename the test to `origin_points_round_trip`: `Origin { source: "a.py", offset: 0, points: vec![[0, 10], [5, 25]] }` round-trips through msgpack; `Origin { source: "a.py", offset: 3, points: vec![] }` serialises to `{"source":"a.py","offset":3}`.
- [ ] **Step 2:** Run `cargo test -p lsdocs-protocol origin_points`. Expected: compile error (no field `points`).
- [ ] **Step 3:** Replace `lines` with `points` and rewrite its doc comment to the rule above.
- [ ] **Step 4:** Run `mise exec -- nur ci`. Expected: exit 0.
- [ ] **Step 5:** Commit `feat!: Origin maps text through points`; open the PR (body: the breaking change).

## Tier 2 (after Task 1 merges)

### Task 2: The SDK maps diagnostics through points (lsdocs-plugin-sdk)

**Files:**
- Modify: `crates/plugin-sdk/src/fragment.rs` (`apply_origin`, `map_offset`, their tests)

**Interfaces:**
- Consumes: Task 1's `Origin.points`.
- Produces: `pub fn map_offset(points: &[[u32; 2]], at: u32) -> Option<u32>`: the last point with `text_offset <= at` gives `source_offset + (at - text_offset)`; `None` if `points` is empty or `at` is before the first point. `apply_origin` maps spans through it when `points` is non-empty (fixes dropped, as today) and shifts by `offset` otherwise.

- [ ] **Step 1:** Tests in `fragment.rs`: `points_map_line_starts` (points `[[0,100],[4,200]]`, text `"abc\ndef"`: 1→101, 5→201); `points_map_after_a_placeholder` (points `[[0,100],[3,120]]`, as if a 3-byte token replaced 20 source bytes at 100: 2→102, 4→121); `before_the_first_point_maps_to_none` (points `[[2,100]]`: 1→None). Replace the old `lines` tests.
- [ ] **Step 2:** Run `cargo test -p lsdocs-plugin-sdk fragment`. Expected: compile errors.
- [ ] **Step 3:** Implement as the interface says; drop the line-walking code and `map_offset`'s `text` parameter.
- [ ] **Step 4:** `nur link ../lsdocs-protocol`, `mise exec -- nur ci` (exit 0), `nur unlink lsdocs-protocol`.
- [ ] **Step 5:** Commit `feat!: map fragment diagnostics through Origin points`; after Task 1 merges, bump `lsdocs-protocol` in Cargo.lock in the same branch, rerun CI, open the PR.

## Tier 3 (after Task 2 merges): lsdocs-apidoc, one branch, one PR

### Task 3: The model carries placeholder nodes and points (lsdocs-apidoc)

**Files:**
- Modify: `Cargo.toml` (workspace dep `lsdocs-doctree`, git `main`), `crates/apidoc/Cargo.toml`, `crates/apidoc/src/model.rs` (`Item`), `crates/apidoc/src/docstring.rs` (`locate`), `crates/apidoc/src/lib.rs` (exports)
- Test: the same files' test modules

**Interfaces:**
- Produces:
  - `Item.docs_nodes: Vec<lsdocs_doctree::Node>` (serde default, skipped when empty): node `i` stands where `placeholder(i)` is in `docs`.
  - `Item.entry: Option<String>` (skipped when `None`): the path of the entry the item was extracted through, for items whose file no entry path holds (apidoc-rust sets it; others may leave it `None`).
  - `Item.docs_points: Vec<[u32; 2]>` replacing `docs_lines`: `docs` text offsets to byte offsets in `location.file`, with Task 1's rule.
  - `pub fn placeholder(index: usize) -> String` and `pub fn placeholders(text: &str) -> Vec<(std::ops::Range<usize>, usize)>` (each token's byte range and index) in `crates/apidoc/src/lib.rs`.
  - `pub fn locate(docs: &str, docs_points: &[[u32; 2]], piece: &str) -> Vec<[u32; 2]>`: the piece's points (shifted to the piece's own offsets), empty when the piece is not found in `docs` or `docs_points` is empty.

- [ ] **Step 1:** Tests: `placeholder_round_trips` (`placeholders(&format!("a {} b {}", placeholder(0), placeholder(12)))` gives indices `[0, 12]` at the tokens' ranges); `item_docs_nodes_round_trip` (an item with one `Node::InlineCode` serialises and back, and an item without nodes has no `docs_nodes` key); `locate_shifts_points_to_the_piece` (docs `"Intro.\n\nArgs:\n    a: x"`, points `[[0,10],[8,30],[14,50]]`, piece `"Args:\n    a: x"` → `[[0,30],[6,50]]`).
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc`. Expected: compile errors.
- [ ] **Step 3:** Implement; `locate` finds the piece by its offset in `docs` (first exact occurrence at or after a line start), keeps the point at or before that offset and those inside it.
- [ ] **Step 4:** `cargo test -p lsdocs-apidoc`. Expected: pass. (apidoc-plugin is fixed in Task 6; don't run the workspace CI yet.)
- [ ] **Step 5:** Commit `feat!: items carry placeholder nodes and docs points`.

### Task 4: Syntax from entries (lsdocs-apidoc)

**Files:**
- Create: `crates/apidoc-plugin/src/syntax.rs`
- Modify: `crates/apidoc-plugin/src/lib.rs` (`Language::entries_option`, module wiring, crate docs' settings table)
- Test: `crates/apidoc-plugin/src/syntax.rs` (unit tests)

**Interfaces:**
- Produces:
  - `Language::entries_option(&self) -> &str` defaulting to `"paths"` (apidoc-rust overrides with `"crates"`).
  - `pub fn normalise(path: &str) -> String` (Global Constraints' rule).
  - `pub struct SyntaxEntry { pub path: String, pub doc_format: Option<String>, pub doc_style: Option<DocStyle> }` and `pub fn syntax_entries(settings: &Value, option: &str) -> Result<Vec<SyntaxEntry>, String>`: every entry of `settings[option]`, a string (no syntax) or a table whose `path` and the two keys are read and other keys ignored; an unknown style name is an error naming the entry.
  - `pub struct Syntax { pub format: String, pub style: DocStyle }` and `pub struct Resolver { .. }` with `Resolver::new(entries: Vec<SyntaxEntry>, plugin_wide: Syntax)` and `fn resolve(&self, file: Option<&str>, entry: Option<&str>) -> Syntax`: per key, the longest normalised entry path that equals the file or is a directory prefix of it (at a `/` boundary) and sets the key; if no entry path holds the file, the entry whose path equals `entry`; else `plugin_wide`. No file and no entry gives `plugin_wide`.

- [ ] **Step 1:** Tests: `normalise_folds_dots_and_separators` (`"./src\\pkg/../pkg/"` → `"src/pkg"`); `longest_entry_wins_per_key` (entries `src` style google, `src/legacy` style numpy format rst; plugin-wide md/auto: `src/legacy/a.py` → rst/numpy, `src/b.py` → md/google, `srcx/c.py` → md/auto); `a_key_left_unset_falls_through` (`src/legacy` sets only style: its format is `src`'s or plugin-wide); `string_entries_set_nothing`; `unknown_style_is_an_error` (message names the entry's path); `no_location_takes_plugin_wide`; `an_uncovered_file_takes_its_entrys_syntax` (file `/abs/target/out/gen.rs`, entry `crates/a` set to `plain` → `plain`).
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin syntax`. Expected: compile errors.
- [ ] **Step 3:** Implement `syntax.rs`; add `entries_option` to `Language`.
- [ ] **Step 4:** Run the same tests. Expected: pass.
- [ ] **Step 5:** Commit `feat: resolve docstring syntax from entries`.

### Task 5: `auto` once per file, kept in `State` (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc-plugin/src/syntax.rs` (`FileSyntax`), `lib.rs` (`State`, `Generate::run`, `Apply::run`), `render.rs` (`Renderer`)
- Test: `crates/apidoc-plugin/src/tests.rs`

**Interfaces:**
- Consumes: Task 4's `Resolver`, `normalise`; `docstring::detect`.
- Produces:
  - `pub struct FileSyntax { files: HashMap<String, Syntax>, plugin_wide: Syntax }` (Serialize/Deserialize), `fn decide(resolver: &Resolver, items: &[Item]) -> (FileSyntax, Vec<Diagnostic>)` and `fn of(&self, item: &Item) -> Syntax`.
  - `decide` walks every item (private ones included, before the `private` filter) grouped by normalised `location.file`; for a file whose resolved style is `auto`, it counts `detect` over docstrings with sections (not `Plain`), takes the most frequent (ties: first in source order), `Plain` when none; each docstring detected otherwise warns: `` `<file>`: this docstring is <found>, the file's is <chosen> (set `doc_style` on an entry for `<file>`) `` with the docstring's span through `docs_points`. Items with no location under `auto` keep per-docstring detection, no warning.
  - `State.syntax: Opaque<FileSyntax>`, set in `Generate::run` per family domain (computed with that domain's plugin-wide options), read by `Apply::run`; `Renderer::new(language, options, ctx, syntax: &FileSyntax)` and `Renderer::docs(item)` parse with `syntax.of(item).style`.

- [ ] **Step 1:** Tests (in `tests.rs`, with the `Fake` extractor): `auto_takes_the_files_majority` (one file: NumPy, Google, Google, a plain one-liner → three docs parsed as Google, one warning naming the NumPy docstring's file); `files_decide_separately` (two files, one NumPy, one Google: no warning); `entry_style_skips_detection` (an entry `doc_style = "numpy"`: a Google-looking docstring is parsed as NumPy, no warning); `private_docstrings_count` (the majority's deciding docstrings are private, `private = false`: the decision still follows them); `apply_uses_the_files_resolved_style` (a written page with `ts:auto-function` of an item whose file is set to NumPy parses NumPy sections, and the page's own diagnostics have no outlier warning).
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: the new tests fail.
- [ ] **Step 3:** Implement as the interface says; `Generate` builds the `Resolver` from `syntax_entries(ctx.settings(), first_language.entries_option())` and the domain's options.
- [ ] **Step 4:** Run the same. Expected: pass.
- [ ] **Step 5:** Commit `feat: auto decides once per file`.

### Task 6: Pieces parse in their file's format; placeholders become nodes (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc-plugin/src/render.rs` (`parse_docs`, `origin`, a new `fill_placeholders`), crate docs in `lib.rs`
- Test: `crates/apidoc-plugin/src/tests.rs`

**Interfaces:**
- Consumes: Task 3's `docs_nodes`, `placeholders`, `locate`, `docs_points`; Task 5's `FileSyntax::of`; Task 1's `Origin.points`.
- Produces: `fn fill_placeholders(nodes: &mut Vec<Node>, placed: &[Node], diagnostics: &mut Vec<Diagnostic>)`: in every `Text` node, each token is split out and replaced by `placed[i]` (cloned) when it is inline; a block node (`CodeBlock`, `Paragraph`, `List`, ...) replaces the `Paragraph` whose only content is its token; a block token anywhere else warns `a block (<kind>) cannot stand inside a sentence` and becomes `Text` with the node's text content; an index with no node warns and is dropped.

- [ ] **Step 1:** Tests: `pieces_parse_in_their_files_format` (two items, files set to `md` and `rst`, docs `*a*` and `*a*`; the `rst` host parser is a test stub: both parse, each through its own extension, asserted on the `HostParseParams.extension` the stub saw); `inline_placeholder_becomes_its_node` (docs `See {tok0}.` with node `Role { name: "ts:obj", text: "m.f" }` → the page's link to `m.f` resolves as a hand-written role does, with `()`); `block_placeholder_replaces_its_paragraph` (a `CodeBlock`); `block_node_inside_a_sentence_keeps_its_text` (warning, text kept); `diagnostic_after_a_token_points_into_the_source` (a token replacing 20 source bytes, a parser diagnostic 2 bytes after it on that line: its span starts at the token's source end + 2).
- [ ] **Step 2:** Run `cargo test -p lsdocs-apidoc-plugin`. Expected: the new tests fail.
- [ ] **Step 3:** In `parse_docs`, group pieces by `(format)` from `syntax.of(item)`, send `HostParseParams.extension` per piece, `origin.points` from `locate(..)` offset by the item's location; call `fill_placeholders` on each piece's nodes before they are placed.
- [ ] **Step 4:** `nur link ../lsdocs-plugin-sdk` (and `../lsdocs-protocol`), `mise exec -- nur ci` (exit 0), then `nur unlink` each.
- [ ] **Step 5:** Commit `feat: parse doc comments in their file's syntax`; update the crate docs (`doc_format`/`doc_style` rows: "per entry too"; the placeholder contract for extractors); after Task 2 merges, bump the locks in the branch, rerun CI, open the PR (body: the breaking `docs_lines` → `docs_points`, `Renderer::new` signature).

## Tier 4 (after Task 6 merges): plugins, independent, one PR each

Each task first runs `nur link ../lsdocs-apidoc`, finishes with `mise exec -- nur ci` and `nur unlink lsdocs-apidoc`, and bumps the locks after tier 3 merges.

### Task 7: apidoc-python entries (lsdocs-apidoc-python)

**Files:** `crates/apidoc-python/src/lib.rs` (`extract`, settings docs), `src/extract.rs` (`extract` signature), tests.

**Interfaces:** `extract::extract(paths: &[PathEntry], root: &Path)`, `enum PathEntry { Path(String), Table { path: String, .. } }` (untagged; other table keys are the framework's and ignored here). Items fill `docs_points` (each line start, as `docs_lines` did) instead of `docs_lines`.

- [ ] **Step 1:** Tests: `table_entries_are_accepted` (`paths = [{ path = "pkg", doc_style = "numpy" }]` extracts `pkg`); `a_nested_entry_is_not_a_second_package` (`["pkg", { path = "pkg/legacy", doc_style = "numpy" }]`: one top-level package `pkg`, with `pkg.legacy`, and no top-level `legacy`).
- [ ] **Step 2:** Run the tests. Expected: fail.
- [ ] **Step 3:** Parse entries; drop from the roots every entry whose normalised path is inside another's (`lsdocs_apidoc_plugin::normalise`).
- [ ] **Step 4:** CI. Expected: exit 0.
- [ ] **Step 5:** Commit `feat: paths entries take doc_format and doc_style`; README/crate docs: the keys, the nested rule.

### Task 8: apidoc-typescript entries and `{@link}` nodes (lsdocs-apidoc-typescript)

**Files:** `crates/apidoc-typescript/src/extract.rs` (`Entry`, `extract`, the `{@link}` code at ~297), `src/lib.rs` docs, tests.

**Interfaces:** `Entry::Named { path, module: Option<String> }` (plus ignored framework keys). `{@link X}`, `{@link X | text}`, `{@link X text}`, `@linkcode`, `@linkplain` become `placeholder(i)` with `docs_nodes[i]` = `Role { name: "ts:obj", text: "X" }` or `"text <X>"` (`@linkcode` titles wrapped in an `InlineCode` child); URLs become `Link`. Points: a point after every token.

- [ ] **Step 1:** Tests: `link_tags_become_role_nodes` (docs keep a token, the node is `Role { name: "ts:obj", text: "Shape" }`; the existing generated-page link test still links `Shape`); `link_text_survives` (`{@link Shape | the shape}` → text `the shape <Shape>`); `a_nested_module_renames_once` (`["src", { path = "src/index.ts", module = "my-pkg" }]`: one module `my-pkg`, no `index`); `nested_directory_adds_nothing` (`["src", { path = "src/sub", doc_style = "plain" }]`: modules as for `["src"]`).
- [ ] **Step 2–5:** Fail, implement (a nested file entry with `module` renames the file the outer walk found; any other nested entry is dropped from the roots), CI, commit `feat!: entries take syntax keys; {@link} becomes nodes`.

### Task 9: apidoc-rust entries and rustdoc constructs as nodes (lsdocs-apidoc-rust)

**Files:** `crates/apidoc-rust/src/lib.rs` (`entries_option` → `"crates"`, docs), `src/cargo.rs` (`CrateEntry`), `src/docs.rs` (replaces `clean`'s Markdown output), `src/extract.rs` (re-export note at ~308), `src/lines.rs` (points), tests.

**Interfaces:** `CrateEntry` accepts `doc_format`/`doc_style` (still `deny_unknown_fields` for others). `docs::clean(text, resolve) -> (String, Vec<Node>, Vec<[u32;2]>)`: intra-doc links → `Role { name: "rs:obj", .. }` (documented items), `Link` (other crates' pages), `Text` (known, nowhere to link); fenced code blocks → `CodeBlock` (hidden lines dropped, language `rust` when unset). Re-export note → a `Paragraph` node "Re-export of " + the link node, appended as a token on its own line.

- [ ] **Step 1:** Tests: `intra_doc_links_become_role_nodes`; `code_fences_become_code_blocks` (hidden `# ` lines gone, language `rust`); `reexport_note_is_a_node` (replaces the `tests.rs:114` expectation: the page shows "Re-export of" linking `geo::shapes::Circle`); `a_crate_inside_another_crates_directory_stays_a_crate` (README example: both crates documented); `a_path_only_entry_inside_a_crate_is_an_override` (`{ path = "crates/a/src/legacy", doc_style = "plain" }` documents no extra crate); `crate_entries_accept_syntax_keys`; `items_carry_their_crate_entry` (every extracted item of `crates = ["fixture"]` has `entry == Some("fixture")`).
- [ ] **Step 2–5:** Fail, implement (an entry with only `path`, inside a crate entry's directory, with no `Cargo.toml` or `.json` of its own, is an override; every item gets `entry` = its crate entry's path, so items whose spans no entry holds take that entry's syntax), CI, commit `feat!: rustdoc constructs become nodes; crates entries take syntax keys`.

### Task 10: apidoc-clang entries and Doxygen constructs as nodes (lsdocs-apidoc-clang)

**Files:** `crates/apidoc-clang/src/text.rs` (`markdown` → `constructs`), `src/extract.rs` (entries ~230–300: naming, include dirs), `src/lib.rs` docs, tests.

**Interfaces:** `text::constructs(text: &str, domain: &str, code_language: &str) -> (String, Vec<Node>, Vec<[u32;2]>)`: `\code`/`\verbatim` → `CodeBlock`, `\c`/`\p` → `InlineCode`, `\b` → `Strong`, `\e`/`\a`/`\em` → `Emphasis`, `\ref name`/`#name` → `Role { name: "<domain>:obj", text: name }`; sections (`\param`, `@return`, ...) stay text.

- [ ] **Step 1:** Tests: `doxygen_constructs_become_nodes` (one assertion per construct); `sections_stay_text`; `the_sample_still_links_largest_of` (`@ref largest_of` on the generated page links `geo::largest_of`); `a_header_is_named_from_the_outermost_entry` (`["include", { path = "include/geo", language = "cpp" }]`: `geo/shapes.hpp`, not `shapes.hpp`); `a_nested_directory_adds_no_include_directory`; `a_nested_file_with_a_language_is_documented` (`{ path = "include/geo/x.inl", language = "cpp" }` inside `include`: documented, named `geo/x.inl`).
- [ ] **Step 2–5:** Fail, implement, CI (`nur api` too, with `LSDOCS_BIN` of a CLI built against the linked crates if available; else note it), commit `feat!: Doxygen constructs become nodes; nested entries override`.

### Task 11: Parsers and sphinx-addons on the new protocol (lsdocs-markdown, lsdocs-rst, lsdocs-sphinx-addons)

**Files:** sphinx-addons `crates/sphinx-addons/src/directives/std_domain.rs:192` (`lines: Vec::new()` → `points: Vec::new()`); Cargo.lock in all three.

- [ ] **Step 1:** In each repo, `cargo update -p lsdocs-protocol -p lsdocs-plugin-sdk` (after tier 2 merged); fix sphinx-addons' field.
- [ ] **Step 2:** `mise exec -- nur ci` in each. Expected: exit 0.
- [ ] **Step 3:** Commit `chore: bump protocol and SDK` (sphinx-addons: `fix: Origin points`); one PR each. These can go with tier 3.

## Tier 5 (after tier 4 merges)

### Task 12: CLI bump and docs (lsdocs, lsdocs.github.io)

**Files:** lsdocs `Cargo.lock`, `crates/cli/tests/build.rs`; lsdocs.github.io `docs/content/plugins/index.md` ("API documentation" section; each plugin's settings table and entries).

- [ ] **Step 1:** lsdocs test `doc_syntax_follows_entries`: a Python project with `paths = ["pkg", { path = "pkg/legacy", doc_style = "numpy" }]`, a Google docstring in `pkg/a.py` and a NumPy one in `pkg/legacy/b.py`: the build succeeds, both pages show a Parameters section, stderr has no warning.
- [ ] **Step 2:** Bump every apidoc plugin, parsers and SDK in Cargo.lock; run the test (pass) and `mise exec -- nur ci`.
- [ ] **Step 3:** Docs: entries take `doc_format`/`doc_style`; nested entries override; `auto` decides per file and warns on outliers; defaults are defaults ("conventions are defaults" wording, no migration notes). Check with `LSDOCS_ORG_DIR="C:/dev/lsdocs WS" mise exec -- nur ci` in lsdocs.github.io (no warnings).
- [ ] **Step 4:** Commit and open both PRs.

## Final

- [ ] A fresh reviewer (most capable model) reviews every branch of the tier just finished before its PRs open; Critical and Important findings are fixed test-first.
