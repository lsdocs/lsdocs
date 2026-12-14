# Stages as Labeled Barriers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rename the protocol's stages to `draft`, `edit`, `layout`, `index`, `audit` and make each a project-wide barrier: a hook runs only after every hook of every earlier stage has finished on every document.

**Architecture:** The protocol crate's `Stage` enum and wire names change (version 1.0-rc.4); the SDK and its bindings follow. In the host, rule 1 of the ordering rules orders every cross-stage pair (not only related ones), and the scheduler gains a barrier node per pre-render stage boundary that gates that stage's document hooks until every document has finished the earlier stages. First-party plugins move their hooks per the design's migration table.

**Tech Stack:** Rust (serde, tokio), PyO3 / napi-rs / mlua bindings, nushell `nur` tasks, lsdocs for the hosted docs.

**Spec:** `docs/superpowers/specs/2026-12-14-stage-barriers-design.md` (lsdocs). Read it with this plan.

## Global Constraints

- Wire names, in this order (it is the `Ord` order): `draft`, `edit`, `layout`, `index`, `audit`. Rust variants `Draft`, `Edit`, `Layout`, `Index`, `Audit` (`#[serde(rename_all = "snake_case")]` stays).
- `index` and `audit` run after render, project scope only; `index` replaces `assemble`, `audit` runs after it.
- Protocol version: `1.0-rc.4` (`PROTOCOL_VERSION` in `lsdocs-protocol/crates/protocol/src/lib.rs`).
- A stage never limits what its hooks write. No new startup error checks writes by stage.
- Branch `claude/protocol-plugins-perspective-7tu1mf` in every repo (recreate from `origin/main` where it was merged and deleted). Commit and push after each task: `git -c push.negotiate=true push -q origin <branch>`.
- Never commit a `Cargo.lock` changed by local path patches (`.cargo/config.toml` links), nor `.cargo/config.toml`. Bump git pins only after the dependency's PR merges.
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` and `Claude-Session: https://claude.ai/code/session_018SeWvAzMVQYg82KWxZdq4y`. No model identifiers in code or commits.
- Merge order: protocol → SDK → plugins → lsdocs → lsdocs.github.io.

## Review Focus

1. **A stage with no document hooks, or a build with no documents**: barriers must fire, not hang (Task 4).
2. **Documents generated mid-build** (by a `draft` project hook): counted in the `edit` barrier, so no `edit` document hook runs before they finish `draft` (Task 4).
3. **A plugin still sending an old stage name** (`"structure"`): `initialize` fails with an error naming the unknown value, no panic (Task 1 test in protocol; Task 3 host test).
4. **A hook error before a barrier**: the build stops with that error; nothing waits on the barrier forever (Task 4).
5. **Cached documents** (`run_cached`): documents served from the cache still count off every barrier (Task 4).

---

## Phase 1: Protocol (lsdocs-protocol)

### Task 1: Stage enum, version, spec

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`Stage`, `PROTOCOL_VERSION`, tests near line 1523 and 1706)
- Modify: `tools/gen/src/examples.rs` (example hooks)
- Regenerate: `schema/protocol/*.json`, `fixtures/protocol/*` via `nur gen`
- Modify: `spec/wire.md` (status line, version mentions, "Stages", "Ordering rules", generated-document guidance, examples), `spec/proposals/collections.md` ("Open" → answered)

**Interfaces:**
- Produces: `pub enum Stage { Draft, Edit, Layout, Index, Audit }` with doc comments taken from the design's stage table; `PROTOCOL_VERSION = "1.0-rc.4"`.

- [ ] **Step 1: Write the failing tests** in `crates/protocol/src/lib.rs` tests:

```rust
#[test]
fn stage_wire_names_and_order() {
    use Stage::*;
    let names: Vec<String> = [Draft, Edit, Layout, Index, Audit]
        .iter().map(|s| serde_json::to_value(s).unwrap().as_str().unwrap().to_owned()).collect();
    assert_eq!(names, ["draft", "edit", "layout", "index", "audit"]);
    assert!(Draft < Edit && Edit < Layout && Layout < Index && Index < Audit);
}

#[test]
fn old_stage_name_is_rejected() {
    let err = serde_json::from_value::<Stage>(serde_json::json!("structure")).unwrap_err();
    assert!(err.to_string().contains("structure"));
}
```

Update the version assert to `"1.0-rc.4"`.

