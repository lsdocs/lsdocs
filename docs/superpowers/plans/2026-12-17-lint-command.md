# `lsdocs lint` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An `lsdocs lint` command that lists a project's lint findings and parser problems at their own severity, fixes the safe ones, and gives CI an exit code.

**Architecture:** The protocol's `Fix` carries `safe`, and parser-rst fills it in. The host gains a build option that stops before render, and keeps note of which diagnostics came from parsers. The CLI runs that pipeline (through a `Session` when fixing), filters and prints, and applies safe fixes in passes.

**Tech Stack:** Rust (tokio, clap, serde_json), nushell `nur` tasks; repos lsdocs-protocol, lsdocs-plugin-sdk, lsdocs-rst, lsdocs, lsdocs.github.io.

**Spec:** `docs/superpowers/specs/2026-12-17-lint-command-design.md` (lsdocs).

## Global Constraints

- Merge order, one tier at a time: tier 1 lsdocs-protocol (Task 1); tier 2 lsdocs-plugin-sdk (Task 2) and lsdocs-rst (Task 3); tier 3 lsdocs (Tasks 4-6) and lsdocs.github.io (Task 7). Open a tier's PRs only after the previous tier merges; work ahead locally with `nur link ../<repo>` and never commit a `Cargo.lock` that records links. After an upstream merge: `git fetch`, `nur bump`.
- `Fix.safe`: `bool`, serialized only when true (`skip_serializing_if` false); absent means not safe.
- Lint output text: `BuildReport::format_diagnostic` at the diagnostic's own severity, to stdout, sorted by file, then position, then rule.
- JSON: an array of `{path, line, column, severity, rule, message, fixes: [{message, safe, edits: [{start, end, text}]}]}`, as `rst-linter --format json`; `line`/`column` from 1, column in characters; `rule` is the diagnostic's `code`, or `parser` when it has none.
- Exit codes: 1 when a printed item is at or above `--level` (default `warning`; `error|warning|info|hint`), 0 otherwise, 2 when the pipeline fails (config, plugin start or crash, any `HostError`).
- `--fix`: safe fixes only, the first safe fix of each finding, edits applied back to front, overlapping fixes left for the next pass, at most 5 passes, a file written only if its text changed and its disk text still equals the text that was parsed; only documents in the source directory are edited.
- Reported: every `lint: true` diagnostic, and every non-lint diagnostic from the parse stage (parsers' own, and "file is not valid UTF-8"). Not reported: normalize, hooks, unresolved references, render.
- Conventions: Conventional Commits; LF; ASCII-only comments and docs; `missing_docs`; no `unwrap`/`expect`/`panic` outside tests; dependencies in `[workspace.dependencies]`; README Known limitations / TODO for what is left open.
- Commit trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; PR bodies end with `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.

## Review Focus

1. A lint run must not evict cached renders: the next `lsdocs build` after `lsdocs lint` reuses them (Task 4, `lint_run_keeps_render_cache`).
2. A file edited between the pipeline and the fix (or a CRLF file) is not corrupted: a fix is applied only to text equal to what was parsed (Task 6, `fix_skips_changed_files`).
3. `PATHS` given as a directory, or with `./` or a trailing slash, still matches (Task 5, `paths_limit_output`).
4. A project with no renderer configured can still be linted (Task 4, `no_output_needs_no_renderer`).
5. A finding in a doc comment (absolute source) is printed, but never edited or matched against the source directory by mistake (Task 6, `fix_never_edits_outside_the_source_dir`).

---

### Task 1: Protocol `Fix.safe`

**Files:**
- Modify: `lsdocs-protocol/crates/protocol/src/lib.rs` (`Fix`), `spec/wire.md` (the fixes paragraph), `tools/gen/src/examples.rs` (the lint diagnostic example's fix: `safe: true`)
- Regenerate: `nur gen`

**Interfaces:**
- Produces: `Fix { message: String, edits: Vec<TextEdit>, safe: bool }` (Default: `safe: false`).

- [ ] **Step 1: Write the failing test** in `lib.rs` tests, beside `diagnostic_fixes_round_trip`:

```rust
#[test]
fn fix_safe_round_trip() {
    let safe = Fix { message: "m".into(), edits: vec![], safe: true };
    assert_eq!(serde_json::to_value(&safe).unwrap()["safe"], true);
    let bytes = msgpack::encode(&safe).unwrap();
    assert_eq!(msgpack::decode::<Fix>(&bytes).unwrap(), safe);
    let offered = Fix { message: "m".into(), ..Fix::default() };
    assert!(serde_json::to_value(&offered).unwrap().get("safe").is_none());
    let old: Fix = serde_json::from_value(serde_json::json!({"message": "m", "edits": []})).unwrap();
    assert!(!old.safe);
}
```

- [ ] **Step 2: Run** `cargo test -p lsdocs-protocol fix_safe` — Expected: compile error, no field `safe`.
- [ ] **Step 3: Implement** the field, documented ("Whether the fix keeps the meaning, so tools may apply it without asking; omitted when false."), `#[serde(default, skip_serializing_if = "is_false")]` (add `fn is_false(b: &bool) -> bool` if none exists). wire.md: one sentence after the `fixes` description saying the same. Set `safe: true` on the example fix; `nur gen`.
- [ ] **Step 4: Run** `nur ci` — Expected: rc 0 (generated schema and fixtures updated).
- [ ] **Step 5: Commit** `feat!: fixes say whether they are safe`; push branch `feat/fix-safe`; PR (tier 1).

### Task 2: SDK binding

**Files:**
- Modify: `lsdocs-plugin-sdk/bindings/node/index.d.ts` (`Fix` interface: `safe?: boolean`, doc comment as in Task 1); any other `Fix` literal the bump breaks (`..Default::default()`).

**Interfaces:**
- Consumes: Task 1's `Fix.safe`.

- [ ] **Step 1:** `nur bump` (after Task 1 merges; before, `nur link ../lsdocs-protocol`), then `cargo test --workspace` — Expected: passes or fails only on `Fix` literals; fix those.
- [ ] **Step 2:** Add `safe` to `index.d.ts`; run `nur test node` — Expected: fail 0.
- [ ] **Step 3: Commit** `feat: Fix.safe in the Node binding` with the lock bump in its own `build: bump lsdocs-protocol` commit; PR (tier 2).

### Task 3: parser-rst passes `safe` through

**Files:**
- Modify: `lsdocs-rst/crates/parser-rst/src/lint.rs` (`diagnostic`: `safe: fix.safe`)
- Test: `lsdocs-rst/crates/parser-rst/src/lint_tests.rs`

**Interfaces:**
- Consumes: Task 1's `Fix.safe`. Produces: parser-rst diagnostics whose fixes carry rst-linter's `safe`.

- [ ] **Step 1: Write the failing test** `fixes_say_whether_they_are_safe`, using the file's `parse` helper on a whole document `"Steps:\n- one\n- two\n\nText  \n"`:

```rust
let found = parse("safe", "Steps:\n- one\n- two\n\nText  \n", None, false).await;
let fix = |code: &str| found.iter().find(|d| d.code.as_deref() == Some(code)).unwrap().fixes[0].safe;
assert!(fix("trailing-whitespace"));
assert!(!fix("list-in-paragraph"));
```

- [ ] **Step 2: Run** `cargo test -p lsdocs-parser-rst fixes_say` (protocol linked or bumped) — Expected: FAIL (`trailing-whitespace` fix not safe).
- [ ] **Step 3: Implement** the one field in `diagnostic()`.
- [ ] **Step 4: Run** `nur ci` (with the Python and Node binding tests by hand if the uv launcher fails) — Expected: pass.
- [ ] **Step 5: Commit** `feat(parser-rst): fixes say whether they are safe` (+ lock bump commit); PR (tier 2).

### Task 4: Host: stop before render, parser diagnostics

**Files:**
- Modify: `lsdocs/crates/host/src/lib.rs` (`BuildOptions`, `BuildReport`, `Session`, `run_pipeline`, `format_diagnostic`); every `BuildOptions { .. }` literal in the workspace gets `..BuildOptions::default()`.
- Test: `lsdocs/crates/host/src/lib.rs` tests (the fake-plugin harness the existing pipeline tests use).

**Interfaces:**
- Produces:
  - `BuildOptions { cache: bool, output: bool }`, `Default` = both true. `output: false`: `run_pipeline` returns after the unresolved-references step (before render); no output written or deleted; no `NoRenderer` error; `Session::build` skips `manifest::write` and `cache.prune()` (keeps entries it did not use).
  - `BuildReport::parser_diagnostics(&self) -> &[Diagnostic]`: the diagnostics pushed in the parse loop (the parsers' own and not-UTF-8), cached results included. They stay in `diagnostics` too (they are its first entries; store the count, set right after the parse loop).
  - `BuildReport::position(&self, d: &Diagnostic) -> Option<(usize, usize)>`: line and column from 1 of `d.span.start`, from the document's text or an absolute file read from disk (the logic now inside `format_diagnostic`, which then calls it).
  - `BuildReport::source_text(&self, source: &str) -> Option<&str>`: a parsed document's text.

- [ ] **Step 1: Write failing tests:**
  - `no_output_writes_nothing`: a project with a parser and renderer, built with `output: false` → `report.written` and `report.changed` empty, the output directory does not exist, `report.documents` counts the parsed documents.
  - `no_output_needs_no_renderer`: a project with only a parser → `output: false` succeeds; with `output: true` still `HostError::NoRenderer`.
  - `parser_diagnostics_are_the_parse_stage_ones`: a fake parser returning one warning, plus a non-UTF-8 file, plus a document with a duplicate id (a normalize problem) → `parser_diagnostics()` is exactly the parser's warning and the not-UTF-8 error; `diagnostics` holds all three. Built twice with the cache: the second report's `parser_diagnostics()` is the same.
  - `lint_run_keeps_render_cache`: build (output) twice, note the second `cached`; a session with `output: false` builds; a third output build's `cached` equals the second's.
- [ ] **Step 2: Run** `cargo test -p lsdocs-host` — Expected: the four fail (no `output` field first).
- [ ] **Step 3: Implement** per Interfaces; `output` is passed to `run_pipeline` and kept on `Session`.
- [ ] **Step 4: Run** `cargo test -p lsdocs-host`, then `nur ci` — Expected: pass, existing format tests included.
- [ ] **Step 5: Commit** `feat(host): build without output, and tell parser diagnostics apart`.

### Task 5: CLI `lsdocs lint` (list, level, paths, JSON)

**Files:**
- Create: `lsdocs/crates/cli/src/lint.rs`
- Modify: `lsdocs/crates/cli/src/main.rs` (`Commands::Lint`)
- Test: `lsdocs/crates/cli/tests/lint.rs` (helpers as in `tests/build.rs`: temp project, `lsdocs` runner); gated on the `parser-rst`, `parser-myst` and `transform-links` features like other plugin tests.

**Interfaces:**
- Consumes: Task 4's `BuildOptions.output`, `parser_diagnostics`, `position`, `format_diagnostic`.
- Produces:
  - `Commands::Lint { paths: Vec<PathBuf>, config: PathBuf (-c, default "lsdocs.toml"), source_dir: Option<String>, no_cache: bool, fix: bool, format: Format (text|json), level: Level (error|warning|info|hint, default warning) }`.
  - `lint::reported(report: &BuildReport) -> Vec<&Diagnostic>`: `lint: true` ones plus `parser_diagnostics()`, without duplicates (a lint diagnostic is in both), sorted by (source, span start, code).
  - `lint::selected(items, paths, root, source_dir) -> Vec<&Diagnostic>`: a diagnostic's file is `source` if absolute, else `root/source_dir/source`; it is kept when `paths` is empty or the file is, or is under, one of `paths` made absolute with `std::path::absolute` (compare components; no `canonicalize`).
  - `lint::print(report, items, Format)`; `lint::exit_code(items, Level) -> ExitCode` (1 or 0); pipeline errors map to `ExitCode::from(2)` in `main.rs`.

- [ ] **Step 1: Write failing tests** (project: `lsdocs.toml` with `parser-rst`, `parser-myst`, `transform-links`, `render-html` builtins; `docs/index.rst` = `"Title\n=====\n\nText  \n"`):
  - `lint_lists_findings_and_fails`: stdout has the line `warning[trailing-whitespace]: index.rst:4:5: ` (prefix); exit code 1; no `site/` directory.
  - `level_error_passes_warnings`: `--level error` → exit 0, the line still printed.
  - `parser_problems_are_reported`: `docs/index.rst` = `"Text :nosuchrole:`x`.\n"` → stdout has `Unknown interpreted text role`; exit 1.
  - `build_problems_are_not_reported`: `docs/a.md` = `"# A\n\n[Gone](missing.md)\n"` and a clean `index.rst` → stdout empty, exit 0 (while `lsdocs build` on the same project warns `broken-link`).
  - `paths_limit_output`: findings in `docs/index.rst` and `docs/sub/b.rst`; `lint docs/sub` and `lint ./docs/sub/` print only `sub/b.rst` lines.
  - `json_output`: `--format json` → one element with `path` `"index.rst"`, `line` 4, `column` 5, `severity` `"warning"`, `rule` `"trailing-whitespace"`, `fixes[0].safe` true, `fixes[0].edits[0]` = `{"start": 17, "end": 19, "text": ""}`.
  - `config_error_exits_2`: `lsdocs.toml` = `"[[plugins]]\nname = \"x\"\nbuiltin = \"nope\"\n"` → exit 2.
- [ ] **Step 2: Run** `cargo test -p lsdocs --test lint` — Expected: fail (no `lint` subcommand).
- [ ] **Step 3: Implement**: load config as `build` does, `lsdocs_host::build` with `BuildOptions { cache: !no_cache, output: false }`, then `reported` → `selected` → `print` → exit code. Summary line via `tracing::info!` ("N findings in M files, K fixable with --fix"; K = items with a safe fix).
- [ ] **Step 4: Run** `cargo test -p lsdocs --test lint` and `nur ci` — Expected: pass.
- [ ] **Step 5: Commit** `feat: lsdocs lint`.

### Task 6: `lsdocs lint --fix`

**Files:**
- Modify: `lsdocs/crates/cli/src/lint.rs`
- Test: `lsdocs/crates/cli/tests/lint.rs`, unit tests in `lint.rs`

**Interfaces:**
- Consumes: Task 5's `reported`/`selected`; Task 4's `source_text`; Task 1's `Fix.safe`.
- Produces: `lint::apply(text: &str, fixes: &[&Fix]) -> (String, usize)` (applied count), and the pass loop over a `lsdocs_host::Session` (started once, `build()` per pass, `stop()` at the end).

- [ ] **Step 1: Write failing tests:**
  - unit `apply_skips_overlaps`: `apply("abcdef", [fix 1..3 -> "X", fix 2..4 -> "Y", fix 4..5 -> ""])` → `("aXdf", 2)`.
  - `fix_rewrites_safe_findings`: `--fix` on the Task 5 project → `docs/index.rst` reads `"Title\n=====\n\nText\n"`, stdout empty, exit 0.
  - `fix_leaves_unsafe_fixes`: `docs/index.rst` = `"Steps:\n- one\n- two\n"` → file unchanged, `list-in-paragraph` printed, exit 1.
  - `fix_skips_changed_files`: unit test of the write step: when the disk text differs from `source_text`, nothing is written.
  - `fix_never_edits_outside_the_source_dir`: unit test: a diagnostic with an absolute `source` and a safe fix → not applied, no file opened for writing.
- [ ] **Step 2: Run** the tests — Expected: fail.
- [ ] **Step 3: Implement**: per pass, group selected items with a safe fix by relative `source` present in `source_text`; apply each item's first safe fix; write `root/source_dir/source` when changed and disk text equals `source_text`; stop when a pass writes nothing or after 5 passes; print and exit on the last pass's items.
- [ ] **Step 4: Run** `cargo test -p lsdocs` and `nur ci` — Expected: pass.
- [ ] **Step 5: Commit** `feat: lsdocs lint --fix`; README (lsdocs): add `lint` to the command list; AGENTS.md table: `crates/cli` lists `lint`. Push; PR (tier 3).

### Task 7: User docs

**Files:**
- Modify: `lsdocs.github.io/docs/content/guide/getting-started.md` (after the rst-linter paragraph)

- [ ] **Step 1:** Add a paragraph: `lsdocs lint` lists lint findings and parser problems (not broken links or other build problems) at their own severity, `[PATHS...]` limits what it prints, `--fix` applies the safe fixes, `--format json`, and exit codes 1/0/2 with `--level`. It runs the build's steps up to rendering and writes nothing to the output folder.
- [ ] **Step 2:** Build the docs (`nur` task the repo uses, or `lsdocs build`) — Expected: no new warnings.
- [ ] **Step 3: Commit** `docs: lsdocs lint`; PR (tier 3, with Tasks 4-6).
