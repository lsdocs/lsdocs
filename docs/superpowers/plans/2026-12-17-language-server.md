# Language Server Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `lsdocs lsp`, a Language Server Protocol server for lsdocs projects (diagnostics, completion, hover, go to definition, quick fixes), plus optional descriptions in the plugin protocol.

**Architecture:** Descriptions land first in lsdocs-protocol, the SDK and the plugins that declare directives and roles. In lsdocs, the host gains overlays (editor text over disk), a concurrent one-document parser, the pre-render trees and a syntax snapshot. A new `lsdocs-lsp` crate implements the server on its own tokio JSON-RPC loop, with LSP types generated from the vendored `metaModel.json`. One session per `lsdocs.toml`.

**Tech Stack:** Rust 2024, tokio, serde/serde_json, nushell `nur` tasks; LSP 3.17.

**Spec:** `docs/superpowers/specs/2026-12-17-language-server-design.md` (lsdocs repository).

## Global Constraints

- No LSP crate dependency: not `lsp-types`, `tower-lsp`, `tower-lsp-server` or `lsp-server`.
- The plugin protocol gains no editor requests; the server answers from the host's syntax, trees and diagnostics.
- The server never renders, never writes output, and never writes results derived from overlay text to `.lsdocs-cache/`.
- LSP 3.17; position encoding UTF-16 by default, `utf-8` when the client offers it in `general.positionEncodings`.
- Descriptions are Markdown, optional, omitted on the wire when absent.
- An option on the wire is `"name": "flag"` or `"name": {"kind": "flag", "description": "..."}`; both deserialize to the same type.
- Protocol version becomes `1.0-rc.7`.
- Repository rules (each repo's AGENTS.md): no `unwrap`/`expect`/`panic` outside tests, `missing_docs`, ASCII-only comments and docs, Conventional Commits, LF, `nur ci` before committing; generated files are regenerated, never hand-edited.
- One tier of PRs at a time: open the next tier only after the previous one merges (`git fetch`, then `nur bump <crate>`). Tier 3's PRs are independent of each other and open together.
- Downloading `metaModel.json` (Task 10) needs the user's OK first (name, source URL, size).

## Review Focus

1. Non-ASCII text (CJK, emoji, combining marks) before a diagnostic or cursor: ranges and positions land on the right character in UTF-16 and in UTF-8. Test in Task 12.
2. CRLF line endings: positions count `\r\n` as one line break and columns don't include `\r`. Test in Task 12.
3. A `didChange` with several incremental changes, applied in order, then a build-stage diagnostic after the edit shifts and one inside it is dropped. Test in Task 12.
4. A file under no `lsdocs.toml`, or a project whose config fails to load or whose plugin fails to start: the server stays up, answers empty results, and reports the config problem on `lsdocs.toml`. Test in Task 13.
5. A document closed or edited again while its parse is pending: the stale result is discarded, not published. Test in Task 13.

---

## Tier 1: lsdocs-protocol

### Task 1: Descriptions in the protocol, rc.7

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`DirectiveSyntax`, `RoleSyntax`, `OptionSyntax` use, `PROTOCOL_VERSION`)
- Modify: `spec/wire.md` (declarations section, version notes), `AGENTS.md` (version line)
- Regenerate: `schema/`, `fixtures/` with `nur gen`
- Test: `crates/protocol/src/lib.rs` tests module