- [ ] **Step 2: Run** `cargo test -p lsdocs-protocol` — expect the new tests and the version assert to FAIL.
- [ ] **Step 3: Implement** the enum and version; update every `Stage::` use in the crate and `tools/gen/src/examples.rs` (structure→Draft, resolve→Edit, decorate→Layout, assemble→Index).
- [ ] **Step 4: Run** `nur gen`, then `cargo test --workspace --all-features` and `nur test fixtures` — expect PASS; `git diff --stat schema fixtures` shows the stage enum and version changes.
- [ ] **Step 5: Spec.** In `spec/wire.md`: replace the stage table with the design's; add the promise sentence verbatim from the design ("A hook of a stage runs only after every hook of every earlier stage has finished, on every document. A stage's name says what work belongs in it; it does not limit what a hook may write."); rule 1 orders every pair in different stages; "Unrelated hooks of one stage are not ordered"; the `before`/`after` error example becomes "a `layout` hook `before` a `draft` hook"; `assemble` → `index` throughout, with the one-line definition of `index`; add `audit`; add the generated-documents guidance; bump every `1.0-rc.3` mention (keep the history sentence about what rc.3 replaced and add one for rc.4). In `spec/proposals/collections.md`, move "What each stage promises" to the answered list, pointing to the design doc.
- [ ] **Step 6: Run** `grep -rnE '\b(structure|resolve|decorate|assemble)\b' spec/wire.md` — expect only uses as plain English, not stage names.
- [ ] **Step 7: Commit and push** (`feat(protocol)!: stages as labeled barriers (1.0-rc.4)`), open the PR when the user asks.

---

## Phase 2: SDK (lsdocs-plugin-sdk)

### Task 2: SDK and bindings

**Files:**
- Modify: `crates/plugin-sdk/src/hooks.rs`, `crates/plugin-sdk/src/lib.rs` (docs, doctests, tests)
- Modify: `crates/plugin-sdk-bindings/src/lib.rs` (tests at ~866–997)
- Modify: `bindings/python/python/lsdocs_plugin/__init__.py` (`Stage` constants at ~109), `bindings/python/tests/*.py`, `bindings/python/examples/transform_toc.py`, `bindings/python/README.md`
- Modify: `bindings/node/index.js`, `bindings/node/index.d.ts`, `bindings/node/test/*.js`, `bindings/node/test/types.test-d.ts`, `bindings/node/examples/transform-toc.js`, `bindings/node/README.md`
- Modify: `bindings/lua/src/lib.rs`, `bindings/lua/spec/plugin_spec.lua`, `bindings/lua/examples/transform_toc.lua`, `bindings/lua/README.md`

**Interfaces:**
- Consumes: `lsdocs_protocol::Stage` (Task 1), pinned through a local link until Task 1 merges.
- Produces: Python `Stage.DRAFT/EDIT/LAYOUT/INDEX/AUDIT`; Node `Stage.Draft/Edit/Layout/Index/Audit` (match the existing casing convention in `index.js`); Lua strings `"draft"` … `"audit"`.

- [ ] **Step 1: Update tests first**: every binding test and the bindings crate tests use the new names; add one test per binding that an old name (`"structure"`) is refused with an error naming it.
- [ ] **Step 2: Run** `cargo test --workspace` and `nur test python`, `nur test node`, `nur test lua` — expect FAIL on the new names.
- [ ] **Step 3: Implement** the renames in SDK sources, binding constants, type definitions, examples and READMEs (transform-toc examples: `layout`).
- [ ] **Step 4: Run** the same commands plus `cargo clippy --workspace --all-targets -- -D warnings` — expect PASS. The binding end-to-end tests need an lsdocs binary built from this branch (`LSDOCS_BIN`); run them after Task 4 if not available, and note it.
- [ ] **Step 5: Commit and push** (`feat!: stage names draft, edit, layout, index, audit`).

---

## Phase 3: Host (lsdocs)

The CLI crate cannot compile until the plugins are ported (Phase 4); test `lsdocs-runtime` and `lsdocs-host` here, the CLI in Task 8.

### Task 3: Ordering rules

**Files:**
- Modify: `crates/runtime/src/graph.rs` (rule 1 at ~397, `stage_name` at ~204, project-only check at ~341, post-render check at ~497, errors at ~91/114, tests)
- Modify: `crates/runtime/src/collections.rs` (~150: the `pages` / `files` rules use "post-render stage" = `Index | Audit`)

**Interfaces:**
- Produces: `fn post_render(s: Stage) -> bool` (`Index | Audit`) in `graph.rs`, used by graph, collections and schedule.
- Error text: `"hook {hook} runs in the {stage} stage, so its scope must be project"` for `index` and `audit`.

- [ ] **Step 1: Write failing tests** in `graph.rs`:
  - `stage_orders_unrelated_hooks`: two document hooks sharing no data, `layout` in plugin "a" (config first) and `draft` in plugin "b"; assert `precedes(draft, layout)`.
  - `audit_after_index`: project hooks `audit` then `index` in config order; assert index precedes audit.
  - `audit_must_be_project_scope`: a document hook in `audit` → that error.
  - Update existing tests to the new names (`stage_orders_related_hooks` keeps passing).
- [ ] **Step 2: Run** `cargo test -p lsdocs-runtime` — expect the new tests to FAIL.
- [ ] **Step 3: Implement**: rule 1 adds an edge for every pair with different stages (drop the `related` condition); `post_render` replaces `== Stage::Assemble` checks; `stage_name` maps the new variants.
- [ ] **Step 4: Run** `cargo test -p lsdocs-runtime` and clippy — expect PASS.
- [ ] **Step 5: Commit and push** (`feat(runtime)!: stage order applies to every hook`).

### Task 4: Barriers in the scheduler

**Files:**
- Modify: `crates/host/src/schedule.rs` (`NodeKind` at ~166, `Run::new`, `template`, `advance`, `add_generated`, `run_assemble` at ~122 → runs `index` then `audit`), `crates/host/src/lib.rs` (pipeline module docs at ~15, `run_pipeline`)
- Test: `crates/host/src/schedule.rs` tests (use the existing `Trace` plugin helper and `start` / `run` / `run_cached`)

**Interfaces:**
- Produces: `NodeKind::Barrier(Stage)` for `Edit` and `Layout` (only when that stage has document hooks). Its latch: every document done with every document hook of earlier stages; preds: every project hook of earlier stages. Gates: every document hook of that stage. Generated documents join the latches of the barriers they can still reach, as for other nodes.
- Project hooks need no barrier node: with Task 3's edges, every earlier-stage hook already precedes them.

- [ ] **Step 1: Write failing tests**:
  - `barrier_waits_for_every_document`: plugin "slow" has a `draft` document hook that sleeps on `a.md`; plugin "late" has an unrelated `edit` document hook that records order; assert the `edit` hook on `b.md` starts after the `draft` hook on `a.md` ends.
  - `generated_document_counted_in_barrier`: a `draft` project hook generates `gen.md`, a `draft` document hook runs on it; an `edit` document hook on `index.md` must start after that.
  - `layout_sees_page_generated_in_edit`: an `edit` project hook generates a page; a `layout` document hook sees it.
  - `empty_stage_does_not_hang` (Review Focus 1): only `layout` hooks, and a separate run with zero documents; both finish.
  - `error_before_barrier_stops_build` (Review Focus 4): a `draft` hook errors; the run returns that error.
  - `cached_documents_count_off_barriers` (Review Focus 5): second `run_cached` with all documents cached plus one changed; finishes, order holds.
  - `audit_runs_after_index`: post-render project hooks traced.