**Interfaces:**
- Produces:
  - `DirectiveSyntax.description: Option<String>`, `RoleSyntax.description: Option<String>` (serde `default`, `skip_serializing_if = "Option::is_none"`).
  - `pub struct OptionSpec { pub kind: OptionSyntax, pub description: Option<String> }`, with `impl From<OptionSyntax> for OptionSpec`; `DirectiveSyntax.options: BTreeMap<String, OptionSpec>`.
  - `OptionSpec` serializes as the bare kind string when `description` is `None`, else as `{"kind", "description"}`; deserializes from either.
  - `PROTOCOL_VERSION = "1.0-rc.7"`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn option_spec_wire_forms() {
    let short: OptionSpec = serde_json::from_str(r#""flag""#).unwrap();
    assert_eq!(short, OptionSpec { kind: OptionSyntax::Flag, description: None });
    let long: OptionSpec =
        serde_json::from_str(r#"{"kind": "value", "description": "CSS class"}"#).unwrap();
    assert_eq!(long.description.as_deref(), Some("CSS class"));
    assert_eq!(serde_json::to_string(&short).unwrap(), r#""flag""#);
    assert_eq!(
        serde_json::to_value(&long).unwrap(),
        serde_json::json!({"kind": "value", "description": "CSS class"})
    );
}

#[test]
fn descriptions_are_optional_on_the_wire() {
    let d: DirectiveSyntax = serde_json::from_str(r#"{"name": "note"}"#).unwrap();
    assert_eq!(d.description, None);
    assert!(!serde_json::to_string(&d).unwrap().contains("description"));
    let r: RoleSyntax =
        serde_json::from_str(r#"{"name": "kbd", "description": "A key."}"#).unwrap();
    assert_eq!(r.description.as_deref(), Some("A key."));
}
```

And update the existing version assertion to `"1.0-rc.7"`.

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p lsdocs-protocol option_spec descriptions_are`
Expected: compile errors (no `OptionSpec`, no `description`).

- [ ] **Step 3: Implement** the fields, `OptionSpec` (custom `Serialize`/`Deserialize`: an untagged helper enum of `OptionSyntax` or a struct; the `schema` feature's JSON Schema is `oneOf` the two), the version bump, and fix every constructor in the crate and in `tools/gen` that builds `options`.

- [ ] **Step 4: Update the spec and regenerate**

`spec/wire.md`: the two description fields and the option forms in the declarations section; a line under the version history: "`1.0-rc.7` added optional descriptions to directives, roles and options." Then `nur gen` and review the schema and fixture diff.

- [ ] **Step 5: Verify**

Run: `nur ci`
Expected: passes; `git diff --stat` shows only the files above.

- [ ] **Step 6: Commit and open the PR** (refs lsdocs/lsdocs#16)

```bash
git commit -am "feat: optional descriptions for directives, roles and options (1.0-rc.7)"
```

## Tier 2: lsdocs-plugin-sdk (after Task 1 merges)

### Task 2: SDK on rc.7

**Files:**
- Modify: `Cargo.lock` (`nur bump lsdocs-protocol`), `crates/plugin-sdk/src/lib.rs` (constructors of `options`, docs), `bindings/node/index.d.ts` (`description?: string` on the directive, role and option shapes; option values `"flag" | "value" | "required" | { kind, description? }`), `bindings/python/python/lsdocs_plugin/__init__.py` (docstrings mention `description`)
- Test: the SDK's existing tests plus one per binding

**Interfaces:**
- Consumes: Task 1's fields and `OptionSpec`.
- Produces: the SDK re-exports, unchanged names; Python and Node plugins can pass `description` keys in their dicts/objects.

- [ ] **Step 1: Write failing binding tests**: Python `test_declared_descriptions_reach_the_host` and Node `declared descriptions reach the host`, each declaring a directive with `description` and an option in the object form, and asserting the initialize result the binding sends carries both.
- [ ] **Step 2: Run them**: `cd bindings/python && uv run --quiet python -m pytest -q -k descriptions`; `nur test node`. Expected: fail before the bump (unknown field rejected or dropped).
- [ ] **Step 3: Bump and fix**: `nur bump lsdocs-protocol`; fix Rust constructors (`.into()` from `OptionSyntax`); update `index.d.ts` and docstrings.
- [ ] **Step 4: Verify**: `nur ci` (if it stops at "uv trampoline failed", run the pytest and `nur test node` commands by hand). Expected: all pass.
- [ ] **Step 5: Commit and open the PR**: `feat: protocol 1.0-rc.7: descriptions in declarations`.

## Tier 3: plugins with declarations (after Task 2 merges; independent)

Each task: bump the protocol and SDK, write a description for every directive, role and option the plugin declares (one sentence, Markdown, the docs site's voice; a second short line for arguments or options when useful), and add a test that fails while any is missing. Descriptions come from the docs site's pages for those plugins and from docutils/Sphinx/MyST semantics; never invent behavior the plugin does not have.

### Task 3: lsdocs-rst (parser-rst builtins)

**Files:**
- Create: `crates/parser-rst/src/descriptions.rs` (`pub(crate) fn directive(name: &str) -> Option<&'static str>`, `pub(crate) fn role(name: &str) -> Option<&'static str>`, `pub(crate) fn option(directive: &str, option: &str) -> Option<&'static str>`)
- Modify: `crates/parser-rst/src/lib.rs` (the builtins built from `lsdocs_rst::standard_spec` fill `description`s), `Cargo.lock`
- Test: `crates/parser-rst/src/tests.rs`

- [ ] **Step 1: Failing test** `builtins_have_descriptions`: for every directive and role in the parse capability's `builtins`, and every option of each directive, the description is `Some` and non-empty; the failure message lists the missing names.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-parser-rst builtins_have_descriptions`. Expected: FAIL listing every name.
- [ ] **Step 3: Bump** (`nur bump lsdocs-protocol`, `nur bump lsdocs-plugin-sdk`), **write** `descriptions.rs` and wire it in.
- [ ] **Step 4: Verify**: `nur ci` (bindings by hand if needed). Expected: pass.
- [ ] **Step 5: Commit and PR**: `feat(parser-rst): descriptions for the built-in directives and roles`.

### Task 4: lsdocs-markdown (parser-myst builtins)

Same shape as Task 3 in `crates/parser-myst/src/` (descriptions next to where its `Builtins` are built), test `builtins_have_descriptions`. Commit: `feat(parser-myst): descriptions for the built-in directives and roles`.

### Task 5: lsdocs-sphinx-addons

Same shape: descriptions on every `DirectiveSyntax`/`RoleSyntax` built in `crates/sphinx-addons/src/lib.rs` (the `directive(...)` helper takes the description, or a lookup like Task 3's), test `declarations_have_descriptions` over the plugin's `Defines`. Commit: `feat: descriptions for Sphinx's directives and roles`.

### Task 6: lsdocs-extras and lsdocs-apidoc

Same shape in each repo (`crates/extras/src/lib.rs`; `crates/apidoc-plugin/src/lib.rs`), test `declarations_have_descriptions`. Two PRs. Commits: `feat: descriptions for the declared directives and roles`.

## Tier 4: lsdocs (after Tier 3 merges; Tasks 7-12 can be built earlier with `nur link`)

Branch `feat/language-server`. Start with `nur bump lsdocs-protocol` and the bumps of every plugin crate Tier 3 changed.

### Task 7: Host overlays and memory-only cache entries

**Files:**
- Modify: `crates/host/src/lib.rs` (`Session`, `run_pipeline`'s parse stage), `crates/host/src/cache.rs`
- Test: `crates/host/src/lib.rs` tests module

**Interfaces:**
- Produces:
  - `pub struct Overlays` (cheap `Clone`, `Arc<RwLock<HashMap<String, String>>>` inside), keyed by source path relative to the source directory with `/` separators; `pub fn set(&self, source: &str, text: String)`, `pub fn remove(&self, source: &str)`, `pub fn get(&self, source: &str) -> Option<String>`.
  - `Session::overlays(&self) -> Overlays` (the session's set; shared with every build and parser).
  - `Cache::remember<T: Serialize>(&self, key: &str, value: &T, dependencies: &[String])`: like `put`, memory only.
  - The parse stage reads a source's overlay text when there is one, and stores its parse result with `remember`, not `put`.

- [ ] **Step 1: Failing tests**
  - `overlays_replace_disk_text`: a project with `a.md` containing a heading; set an overlay for `a.md` with different text; `build()` (output off); the report's source text for `a.md` is the overlay's; after `remove`, the next build sees the disk text.
  - `overlay_results_stay_off_disk`: with the cache on, build with an overlay; no file under `.lsdocs-cache/` decodes to an entry for the overlay text (compare the cache directory listing before and after: unchanged count for the parse phase of `a.md`).
- [ ] **Step 2: Run**: `cargo test -p lsdocs-host overlays overlay_results`. Expected: compile errors.
- [ ] **Step 3: Implement** `Overlays`, `Session::overlays`, `Cache::remember`, and the parse-stage read.
- [ ] **Step 4: Verify**: `cargo test -p lsdocs-host`. Expected: pass.
- [ ] **Step 5: Commit**: `feat(host): overlays replace source text; their results stay in memory`.

### Task 8: One-document parser that runs beside builds

**Files:**
- Modify: `crates/host/src/lib.rs`
- Test: `crates/host/src/lib.rs` tests module

**Interfaces:**
- Consumes: Task 7's `Overlays`, `Cache::remember`.
- Produces:
  - `pub struct DocumentParser` (`Clone + Send + Sync`): the parser clients, an `Arc<Syntax>` (from `Plugins::syntax`), the cache, the source directory.
  - `Session::parser(&self) -> DocumentParser`: valid until the session's plugins restart (a build that restarts them, or a new session); callers take a new one after each build.
  - `DocumentParser::parse(&self, source: &str, text: &str) -> Result<Option<ParseResult>, HostError>`: `None` when no parser handles `source` (by extension and `wants_file`); results cached with `remember`; the result's diagnostics are the parse stage's for that document.
  - `DocumentParser::handles(&self, source: &str) -> bool`.
  - This is the spec's `Session::parse`, as a handle so it can run while a build holds the session mutably (the spec's concurrency rule).

- [ ] **Step 1: Failing tests**
  - `parser_matches_the_build`: for a document with a parser problem, `parser().parse(source, text)` gives the same diagnostics as `build()`'s `parser_diagnostics()` for it.
  - `parser_runs_during_a_build`: with a test plugin whose project hook waits on a `tokio::sync::Notify`, start `build()` on one task, call `parse` on another and get its result before releasing the hook.
  - `parser_declines_unknown_files`: `parse("x.unknown", "")` is `Ok(None)`.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-host parser_`. Expected: compile errors.
- [ ] **Step 3: Implement**; refactor the parse stage of `run_pipeline` to call the same per-document function so the two can't drift.
- [ ] **Step 4: Verify**: `cargo test -p lsdocs-host`. Expected: pass.
- [ ] **Step 5: Commit**: `feat(host): parse one document beside a build`.

### Task 9: Pre-render trees and the syntax snapshot

**Files:**
- Modify: `crates/host/src/lib.rs`
- Test: `crates/host/src/lib.rs` tests module

**Interfaces:**
- Produces:
  - `BuildReport::trees: Vec<Document>`: for a build without output, every document as it stands after the hooks before render (empty for builds with output).
  - `Session::syntax(&self) -> Arc<Syntax>`: the resolved syntax the parse stage passes to parsers (builtins plus plugin definitions), with descriptions.

- [ ] **Step 1: Failing tests**
  - `trees_after_hooks`: with transform-links' behavior stubbed by a test hook that sets a `Link`'s `target`, a build without output returns a tree whose link has that target.
  - `syntax_carries_descriptions`: a test plugin declaring a directive with a description; `session.syntax()` has it.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-host trees_after syntax_carries`. Expected: compile errors.
- [ ] **Step 3: Implement** (move `documents` into the report at the `output == None` return).
- [ ] **Step 4: Verify**: `cargo test -p lsdocs-host`. Expected: pass.
- [ ] **Step 5: Commit**: `feat(host): pre-render trees and the resolved syntax`.

### Task 10: Generated LSP types

**Files:**
- Create: `crates/lsp/Cargo.toml` (`lsdocs-lsp`), `crates/lsp/src/lib.rs`, `crates/lsp/metaModel.json` (vendored; LSP 3.17, from `https://raw.githubusercontent.com/microsoft/vscode-languageserver-node/release/protocol/3.17.5/protocol/metaModel.json` or the current 3.17 release tag; ask the user before downloading), `crates/lsp/src/types.rs` (generated)
- Create: `crates/lsp-gen/Cargo.toml` (`lsdocs-lsp-gen`, `publish = false`), `crates/lsp-gen/src/main.rs`, `crates/lsp-gen/src/allowlist.rs`
- Modify: `nurfile` (`def "nur gen lsp"`: `cargo run -p lsdocs-lsp-gen -- crates/lsp/metaModel.json crates/lsp/src/types.rs`), `AGENTS.md` (generated files list)
- Test: `crates/lsp-gen/src/main.rs` tests, `crates/lsp/src/types.rs` round trips in `crates/lsp/src/tests.rs`

**Interfaces:**
- Produces: in `lsdocs_lsp::types`, serde types for the allowlist: requests `initialize`, `shutdown`, `textDocument/completion`, `textDocument/hover`, `textDocument/definition`, `textDocument/codeAction`, `client/registerCapability`; notifications `initialized`, `exit`, `$/cancelRequest`, `textDocument/didOpen`, `didChange`, `didSave`, `didClose`, `textDocument/publishDiagnostics`, `workspace/didChangeWatchedFiles`, `window/logMessage`, `window/showMessage`; and every structure, enumeration and type alias they reach. Struct and field names follow the model (`camelCase` on the wire via `#[serde(rename_all = "camelCase")]`, snake_case in Rust); `or` types become `#[serde(untagged)]` enums named by the generator deterministically; optional properties are `Option<T>` with `skip_serializing_if`. The file starts with a "generated by `nur gen lsp`, do not edit" comment.

- [ ] **Step 1: Failing tests**
  - In lsdocs-lsp-gen: `types_are_current`: generate into a string and compare with `crates/lsp/src/types.rs` (fails until generated).
  - In lsdocs-lsp: `initialize_round_trip`, `did_change_round_trip`, `publish_diagnostics_round_trip`, `completion_round_trip`: each parses a recorded message (VS Code's shapes, kept in `crates/lsp/tests/messages/*.json`) and serializes it back to equal JSON.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp-gen -p lsdocs-lsp`. Expected: fail.
- [ ] **Step 3: Implement** the generator (`serde_json` over the model; emit with plain string building), run `nur gen lsp`, review the generated file.
- [ ] **Step 4: Verify**: `cargo test -p lsdocs-lsp-gen -p lsdocs-lsp`; `nur ci`. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): LSP 3.17 types generated from the meta model`.

### Task 11: Transport

**Files:**
- Create: `crates/lsp/src/transport.rs`
- Test: `crates/lsp/src/transport.rs` tests

**Interfaces:**
- Produces:
  - `pub enum Message { Request { id: RequestId, method: String, params: serde_json::Value }, Notification { method: String, params: serde_json::Value }, Response { id: RequestId, result: Option<serde_json::Value>, error: Option<ResponseError> } }`.
  - `pub async fn read_message<R: AsyncBufRead + Unpin>(r: &mut R) -> Result<Option<Message>, TransportError>` (`None` at EOF); `pub async fn write_message<W: AsyncWrite + Unpin>(w: &mut W, m: &Message) -> Result<(), TransportError>`.
  - Error codes as constants: `METHOD_NOT_FOUND = -32601`, `INVALID_PARAMS = -32602`, `REQUEST_CANCELLED = -32800`, `CONTENT_MODIFIED = -32801`, `SERVER_NOT_INITIALIZED = -32002`.

- [ ] **Step 1: Failing tests**: `reads_split_and_joined_messages` (two messages in one buffer; one message split across reads via `tokio_test::io` or a duplex), `rejects_bad_headers` (missing `Content-Length`, non-numeric length: `TransportError`, not a panic), `writes_content_length_in_bytes` (a body with non-ASCII text).
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp transport`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify**: same command. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): JSON-RPC transport over stdio`.

### Task 12: Positions, diagnostics and the diagnostics store

**Files:**
- Create: `crates/lsp/src/text.rs` (line index, encodings, edits), `crates/lsp/src/diagnostics.rs`
- Test: in each file

**Interfaces:**
- Produces:
  - `pub enum Encoding { Utf16, Utf8 }`; `pub struct LineIndex` built from text; `LineIndex::position(&self, text: &str, offset: usize, enc: Encoding) -> Position`; `LineIndex::offset(&self, text: &str, pos: Position, enc: Encoding) -> Option<usize>`.
  - `pub fn apply_change(text: &mut String, change: &TextDocumentContentChangeEvent, enc: Encoding) -> Option<(Range<usize>, usize)>`: applies one incremental (or full) change; returns the replaced byte range and the new text's length (full replace returns `None`).
  - `pub struct Stored { pub parse: Vec<Diagnostic>, pub build: Vec<Diagnostic> }` per document (host `Diagnostic`s with byte spans); `Stored::shift(&mut self, replaced: Range<usize>, new_len: usize)`: build-stage diagnostics after the range move by the length difference; ones overlapping it are dropped; `Stored::published(&self) -> Vec<Diagnostic>`: parse plus build.
  - `pub fn to_lsp(d: &protocol::Diagnostic, text: &str, index: &LineIndex, enc: Encoding) -> types::Diagnostic`: severity mapped (Error=1, Warning=2, Info=3, Hint=4), `code`, `source: "lsdocs"`, a missing span at (0,0).

- [ ] **Step 1: Failing tests**
  - `positions_utf16_and_utf8`: text `"a\u{1F600}b\nc"`: offset of `b` is (0,3) in UTF-16 and (0,5) in UTF-8; and back.
  - `positions_crlf`: `"x\r\ny"`: offset of `y` is (1,0); a position past the end of line 0 clamps to before `\r`.
  - `combining_marks`: `"e\u{301}x"`: `x` at (0,2) UTF-16.
  - `several_changes_in_order`: two incremental changes in one `didChange` applied in order give the expected text.
  - `build_diagnostics_shift_and_drop`: a build-stage diagnostic at bytes 20..25 and one at 5..8; replace 4..10 with 2 bytes; the first moves to 16..21, the second is dropped; parse-stage ones are untouched.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp text diagnostics`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify**: same. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): positions, incremental edits and the diagnostics store`.

### Task 13: Server core: projects, lifecycle, documents, builds

**Files:**
- Create: `crates/lsp/src/server.rs` (main loop, dispatch), `crates/lsp/src/project.rs` (one per `lsdocs.toml`)
- Modify: `crates/lsp/src/lib.rs` (`pub async fn run<R, W>(input: R, output: W, builtins: Builtins) -> Result<(), ServerError>`)
- Test: `crates/lsp/tests/server.rs` (drives `run` over a `tokio::io::duplex` with a temporary project and test plugins compiled in through `Builtins`)

**Interfaces:**
- Consumes: Tasks 7-12.
- Produces:
  - `run`: serves until `exit`; exit code semantics per LSP (`exit` after `shutdown` is success).
  - Capabilities: `textDocumentSync` incremental with `save`, `completionProvider` (trigger characters `.`, ` `, `:`, `{`), `hoverProvider`, `definitionProvider`, `codeActionProvider` (kinds `quickfix`, `source.fixAll.lsdocs`), `positionEncoding`.
  - `Project`: found from a file's path as the nearest `lsdocs.toml` at or above it within the workspace folders; started on the first open file under it; holds the `Session` (on its own task, which runs builds), the latest `DocumentParser`, `Overlays`, `Arc<Syntax>`, the last build's trees, the diagnostics `Stored` per file, and documents' texts and versions.
  - Behavior: `didChange` debounced 150 ms per document, then `DocumentParser::parse` on the overlay text, stale results (older version, closed document) discarded; `didSave` and the initial open debounced 300 ms per project, then a build (coalesced: a save during a build queues one more); after each build, publish every file that has or had diagnostics, including non-source files (doc comments, included fragments: build-stage only, never parsed alone, no overlay); config files (`Session::config_files`) watched via dynamic `workspace/didChangeWatchedFiles` registration when the client supports it, else a server-side watcher (as `crates/cli/src/serve.rs` does); a change starts a new session.
  - A config error or plugin start failure: diagnostic on `lsdocs.toml` plus `window/showMessage`; the project keeps its last good session or none; requests answer empty.
  - Logs: `tracing` to stderr, and events at info and above also as `window/logMessage`.

- [ ] **Step 1: Failing tests** (in `crates/lsp/tests/server.rs`)
  - `lifecycle`: `initialize` returns the capabilities above; `shutdown`; `exit` ends `run` with `Ok`.
  - `typing_publishes_parse_diagnostics`: open a document with a lint finding (a test parser plugin reporting one per line containing `TODO`); a `publishDiagnostics` with it arrives; change the text to remove `TODO`; the next publish for that document is empty.
  - `save_publishes_build_diagnostics`: a test hook reports a broken-link diagnostic on save; it arrives; typing elsewhere keeps it, shifted.
  - `no_project_is_quiet`: opening a file under no `lsdocs.toml` publishes nothing and completion returns an empty list.
  - `bad_config_is_reported`: an invalid `lsdocs.toml`: a diagnostic on it and a `window/showMessage`; the server still answers `shutdown`.
  - `stale_parse_is_dropped`: two quick `didChange`s, a test parser that delays the first; only the second version's diagnostics are published.
  - `two_projects`: two sibling folders, each with `lsdocs.toml`; diagnostics route to each project's files.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp --test server`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify**: same, then `nur ci`. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): projects, documents, diagnostics as you type and on save`.

### Task 14: Code actions

**Files:**
- Create: `crates/lsp/src/actions.rs`
- Test: `crates/lsp/tests/server.rs`

**Interfaces:**
- Consumes: Task 13's per-document stored diagnostics, Task 12's conversions.
- Produces: `textDocument/codeAction`: one `quickfix` per fix of each diagnostic in the requested range (title = fix message, `diagnostics` = that diagnostic, edit = its edits); when the document has safe fixes, one `source.fixAll.lsdocs` action titled "Fix all safe lint problems" with the safe fixes chosen as `crates/cli/src/lint.rs` chooses them (first safe fix per diagnostic, skipping overlaps; reuse that logic by moving it into a shared function in the host or a small module both use).

- [ ] **Step 1: Failing test** `code_actions_from_fixes`: a document with two diagnostics, each with a safe fix and one with an extra unsafe fix: the quick fixes list all three; the fix-all action's edits are the two safe ones.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp --test server code_actions`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify**: same. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): quick fixes and fix-all from lint fixes`.

### Task 15: Completion and hover

**Files:**
- Create: `crates/lsp/src/complete.rs`
- Test: `crates/lsp/src/complete.rs` unit tests, `crates/lsp/tests/server.rs`

**Interfaces:**
- Consumes: the project's `Arc<Syntax>` snapshot (Task 9); the document's syntax from the handling parser's extension (`rst` for `.rst`/`.txt`, MyST for `.md`).
- Produces:
  - `pub enum Context { DirectiveName, OptionName { directive: String }, RoleName, None }`; `pub fn context(text: &str, offset: usize, markup: Markup) -> Context` with `Markup { Rst, Myst }`. Rules: rst directive name after `.. ` at a line's start; rst option after `:` at the option indent of a directive block; rst role after `:` not preceded by a word character; MyST directive name after a fence opener and `{`; MyST role after `{` preceded by whitespace or line start.
  - Completion items: directives `Function`, roles `Keyword`, options `Property`; `detail` for directives "N required, M optional argument(s); content: kind"; `documentation` from `description` as Markdown; domain patterns `py:*` complete as `py:`.
  - Hover over a directive or role name: description plus the detail line.
  - Completion and hover read only the snapshot, never wait for a build.

- [ ] **Step 1: Failing tests**
  - `contexts`: table-driven cases for both markups, including `".. no"` -> `DirectiveName`, `"   :cl"` inside `.. image:: x` -> `OptionName { directive: "image" }`, `"text :ro"` -> `RoleName`, `"a:b"` -> `None`, MyST "```{no" -> `DirectiveName`.
  - `completion_with_descriptions` (server test): the test plugin declares `note` with a description; completion after `.. ` includes `note` with that documentation.
  - `hover_shows_description`.
  - `completion_during_a_build`: a build blocked in a hook; completion still answers.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp contexts completion hover`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify**: same. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): completion and hover for directives, roles and options`.

### Task 16: Go to definition

**Files:**
- Create: `crates/lsp/src/definition.rs`
- Test: `crates/lsp/tests/server.rs`

**Interfaces:**
- Consumes: the last build's `trees` (Task 9); `Node::anchor_id()` and `Link.target` from lsdocs-doctree.
- Produces: `textDocument/definition`: the innermost `Link` with a `target` whose span contains the position, in the document's last-build tree; the location is the span of the node whose `anchor_id()` equals the target's `anchor` in the target `document`, or that document's start (0,0) without an anchor; external or unresolved targets answer `null`. Positions are not mapped through edits since the build.

- [ ] **Step 1: Failing test** `definition_across_documents`: `a.md` links to a section in `b.md` (a test hook resolves the target); definition on the link in `a.md` returns `b.md` at the section's heading line.
- [ ] **Step 2: Run**: `cargo test -p lsdocs-lsp --test server definition`. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Verify**: same. Expected: pass.
- [ ] **Step 5: Commit**: `feat(lsp): go to definition for cross-references`.

### Task 17: `lsdocs lsp`, end to end, docs

**Files:**
- Modify: `crates/cli/src/main.rs` (`Commands::Lsp`, no options; runs `lsdocs_lsp::run(stdin, stdout, builtins())`; logs to stderr), `crates/cli/Cargo.toml`, root `Cargo.toml` (`lsdocs-lsp` in `[workspace.dependencies]`), `README.md` (the subcommand and the Known limitations from the spec)
- Test: `crates/cli/tests/lsp.rs`

- [ ] **Step 1: Failing test** `lsp_end_to_end`: spawn `CARGO_BIN_EXE_lsdocs lsp` on a copy of a small project using built-in parser-rst; initialize; open a document with a trailing-whitespace line; receive its lint diagnostic; request completion after `.. ` and see `note` with a description; request code actions and see the fix; shutdown; exit; the process exits 0.
- [ ] **Step 2: Run**: `cargo test -p lsdocs --test lsp`. Expected: fail (no subcommand).
- [ ] **Step 3: Implement** the subcommand and README text.
- [ ] **Step 4: Verify**: `nur ci`. Expected: pass.
- [ ] **Step 5: Commit, open the PR** closing lsdocs#16: `feat: lsdocs lsp, a language server`.

## Tier 5: docs (after Task 17 merges)

### Task 18: lsdocs.github.io page

**Files:**
- Create: `docs/content/guide/language-server.md`; modify the site's navigation config to list it
- Test: the site builds (`nur ci` there)

- [ ] **Step 1:** Write the page: what `lsdocs lsp` does (the five features), how an editor starts it (`lsdocs lsp` over stdio; the VS Code extension is separate and coming), projects (one per `lsdocs.toml`; nested not supported), what is checked as you type versus on save, which files get diagnostics, and the Known limitations. Descriptions: a short section for plugin authors on `description` fields (directives, roles, the option object form).
- [ ] **Step 2:** `nur ci`. Expected: pass.
- [ ] **Step 3:** Commit and PR: `docs: the language server`.