- [ ] **Step 2: Run** `cargo test -p lsdocs-host` — expect the barrier tests to FAIL (and old-name compile errors fixed first).
- [ ] **Step 3: Implement** the barrier node per Interfaces and the `index` → `audit` post-render run; update `lib.rs` docs to name the stages.
- [ ] **Step 4: Run** `cargo test -p lsdocs-runtime -p lsdocs-host` and clippy — expect PASS.
- [ ] **Step 5: Add Review Focus 3 host test**: a plugin manifest declaring `"stage": "structure"` fails `initialize` with an error naming `structure` (in the host's plugin start tests). Run, expect PASS.
- [ ] **Step 6: Commit and push** (`feat(host)!: stages are barriers`).

---

## Phase 4: First-party plugins

Each plugin task: link the protocol and SDK branches locally, rename per the design's migration table, run the repo's tests and clippy, commit and push. Old names (`Stage::Structure`, `Resolve`, `Decorate`, `Assemble`) must not remain: `grep -rnE 'Stage::(Structure|Resolve|Decorate|Assemble)' crates` returns nothing.

### Task 5: Renames without behavior change

**Files:** `lsdocs-transform-links` (all hooks → `Edit`), `lsdocs-ext-ref` (`crates/ext-ref/src/lib.rs`: `objects`, `titles`, `targets`, `roles` → `Edit`; `files` → `Index`; `crates/ext-links/src/lib.rs` → `Edit`), `lsdocs-transform-nav`, `lsdocs-transform-toc`, `lsdocs-transform-highlight` (→ `Layout`), `lsdocs-render-html` (`files` → `Index`). Docs and READMEs naming stages in each.

- [ ] **Step 1:** Rename; update tests that name stages.
- [ ] **Step 2: Run** `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` in each repo — expect PASS.
- [ ] **Step 3: Commit and push** each repo (`feat!: new stage names`).

### Task 6: Placeholder expanders move to `draft` (apidoc, extras)

**Files:** `lsdocs-apidoc` (`collect`, `generate`, `apply` → `Draft`; any `resolve`-stage indexing hook → `Edit`), `lsdocs-extras` (`expand` → `Draft`). Language plugins (`lsdocs-apidoc-python`, `-typescript`, `-rust`, `-clang`) have no own stage uses: run their tests against the linked apidoc only.

- [ ] **Step 1: Write failing tests**:
  - extras: `button_refs_resolve_after_expand` — build a document with a button ref through `testing::run` with transform-links in `edit`; the expanded button's reference becomes a link.
  - apidoc: `expanded_docstring_refs_resolve` — a docstring cross-reference inside expanded content becomes a link.
  - apidoc (lsdocs-apidoc#21 check): `indexes_directives_in_other_plugins_pages` — a second plugin generates a page in `draft` with an object directive; apidoc's index has it. If it passes, note "closes #21" for the PR; if not, leave #21 open and note why.
- [ ] **Step 2: Run** — expect FAIL until stages move (or the #21 test documents current behavior).
- [ ] **Step 3: Implement** the stage moves.
- [ ] **Step 4: Run** tests and clippy in apidoc, extras and the four language plugins — expect PASS.
- [ ] **Step 5: Commit and push** each repo.

### Task 7: sphinx-addons

**Files:** `lsdocs-sphinx-addons/crates/sphinx-addons/src/lib.rs` (`apply`, `collect`, `titles`, `site` → `Edit`; the comment at ~213 about ordering), `src/tests.rs`.

- [ ] **Step 1: Write the failing test** `index_page_comes_after_draft_generated_pages` (lsdocs-sphinx-addons#27): a second plugin's `draft` project hook generates `api.md`; in `pages` (or the generated order the test harness exposes), `genindex.md` comes after `api.md`, and `api.md`'s index entries are in the index page.
- [ ] **Step 2: Run** — expect FAIL before the rename compiles / passes after.
- [ ] **Step 3: Implement** the rename.
- [ ] **Step 4: Run** tests and clippy — expect PASS.
- [ ] **Step 5: Commit and push**; the PR says "Closes #27".

---

## Phase 5: lsdocs CLI and docs

### Task 8: CLI, sample site, README

**Files:** `crates/cli` (`--graph` and `shapes` output labels, tests in `crates/cli/tests/*.rs`, snapshots), `README.md`, `ROADMAP.md` if it names stages, `crates/host/src/lib.rs` docs (done in Task 4).

- [ ] **Step 1:** With every plugin linked locally, run `cargo test --workspace --no-fail-fast`. Expected failures: stage labels in `--graph` / `shapes` output and snapshots.
- [ ] **Step 2:** Update expectations to the new names; review every snapshot diff by reading it — only stage labels and hook order consistent with barriers may change. Anything else is a bug to fix, not to accept.
- [ ] **Step 3: Run** `cargo test --workspace --no-fail-fast` and clippy — expect PASS. Then `git checkout -- Cargo.lock`.
- [ ] **Step 4: Commit and push** (`feat!: stages as labeled barriers`).

### Task 9: Hosted docs (lsdocs.github.io)

**Files:** `docs/content/reference/protocol.md`, `authoring/index.md`, `authoring/rust.md`, `authoring/python.md`, `authoring/node.md`, `authoring/other-languages.md`, `guide/configuration.md`, `plugins/index.md` (paths under the repo's docs content dir).

- [ ] **Step 1:** Replace stage names everywhere; in `authoring/index.md` explain the promise (completion only, names are a convention) with one example hook per stage (`draft`: apidoc's pages; `edit`: transform-links; `layout`: transform-nav; `index`: a sitemap; `audit`: a stats check).
- [ ] **Step 2: Run** the site build with an lsdocs binary from this branch (`LSDOCS_BIN=... nur ci`) — expect a clean build, no warnings.
- [ ] **Step 3: Run** `grep -rnE '\b(structure|decorate|assemble)\b' docs/content` — only plain-English uses remain.
- [ ] **Step 4: Commit and push.**

---

## After merge

- Bump `Cargo.lock` pins in dependency order as each PR merges (serde_json and other lock-only advisories included, as last time).
- Close lsdocs-sphinx-addons#27 (via the PR) and, if Task 6's test passed, lsdocs-apidoc#21.
