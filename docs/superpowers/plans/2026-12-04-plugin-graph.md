# Declared hooks and the build graph: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the flag-style transform capabilities with declared hooks
(scope, stage, reads, writes, before/after) and explicit definitions, and
have the runtime schedule a build from the graph those declarations make.

**Architecture:** `lsdocs-protocol` gets the declaration and request
types (protocol `1.0-rc.2`). `lsdocs-plugin-sdk` is rewritten around hooks
(typed results, typed export handles) and keeps its current API in a
deprecated `legacy` module, so the first-party plugin repositories keep
building until each is ported; then `legacy` is removed. `lsdocs` gets a pure graph builder
and a definitions resolver in `lsdocs-runtime`, and a scheduler in
`lsdocs-host` that replaces the per-plugin transform loop and
`render/transform/all`.

**Tech Stack:** Rust (serde, schemars, tokio), msgpack-rpc, pyo3, napi-rs,
mlua; nushell `nur` tasks.

**Spec:** `lsdocs-protocol/spec/proposals/plugin-graph.md` (read it
first; this plan argues from it).

## Global Constraints

- Protocol version: `PROTOCOL_VERSION = "1.0-rc.2"`.
- Wire rules: maps keyed by field name, `snake_case`, optional fields
  omitted, unknown fields ignored, no msgpack `ext` types.
- `schema/` and `fixtures/` are generated (`nur gen`); never hand-edit.
- Comments and docs: ASCII only. Commits: Conventional Commits.
- No `unwrap`/`expect`/`panic!` outside tests; `missing_docs` is on.
- `nur ci` passes in each repository before its last commit.
- Branches: `feat/hook-graph` in lsdocs-protocol and lsdocs,
  `feat/hook-api` in lsdocs-plugin-sdk, `refactor/declare-hooks` in each
  plugin repository (Phase 5), `refactor/remove-legacy-api` for Phase 6.
  Never commit to `main`.
- Commit titles and PR titles: Conventional Commits, `!` for breaking
  changes. PRs: one per repository per phase, e.g.
  `feat(protocol)!: declare hooks and build the plugin graph`,
  `feat(sdk)!: hook API with typed results and exports`,
  `feat(host)!: schedule builds from the hook graph`,
  `refactor: declare hooks`, `refactor(sdk)!: remove the legacy API`.
- Cross-repository work: `nur link ../<repo>` while developing (untracked
  `[patch]`); before committing a dependent repo, push the dependency
  and `nur bump <crate>` so `Cargo.lock` points at the pushed revision.
- Until Phase 5 ports it, every first-party plugin repository
  (transform-*, sphinx-addons, ext-ref, render-html, apidoc-*, extras,
  markdown, rst) must keep compiling, unchanged, against the new SDK.
- Output must not depend on timing: results and diagnostics are gathered
  in graph order, then source order.

## Review Focus

1. **Zero documents.** A project with no parsed documents still runs
   every project hook once (exports are empty maps) and does not wait
   forever on a barrier. Test: Task 13 `empty_project_runs_project_hooks`.
2. **A failing hook mid-graph.** A hook request that errors stops the
   build with that error; document tasks waiting on a barrier are
   dropped, not left hanging. Test: Task 13 `failing_hook_stops_build`.
3. **Two instances of one plugin** (two `[[plugins]]` entries with the
   same builtin). `before = ["toc/*"]` matches both; their adapted
   `.collected` exports do not collide. Tests: Task 10
   `reference_matches_every_instance`, Task 7
   `legacy_exports_are_named_by_config_name`.
4. **A node filter met only after an earlier hook.** A hook reading
   `node:custom:x` must be sent a document that an earlier hook on that
   document added `custom:x` to. Test: Task 13
   `filter_sees_earlier_hooks_changes`.
5. **Generated documents.** Documents a project hook generates go
   through the document hooks after it, not the ones before, and their
   exports reach later readers. Test: Task 13
   `generated_documents_flow_downstream`.

---

## Phase 1: lsdocs-protocol

Branch `feat/hook-graph` (it already holds the proposal).

### Task 1: Declaration types

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`Capabilities` at ~271,
  `Syntax`/`DirectiveSyntax`/`RoleSyntax` at ~309-470,
  `TransformCapability`/`RenderCapability` at ~481-510)
- Test: `crates/protocol/src/lib.rs` (`mod tests`)

**Interfaces:**
- Produces (all `Serialize, Deserialize, JsonSchema, Clone, Debug,
  PartialEq`):
  - `pub struct Empty {}` (encodes as `{}`)
  - `pub enum Data { Node(String), Metadata(String), Export(String), Documents(Empty), Any(Empty) }`,
    `#[serde(rename_all = "snake_case")]`, externally tagged (one-key map).
  - `impl Data { pub fn is_valid_export_name(name: &str) -> bool }`
    (non-empty; ASCII letters, digits, `-`, `_`, `.`).
  - `pub enum Scope { Document, Project }`, `pub enum Stage { Structure, Resolve, Decorate, Assemble }`
    (`snake_case` strings; `Stage` derives `Ord` in that order).
  - `pub struct HookDecl { pub id: String, pub scope: Scope, pub stage: Stage, pub reads: Option<Vec<Data>>, pub writes: Option<Vec<Data>>, pub before: Vec<String>, pub after: Vec<String> }`
    (`before`/`after` default empty, omitted when empty).
  - `impl HookDecl { pub fn reads(&self) -> Vec<Data>; pub fn writes(&self) -> Vec<Data>; pub fn node_filter(&self) -> Vec<&str> }`
    (`reads()`/`writes()` give `[Any]` when `None`; `node_filter` lists
    the `Node` items of `reads`).
  - `pub struct NodeDefinition { pub name: String, #[serde(rename = "override")] pub is_override: bool }`
  - `DirectiveSyntax` and `RoleSyntax` gain `#[serde(rename = "override", default, skip_serializing_if = "is_false")] pub is_override: bool`.
  - `pub struct Defines { pub nodes: Vec<NodeDefinition>, pub directives: Vec<DirectiveSyntax>, pub roles: Vec<RoleSyntax> }`
  - `Capabilities`: add `pub hooks: Vec<HookDecl>`, `pub defines: Defines`;
    remove `transform` and `syntax`; `RenderCapability` loses `all`.
    `TransformCapability` is deleted.
  - `Syntax` stays (it is still `ParseParams::syntax`); delete
    `Syntax::merge` (the runtime resolves definitions, Task 11).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn data_items_are_one_key_maps() {
    let items = vec![
        Data::Node("section".into()),
        Data::Metadata("toc".into()),
        Data::Export("py-objects".into()),
        Data::Documents(Empty {}),
        Data::Any(Empty {}),
    ];
    assert_eq!(
        serde_json::to_value(&items).unwrap(),
        serde_json::json!([
            {"node": "section"}, {"metadata": "toc"}, {"export": "py-objects"},
            {"documents": {}}, {"any": {}}
        ])
    );
}

#[test]
fn hook_decl_defaults_to_any() {
    let h: HookDecl = serde_json::from_value(serde_json::json!(
        {"id": "x", "scope": "document", "stage": "resolve"})).unwrap();
    assert_eq!(h.reads(), vec![Data::Any(Empty {})]);
    assert_eq!(h.writes(), vec![Data::Any(Empty {})]);
    assert!(h.node_filter().is_empty());
}

#[test]
fn unknown_scope_is_a_decode_error() {
    let r: Result<HookDecl, _> = serde_json::from_value(serde_json::json!(
        {"id": "x", "scope": "workspace", "stage": "resolve"}));
    assert!(r.is_err());
}

#[test]
fn stages_are_ordered() {
    assert!(Stage::Structure < Stage::Resolve && Stage::Resolve < Stage::Decorate
        && Stage::Decorate < Stage::Assemble);
}

#[test]
fn override_is_spelled_override_on_the_wire() {
    let d = NodeDefinition { name: "custom:admonition".into(), is_override: true };
    assert_eq!(serde_json::to_value(&d).unwrap(),
        serde_json::json!({"name": "custom:admonition", "override": true}));
}

#[test]
fn export_names() {
    assert!(Data::is_valid_export_name("toc.collected"));
    assert!(Data::is_valid_export_name("py-objects_2"));
    assert!(!Data::is_valid_export_name(""));
    assert!(!Data::is_valid_export_name("a b"));
    assert!(!Data::is_valid_export_name("caf\u{e9}"));
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p lsdocs-protocol`
Expected: FAIL to compile (`Data`, `HookDecl`, ... not found).

- [ ] **Step 3: Implement the types above in `crates/protocol/src/lib.rs`**

Fix the crate's existing tests that build `Capabilities { transform, syntax, .. }`.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p lsdocs-protocol`
Expected: PASS (the generator's staleness test in `tools/gen` may fail until Task 2).

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(protocol)!: declare hooks and definitions in capabilities"
```

### Task 2: Hook requests, version and generated files

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`mod request` at ~72, param/result
  structs at ~627-800, `PROTOCOL_VERSION` at 39)
- Modify: `tools/gen/src/lib.rs`, `tools/gen/src/examples.rs`
- Regenerate: `schema/`, `fixtures/` (`nur gen`)

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `request::HookDocument` (`"hook/document"`): `HookDocumentParams { pub hook: String, pub document: Document }` ->
    `HookDocumentResult { pub document: Option<Document>, pub metadata: Option<Map<String, Value>>, pub exports: Map<String, Value>, pub diagnostics: Vec<Diagnostic>, pub dependencies: Vec<String> }`
    (all but `document`/`metadata` default empty and omitted when empty;
    in `metadata`, a `null` value removes the key).
  - `request::HookProject` (`"hook/project"`): `HookProjectParams { pub hook: String }` ->
    `HookProjectResult { pub exports: Map<String, Value>, pub documents: Vec<Document>, pub files: Vec<OutputFile>, pub diagnostics: Vec<Diagnostic>, pub dependencies: Vec<String> }`.
  - `request::Export` (`"export"`): `ExportParams { pub name: String, pub value: Value }` -> `()`.
  - Removed from `mod request`: `ParseTransformEach`, `ParseTransformAll`,
    `RenderTransformEach`, `RenderTransformAll`. Their params/result
    structs stay in the crate, each doc comment starting "Not on the wire
    since 1.0-rc.2; kept for the SDK's legacy traits." They are no
    longer generated into `schema/` or `fixtures/`.
  - `PROTOCOL_VERSION = "1.0-rc.2"`.

- [ ] **Step 1: Write the failing tests**

In `crates/protocol/src/lib.rs` tests:

```rust
#[test]
fn hook_methods() {
    assert_eq!(<request::HookDocument as Request>::METHOD, "hook/document");
    assert_eq!(<request::HookProject as Request>::METHOD, "hook/project");
    assert_eq!(<request::Export as Request>::METHOD, "export");
}

#[test]
fn empty_hook_document_result_is_an_empty_map() {
    assert_eq!(serde_json::to_value(HookDocumentResult::default()).unwrap(),
        serde_json::json!({}));
}

#[test]
fn version_is_rc2() { assert_eq!(PROTOCOL_VERSION, "1.0-rc.2"); }
```

In `tools/gen/src/lib.rs` tests, `method_stems` gains
`assert_eq!(stem("hook/document"), "hook.document");`, and a new test:

```rust
#[test]
fn old_transform_methods_are_not_generated() {
    let paths: Vec<String> = outputs().unwrap().into_iter().map(|o| o.path).collect();
    assert!(paths.iter().any(|p| p == "schema/protocol/hook.document.params.json"));
    assert!(paths.iter().all(|p| !p.contains("transform")));
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test --workspace`
Expected: FAIL (missing request types; transform fixtures still generated).

- [ ] **Step 3: Implement the requests, bump the version, and update the generator**

In `tools/gen/src/examples.rs`, the `initialize.result` example declares
two hooks (a document hook `toc` in `decorate` reading
`node:section`,`node:heading` and writing `metadata:toc`; a project hook
`index` in `structure` writing `documents`) and one `defines.roles`
entry `py:*`. Add an example per new request.

- [ ] **Step 4: Regenerate and run everything**

Run: `nur gen; cargo test --workspace; nur test fixtures`
Expected: PASS; `git status` shows the four `*.transform.*` schema and
fixture pairs deleted and `hook.*`/`export.*` added.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(protocol)!: hook/document, hook/project and export requests (1.0-rc.2)"
```

### Task 3: `overrides` in `lsdocs.toml`

**Files:**
- Modify: `crates/config/src/lib.rs` (`PluginEntry` ~97, `Plugin` ~171,
  validation)
- Regenerate: `schema/config/lsdocs.toml.json`

**Interfaces:**
- Produces: `pub enum DefinitionRef { Node(String), Directive(String), Role(String) }`
  (TOML: `{ node = "custom:x" }`, `{ directive = "note" }`, `{ role = "ref" }`);
  `PluginEntry.overrides: Option<Vec<DefinitionRef>>`; `Plugin.overrides: Vec<DefinitionRef>`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn plugin_overrides_parse() {
    let c = Config::from_toml(r#"
        [[plugins]]
        name = "a"
        builtin = "x"
        overrides = [{ directive = "note" }, { node = "custom:admonition" }]
    "#).unwrap();
    assert_eq!(c.plugins[0].overrides, vec![
        DefinitionRef::Directive("note".into()),
        DefinitionRef::Node("custom:admonition".into())]);
}

#[test]
fn an_override_names_exactly_one_thing() {
    let e = Config::from_toml(r#"
        [[plugins]]
        name = "a"
        builtin = "x"
        overrides = [{ directive = "note", role = "ref" }]
    "#).unwrap_err();
    assert!(e.to_string().contains("overrides"));
}
```

(Use the crate's existing constructor and error type if `from_toml`'s
signature differs; keep the assertions.)

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p lsdocs-config`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `DefinitionRef` and the field**

- [ ] **Step 4: Regenerate and test**

Run: `nur gen; cargo test --workspace`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(config): let a plugin entry mark definitions as overrides"
```

### Task 4: The wire spec

**Files:**
- Modify: `spec/wire.md` (Methods table, Capabilities, Lifecycle step 3,
  Syntax extensions' "first plugin wins", Caching, example session's
  version), `spec/proposals/plugin-graph.md` (Status line),
  `README.md` (TODO: same-document concurrency of non-node-writing hooks)

- [ ] **Step 1: Rewrite those sections from the proposal's "Design"**

The proposal's Data, Hooks, Stages, Ordering rules, Running the graph,
Requests, Definitions and overrides, Undeclared and Caching sections move
into `wire.md`; the proposal keeps Why, approaches and Migration, with
"Status: implemented in protocol 1.0-rc.2".

- [ ] **Step 2: Check**

Run: `grep -nE "transform/(each|all)|first plugin in config order wins" spec/wire.md; grep -nP '[^\x00-\x7F]' spec/wire.md; nur ci`
Expected: no matches; `nur ci` passes.

- [ ] **Step 3: Commit and push**

```bash
git commit -am "docs(spec): describe hooks, stages and the build graph" && git push -u origin feat/hook-graph
```

---

## Phase 2: lsdocs-plugin-sdk

Branch `feat/hook-api`. Develop against `nur link ../lsdocs-protocol`;
before the phase's last commit, `nur unlink` and `nur bump lsdocs-protocol`.

### Task 5: Node kinds

**Files:**
- Create: `crates/plugin-sdk/src/hooks.rs`
- Modify: `crates/plugin-sdk/src/lib.rs` (`pub mod hooks;`, re-export `Kind`)

**Interfaces:**
- Produces: `pub enum Kind { ... }`, one variant per core node kind in
  `schema/doctree/document.json`, with `pub fn name(self) -> &'static str`
  (the `"type"` string) and `pub const ALL: &'static [Kind]`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn kinds_match_the_doctree_schema() {
    // LSDOCS_FIXTURES points at lsdocs-protocol's fixtures/; the schema is beside it.
    let dir = std::path::PathBuf::from(std::env::var("LSDOCS_FIXTURES").unwrap());
    let schema: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        dir.join("../schema/doctree/document.json")).unwrap()).unwrap();
    let mut from_schema = node_type_names(&schema); // each "type" const in the node oneOf
    from_schema.sort();
    let mut ours: Vec<&str> = Kind::ALL.iter().map(|k| k.name()).collect();
    ours.sort();
    assert_eq!(ours, from_schema);
}
```

- [ ] **Step 2: Run to see it fail**

Run: `nur test` (it sets `LSDOCS_FIXTURES`)
Expected: FAIL to compile.

- [ ] **Step 3: Implement `Kind`**

- [ ] **Step 4: Run**

Run: `nur test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(sdk): typed node kinds"
```

### Task 6: Hook builder, typed results and typed exports

**Files:**
- Modify: `crates/plugin-sdk/src/hooks.rs`, `crates/plugin-sdk/src/lib.rs`
  (`Plugin` ~350, `capabilities_for` ~516, router in `serve_on` ~1094,
  `Context` ~686, `testing` ~876)

**Interfaces:**
- Consumes: Task 5; protocol `HookDecl`, `Data`, `HookDocument*`,
  `HookProject*`, `ExportParams`, `Defines`.
- Produces:
  - Export handles (const-constructible; names checked at `setup()`):
    `pub struct PerDocument<T>`, `pub struct Whole<T>`;
    `PerDocument::<T>::new(name: &'static str)`, `Whole::<T>::new(name)`.
    `T: Serialize + DeserializeOwned + Send + Sync + 'static`.
  - Builder with a typestate saying what the handler may change:
    `pub struct Hook<S>`; states `Inspect`, `Rewrite`, `Project`.
    - `Hook::document(id: &str, stage: Stage) -> Hook<Inspect>`;
      `Hook::project(id, stage) -> Hook<Project>`.
    - On every state: `reads_nodes(impl IntoIterator<Item = Kind>)`,
      `reads_custom(&[&str])`, `reads_metadata(&[&str])`,
      `reads_export(&PerDocument<T> | &Whole<T>)` (trait `ExportHandle`),
      `reads_any()`, `writes_metadata(&[&str])`, `before(&str)`, `after(&str)`.
    - `Hook<Inspect>`: `writes_nodes(..)`, `writes_custom(..)`,
      `writes_any()` -> `Hook<Rewrite>`; `writes_export(&PerDocument<T>)`.
    - `Hook<Project>`: `writes_export(&Whole<T>)`, `writes_documents()`.
    - A hook that calls no `reads_*` declares `reads: None` (any); same
      for writes, except that `Hook<Inspect>` with no write calls declares
      `writes: Some(vec![])`. `fn decl(&self) -> HookDecl`.
  - Handler traits (implemented by structs, like `Parser` today):
    - `pub trait InspectDocument: Send + Sync + 'static { fn run(&self, doc: &Document, out: &mut DocumentOutput, ctx: &Context) -> impl Future<Output = PluginResult<()>> + Send; }`
    - `pub trait RewriteDocument` - same, with `doc: &mut Document`.
    - `pub trait RunProject` - `fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> ...`.
  - `DocumentOutput`: `set_metadata(&mut self, key: &str, value: impl Serialize) -> PluginResult<()>`,
    `remove_metadata(&mut self, key: &str)`, `export<T>(&mut self, handle: &PerDocument<T>, value: T) -> PluginResult<()>`,
    `diagnostic(Diagnostic)`, `depends_on(impl Into<String>)`. A key or
    export not declared in `writes` is an error naming it (cheap, and
    catches typos; it is not a check of the document itself).
    For `Rewrite` hooks, metadata changes go on the document and
    `set_metadata` is not offered (it lives on an `InspectOutput`-only
    impl), so one handler cannot return both shapes.
  - `ProjectOutput`: `export<T>(&Whole<T>, T)`, `document(Document)`,
    `file(OutputFile)`, `diagnostic`, `depends_on`.
  - `Context::read<T>(&self, handle: &PerDocument<T>) -> PluginResult<Arc<BTreeMap<String, T>>>`,
    `Context::read<T>(&self, handle: &Whole<T>) -> PluginResult<Arc<T>>`
    (one generic method over `ExportHandle`); decodes the delivered value
    once per handle type and caches it; reading an export the hook did
    not declare in `reads` is an error.
  - `Plugin::hook<S, H: Handler<S>>(self, hook: Hook<S>, handler: H) -> Self`
    where `Handler<Inspect>` is implemented for `InspectDocument`,
    `Handler<Rewrite>` for `RewriteDocument`, `Handler<Project>` for `RunProject`.
  - `Plugin::defines(self, impl Fn(&Setup) -> Defines + Send + Sync + 'static) -> Self`.
  - Duplicate hook ids, or an invalid export name or metadata key, make
    `setup()` fail with a message naming it.
  - In-process entry points for the runtime:
    `Plugin::hook_document(&self, HookDocumentParams, &Context) -> PluginResult<HookDocumentResult>`,
    `Plugin::hook_project(&self, HookProjectParams, &Context) -> PluginResult<HookProjectResult>`,
    `Plugin::export(&self, ExportParams, &Context) -> PluginResult<()>`.
    An `Inspect` hook answers with `metadata` and `exports`, never
    `document`; a `Rewrite` hook answers with `document`.
  - Router: `hook/document`, `hook/project`, `export`.
  - `testing::run_hooks(plugin: &Plugin, documents: Vec<Document>) -> PluginResult<Vec<Document>>`:
    runs one plugin's hooks alone, in declaration order, delivering its
    own exports to itself.

- [ ] **Step 1: Write the failing tests** (in `lib.rs` tests)

- `builder_declares_what_it_was_told`: the spec's three nav hooks built
  with the builder give exactly these `HookDecl`s (assert the full
  `Vec<HookDecl>`): `entries` reads `[node section, metadata title]`,
  writes `[export nav-entries]`; `tree` reads `[export nav-entries]`,
  writes `[export nav-tree]`; `apply` reads `[export nav-tree]`, writes
  `[metadata nav]`.
- `inspect_hook_answers_with_metadata`: an `InspectDocument` setting
  `toc` -> result has `metadata == {"toc": ...}` and `document == None`.
- `rewrite_hook_answers_with_document`.
- `undeclared_metadata_key_is_an_error`: setting `"tocc"` when `"toc"` is
  declared -> `Err` containing `"tocc"`.
- `typed_exports_round_trip`: `PerDocument<u32>` written by doc hooks,
  read in a project hook through `testing::run_hooks` as
  `BTreeMap { "a.md": 1, "b.md": 2 }`; the project hook's `Whole<String>`
  read back by a later doc hook.
- `another_type_reads_the_same_export`: a second plugin reading
  `Whole::<serde_json::Value>::new("nav-tree")` gets the JSON form.
- `bad_names_fail_setup`: `Whole::<u8>::new("a b")` -> `setup()` `Err` containing `"a b"`.
- `duplicate_hook_ids_fail_setup`, `unknown_hook_id_is_an_error`.
- `hook_requests_over_the_wire`: like the existing wire test (~1395), a
  `hook/document` request through `serve_on` returns the hook's result.

These must also hold (compile-fail doc tests, `compile_fail`):
a `RewriteDocument` passed with a `Hook<Inspect>`, and
`DocumentOutput::export` given a `Whole<T>`.

- [ ] **Step 2: Run to see them fail**

Run: `cargo test -p lsdocs-plugin-sdk`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

Hooks are stored as boxed object-safe wrappers, as `DynParser` is.
Delivered export values live in a `Mutex<HashMap<String, Arc<Value>>>`
shared by one plugin's `Context`s; decoded values in a map keyed by
`(name, TypeId)`.

- [ ] **Step 4: Run**

Run: `cargo test -p lsdocs-plugin-sdk`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(sdk)!: hook builder with typed results and typed exports"
```

### Task 7: The `legacy` module

**Files:**
- Create: `crates/plugin-sdk/src/legacy.rs`
- Modify: `crates/plugin-sdk/src/lib.rs` (move `Transformer`, `OutputFiles`,
  the `transformer`/`output_files`/`syntax` builder methods and
  `testing::run_transform*` into `legacy`; re-export them at the crate
  root so existing `use lsdocs_plugin_sdk::Transformer` keeps compiling)

**Interfaces:**
- Consumes: Task 6.
- Produces: `lsdocs_plugin_sdk::legacy::{Transformer, OutputFiles}`, each
  `#[deprecated(note = "declare hooks instead; see the hooks module")]`;
  `Renderer::RENDERS_ALL` and `Renderer::render_all` deprecated in place.
  `Plugin::transformer`, `output_files`, `syntax` and the render-all path
  register hooks and definitions exactly per the spec's Migration table:
  - export name `format!("{}.collected", setup.config.name)`;
  - hook ids `read`, `conclude`, `apply`, `files`;
  - `read`/`apply` reads `[any, node(..) for each of nodes()]`, plus the
    export on `apply` when `READS`; `conclude` reads `[any, export]`; all
    write `[any]`; stage `Resolve`;
  - `files`: project, stage `Assemble`, reads `[export pages]`, writes `[]`;
    its handler decodes `pages` into `RenderTransformAllParams`.
  - The old routes (`parse/transform/*`, `render/transform/*`) are removed.

- [ ] **Step 1: Write the failing tests**

- Update `capabilities_follow_the_parts` (~1331): a `READS` transformer
  with `nodes() == ["heading"]` under config name `"toc"` yields hooks
  `read`, `conclude`, `apply` with exactly the declarations above
  (assert the full `Vec<HookDecl>`), and a renderer with `RENDERS_ALL`
  yields `files`.
- `legacy_exports_are_named_by_config_name`: config names `"toc-a"` and
  `"toc-b"` give `toc-a.collected` and `toc-b.collected`.
- `legacy_syntax_becomes_definitions`: `.syntax(..)` declaring `note`
  gives `defines.directives[0].name == "note"`, not an override.
- Existing `run_transform` tests keep passing (rebuilt on `run_hooks`).

- [ ] **Step 2: Run to see them fail**

Run: `cargo test -p lsdocs-plugin-sdk`
Expected: the updated assertions FAIL.

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run**

Run: `nur test`
Expected: PASS (Rust parts).

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "refactor(sdk)!: move the transform API into a deprecated legacy module"
```

### Task 8: Hooks in the value-based bindings and Python

**Files:**
- Modify: `crates/plugin-sdk-bindings/src/lib.rs` (`DynamicPlugin` ~43,
  `into_plugin` ~86)
- Modify: `bindings/python/src/lib.rs`, `bindings/python/python/lsdocs_plugin/__init__.py`,
  `bindings/python/python/lsdocs_plugin/_native.pyi`
- Test: `bindings/python/tests/test_plugin.py`

**Interfaces:**
- Consumes: Tasks 5-7.
- Produces:
  - `DynamicPlugin.hooks: Vec<(HookDecl, Handler)>`, `DynamicPlugin.defines: Option<Defines>`.
    A document handler gets `{hook, document}`; if its declaration
    writes no node kind its return value is the metadata patch and
    `exports` (`{"metadata": {...}, "exports": {...}}`), and returning a
    `document` key is an error naming the hook; otherwise it returns the
    document. A project handler returns the `HookProjectResult` map.
    The legacy fields (`read`, `apply`, `render_all`) stay, mapped as in
    Task 7.
  - Python: `from lsdocs_plugin import Scope, Stage, Node, Metadata, Export, Custom, ANY, DOCUMENTS`;
    `Node.SECTION` etc. come from `Kind::ALL` through the native module;
    `Export(name)` is a handle used in `reads`/`writes` and with
    `ctx.export(handle)`; `@plugin.hook(id, *, scope, stage, reads=None, writes=None, before=(), after=())`;
    `plugin.defines(nodes=(), directives=(), roles=())`.
    `Metadata("")`, `Export("a b")`, `Custom("")` raise `ValueError`.
    `plugin.read`, `plugin.transform`, `plugin.render_all` emit
    `DeprecationWarning` and work as before.

- [ ] **Step 1: Write the failing tests** (`test_plugin.py`)

```python
def test_hook_declaration_is_sent():
    plugin = Plugin("p", "0.1.0")
    @plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.DECORATE,
                 reads=[Node.SECTION, Node.HEADING], writes=[Metadata("toc")])
    def toc(params, ctx):
        return {"metadata": {"toc": []}}
    assert plugin.capabilities()["hooks"] == [{
        "id": "toc", "scope": "document", "stage": "decorate",
        "reads": [{"node": "section"}, {"node": "heading"}],
        "writes": [{"metadata": "toc"}]}]

def test_bad_names_are_value_errors():
    for bad in (lambda: Metadata(""), lambda: Export("a b"), lambda: Custom("")):
        with pytest.raises(ValueError):
            bad()

def test_inspect_hook_cannot_return_a_document():
    # run through lsdocs_plugin.testing; the error names "toc"
    ...

def test_legacy_decorators_warn():
    with pytest.warns(DeprecationWarning):
        Plugin("p", "0.1.0").transform(nodes=["heading"])(lambda p, c: p)
```

- [ ] **Step 2: Run to see them fail**

Run: `nur test python`
Expected: FAIL (`ImportError: Scope`).

- [ ] **Step 3: Implement in `plugin-sdk-bindings`, the pyo3 module and `__init__.py`; update `_native.pyi`**

- [ ] **Step 4: Run**

Run: `nur test python`
Expected: PASS except `test_toc_port.py` (needs Phase 3's lsdocs; Task 15).

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(python)!: declare hooks; deprecate read, transform and render_all"
```

### Task 9: Hooks in Node.js and Lua

**Files:**
- Modify: `bindings/node/src/lib.rs`, `bindings/node/index.js`,
  `bindings/node/index.d.ts` (regenerate `native.*` with `nur gen node`)
- Modify: `bindings/lua/src/lib.rs`
- Test: `bindings/node/test/plugin.test.js`, `bindings/lua/spec/plugin_spec.lua`

**Interfaces:**
- Node: `import { Scope, Stage, Node, metadata, Export, custom, ANY, DOCUMENTS } from "@lsdocs/plugin"`;
  `new Export<T>(name)`; `plugin.hook({ id, scope, stage, reads?, writes?, before?, after? }, handler)`,
  typed in `index.d.ts` so that a document hook whose `writes` holds no
  node item has handler return type `{ metadata?, exports? }` and one
  that does returns a document; `ctx.export<T>(handle: Export<T>): T`;
  `plugin.defines(...)`; bad names throw `TypeError`; legacy methods
  marked `@deprecated` in `index.d.ts`.
- Lua: `local lsdocs = require "lsdocs_plugin"`; `lsdocs.Node.SECTION`,
  `lsdocs.metadata(key)`, `lsdocs.Export(name)`, `lsdocs.ANY`;
  `plugin:hook({ id=, scope=, stage=, reads=, writes=, before=, after= }, fn)`;
  bad names raise a Lua error.

- [ ] **Step 1: Write the failing tests**: the cases of Task 8 in
  `node:test` and busted style, asserting the same capability JSON;
  plus, for Node, a `tsc --noEmit` check (`test/types.test-d.ts`) where
  an inspect hook returning `{ document }` fails to type-check
  (`// @ts-expect-error`).

- [ ] **Step 2: Run to see them fail**

Run: `nur test node; nur test lua`
Expected: FAIL.

- [ ] **Step 3: Implement both bindings**

- [ ] **Step 4: Run**

Run: `nur gen node; nur test node; nur test lua`
Expected: PASS except the toc-port tests.

- [ ] **Step 5: Commit and push**

```bash
git add -A && git commit -m "feat(node,lua)!: declare hooks; deprecate the transform API" && git push -u origin feat/hook-api
```

---

## Phase 3: lsdocs

Branch `feat/hook-graph`. Develop against `nur link ../lsdocs-protocol`
and `nur link ../lsdocs-plugin-sdk`; bump both before the phase's last
commit. Every
first-party plugin is a git dependency built against the linked SDK:
`cargo build` must succeed with no change to those repositories (Task 7
is what guarantees it).

### Task 10: The graph builder

**Files:**
- Create: `crates/runtime/src/graph.rs`
- Modify: `crates/runtime/src/lib.rs` (`pub mod graph;`)

**Interfaces:**
- Produces:
  - `pub struct PluginHooks { pub name: String /* initialize plugin.name */, pub config_name: String, pub hooks: Vec<HookDecl> }`
  - `#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)] pub struct HookRef { pub plugin: usize /* config index */, pub hook: usize }`
  - `pub struct BuildGraph { pub order: Vec<HookRef>, ... }` with
    `pub fn decl(&self, h: HookRef) -> &HookDecl`,
    `pub fn precedes(&self, a: HookRef, b: HookRef) -> bool` (a path a -> b),
    `pub fn label(&self, h: HookRef) -> String` (`"<config name>/<id>"`),
    `pub fn render(&self) -> String` (the `--graph` text, Task 14).
  - `pub fn build_graph(plugins: &[PluginHooks]) -> Result<BuildGraph, GraphError>`
  - `pub enum GraphError { BeforeAfterAgainstStage { from: String, to: String }, BeforeAfterCycle { hooks: Vec<String> }, ExportReadBeforeWritten { export: String, reader: String, writer: String }, BadReference { hook: String, reference: String }, ProjectAssembleScope { hook: String }, ExportWriters { export: String, hooks: Vec<String> } }`
    with `Display` naming the hooks. `assemble` hooks must be `project`
    scope (`ProjectAssembleScope` otherwise).

Algorithm (the signature does not determine it; this keeps the result
acyclic and timing-free):

```
related(a, b) = overlap(writes a, reads b + writes b) or overlap(writes b, reads a)
                or a before/after names b or b names a      (Any overlaps everything;
                                                              Export(x) overlaps Export(x) only)
edges = {}
1. for each related pair with different stages: edge earlier stage -> later
2. for each before/after: if it contradicts stage order -> BeforeAfterAgainstStage;
   add edge; if a cycle appears -> BeforeAfterCycle (list the cycle)
3. for each related pair (a, b), visited in (config index, hook index) order,
   still unordered (no path either way), where data flows one way only:
   add writer -> reader unless that closes a cycle (then skip)
4. for each related pair still unordered: edge by config order, then hook index
5. for each export x, each reader r and writer w of x (named explicitly):
   if not precedes(w, r) -> ExportReadBeforeWritten
6. for each export x: writers of both scopes, or two project writers
   -> ExportWriters
order = Kahn's topological sort; among ready hooks pick the smallest
        (stage, config index, hook index)
```

References: `"<plugin name>/<id>"` or `"<plugin name>/*"`, matched
against `PluginHooks::name` of every instance; a name not configured is
ignored; a string without `/` is `BadReference`.

- [ ] **Step 1: Write the failing tests** (`graph.rs` tests; helper
  `p(name, hooks)` and `h(id, scope, stage, reads, writes)`):

- `stage_orders_related_hooks`: decorate hook (config 0) and structure
  hook (config 1) both writing `node:section` -> order structure first.
- `unrelated_hooks_are_unordered`: `toc` (writes `metadata:toc`) and
  `highlight` (reads/writes `node:code`) -> `!precedes` either way.
- `writer_before_reader_within_a_stage`: config 0 reads `metadata:toc`,
  config 1 writes it, same stage -> writer first.
- `mutual_writers_fall_back_to_config_order`: two hooks reading and
  writing `node:section` -> config 0 first, no error.
- `before_after_overrides_data_flow`: reader `before = ["w/x"]` wins.
- `before_against_stage_is_an_error`: decorate hook `before` a structure
  hook -> `BeforeAfterAgainstStage`.
- `before_after_cycle_is_an_error`.
- `export_read_before_written_is_an_error`: structure hook reads
  `export:e`, decorate hook writes it -> `ExportReadBeforeWritten`.
- `undeclared_hooks_run_in_config_order`: three hooks with `reads/writes = None`
  in one stage -> `order` is config order and each precedes the next.
- `missing_reference_is_ignored`: `after = ["absent/*"]` builds fine.
- `reference_matches_every_instance`: two instances of plugin `toc` and a
  hook `after = ["toc/*"]` -> both precede it.
- `order_is_deterministic`: building the same input 20 times gives the
  same `order`.
- `mixed_export_writers_are_an_error`: a document hook and a project
  hook both writing `export:e` -> `ExportWriters`.
- `nav_example`: the spec's three nav hooks plus `highlight` -> entries
  precedes tree precedes apply; highlight unrelated to all three.

- [ ] **Step 2: Run to see them fail**

Run: `cargo test -p lsdocs-runtime graph`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `graph.rs`**

- [ ] **Step 4: Run**

Run: `cargo test -p lsdocs-runtime graph`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(runtime): build the hook graph from declarations"
```

### Task 11: Definitions and overrides

**Files:**
- Create: `crates/runtime/src/definitions.rs`
- Modify: `crates/runtime/src/plugins.rs` (`syntax()` ~126 now returns the
  resolved syntax; resolution happens once in `start`)

**Interfaces:**
- Produces:
  - `pub struct Definer<'a> { pub config_name: &'a str, pub defines: &'a Defines, pub overrides: &'a [DefinitionRef] }`
  - `pub struct Resolved { pub syntax: Syntax, pub node_owners: BTreeMap<String, String>, pub notes: Vec<String> /* info lines: which override won */ }`
  - `pub fn resolve(definers: &[Definer]) -> Result<Resolved, DefinitionError>`
  - `pub enum DefinitionError { Duplicate { kind: &'static str, name: String, first: String, second: String } }`
    (`kind` is `"node"`, `"directive"` or `"role"`).
- Rules (spec "Definitions and overrides"): core node kinds (from
  `lsdocs_plugin_sdk::hooks::Kind::ALL`) are pre-defined by owner
  `"lsdocs"`; two non-override definitions of a name -> `Duplicate`; a
  definition is an override if its `is_override` is set or the plugin's
  `overrides` names it; among overrides the last in config order wins;
  a role by name wins over a `<domain>:*` pattern without being an
  override; two patterns for one domain without override -> `Duplicate`.
- `Plugins::start` fails with the error's message (as a startup
  `PluginError`) and logs `notes` at `info`.

- [ ] **Step 1: Write the failing tests**

- `duplicate_directive_is_an_error` (message names both config names).
- `override_flag_wins`; `project_override_wins` (via `overrides`).
- `last_override_wins`: three plugins, the second and third override ->
  third wins, `notes` names it.
- `redefining_a_core_node_needs_override`: `admonition` without override
  -> `Duplicate { first: "lsdocs", .. }`; with -> ok.
- `role_name_beats_pattern`: `py:func` and `py:*` from different plugins
  -> ok, both in `syntax`.

- [ ] **Step 2: Run to see them fail**

Run: `cargo test -p lsdocs-runtime definitions`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run**

Run: `cargo test -p lsdocs-runtime`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(runtime): resolve definitions with explicit overrides"
```

### Task 12: Hook calls in `PluginClient`

**Files:**
- Modify: `crates/runtime/src/plugin.rs` (`read`/`set_collected`/`apply`/`render_all`
  ~473-610 replaced; `wants_document` ~440)
- Modify: `crates/runtime/src/plugins.rs` (build the graph at start)

**Interfaces:**
- Consumes: Tasks 10-11; SDK `Plugin::hook_document`/`hook_project`/`export`.
- Produces:
  - `PluginClient::hook_document(&self, HookDocumentParams) -> Result<HookDocumentResult, PluginError>`
  - `PluginClient::hook_project(&self, HookProjectParams) -> Result<HookProjectResult, PluginError>`
  - `PluginClient::send_export(&self, name: &str, value: Arc<Value>) -> Result<(), PluginError>`
    (both kinds of plugin; held to `max_concurrency` like the others)
  - `PluginClient::hook_wants(&self, hook: &str, doc: &Document) -> bool`
    (the hook's `node_filter`; empty filter = every document)
  - `Plugins::graph(&self) -> &BuildGraph`, `Plugins::resolved(&self) -> &Resolved`
  - Removed: `read`, `set_collected`, `apply`, `render_all`, `wants_document`.
- A graph or definitions error makes `Plugins::start` fail after
  stopping the plugins it started (as a failed `initialize` does now).

- [ ] **Step 1: Write the failing tests** (`crates/runtime/tests/lifecycle.rs`)

- `hook_document_in_process`: a builtin with one document hook answers
  `hook_document`; an unknown id is an error.
- `export_then_hook_remote`: the Python test plugin pattern of
  `tests/plugins/bad_frame.py` - a small stdlib-only plugin
  `tests/plugins/hooks.py` that stores `export` values and echoes them
  from `hook/document`; assert the echo.
- `graph_error_fails_start`: two builtins whose hooks form a
  `before/after` cycle -> `Plugins::start` is `Err` mentioning both.

- [ ] **Step 2: Run to see them fail**

Run: `cargo test -p lsdocs-runtime`
Expected: FAIL.

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run**

Run: `cargo test -p lsdocs-runtime`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(runtime): call hooks and deliver exports"
```

### Task 13: The scheduler

**Files:**
- Create: `crates/host/src/schedule.rs`
- Modify: `crates/host/src/lib.rs` (transform loop ~538-688 and
  `render_all` ~700-800 call into `schedule`; module docs ~1-32 describe
  the graph), `crates/host/src/cache.rs` (key inputs)
- Test: `crates/host/src/schedule.rs` tests (in-process builtins defined
  in the test module), `crates/cli/tests/sample_site.rs` (unchanged
  snapshots)

**Interfaces:**
- Consumes: `Plugins::graph()`, `PluginClient::hook_*`, `send_export`,
  `hook_wants`; `normalize::{normalize_among, link_targets, pending_references}`.
- Produces:
  - `pub(crate) async fn run_pre_render(plugins: &Plugins, documents: &mut Vec<Document>, cache: &Option<Cache>, report: &mut BuildReport, root: &Path) -> Result<(), HostError>`
  - `pub(crate) async fn run_assemble(plugins: &Plugins, pages: Vec<RenderedPage>, ...) -> Result<Vec<OutputFile>, HostError>`

Scheduling (not determined by the signatures):

```
nodes = hooks in graph.order (pre-render stages only), plus one barrier
        node per export named in some hook's writes or reads, placed after
        its writers and before its readers (`pages` is provided by the host
        for assemble and has no writer).
gate(p): a set-once signal per project hook and per export barrier.
For each document, one task walks the document hooks in `order`:
  before hook h: await gate(q) for every project hook / export q with
                 precedes(q, h); then run h if hook_wants(h, doc as it is now).
  apply the result: `document` replaces the doc (source kept); else
                 `metadata` merges (null removes); exports go to
                 per-export BTreeMap<source, value>; then link_targets if h
                 writes node:link or any.
  after the doc's last hook that precedes q, count the doc toward q's latch.
Project hook / export barrier q fires when: every q' with precedes(q', q)
  has fired and its latch has every document. Firing an export sends
  `export` (the merged map, or a project hook's value) to every plugin
  with a hook naming it in reads, then sets the gate. Firing a project
  hook calls hook_project; new documents are checked (safe, free path),
  get metadata.generated = true, are normalized among the set, added to
  the latches of every not-yet-fired q they can reach, and start their
  own walk at the hooks reachable from it.
Errors: the first error aborts every task (a JoinSet dropped / a
  CancellationToken) and is returned.
Diagnostics: buffered per (order index, source index) and appended to
  the report sorted by that key.
Cache keys: document hook = document + plugin cache inputs + digest of
  every export it names in reads; project hook = digests of the exports
  it names.
```

After `run_pre_render`, `pending_references` runs as today; render stays
a barrier over every document; `run_assemble` delivers `pages` (each
`RenderedPage` as the render result's `data` gives today) and merges
`files`, the renderer's first, then config order, dropping taken paths
with the existing error message.

- [ ] **Step 1: Write the failing tests**

In `schedule.rs` tests (each builds a `Plugins` of test builtins over 3
documents):

- `legacy_order_is_preserved`: three undeclared transformers appending
  their name to `metadata.trace` -> every doc has `["a","b","c"]`.
- `no_per_plugin_barrier`: hook A on doc 1 waits (with a 5 s timeout ->
  test failure) for a signal that hook B sends from doc 2, where A and B
  are unrelated -> completes; proves they overlap.
- `project_hook_waits_for_every_document`: nav-style entries/tree/apply;
  `tree` receives all 3 sources in its export map.
- `exports_are_delivered_once_per_plugin` (count `export` calls).
- `generated_documents_flow_downstream`: a structure project hook
  generates `gen.md`; a later decorate hook sees it, an earlier
  structure document hook does not.
- `filter_sees_earlier_hooks_changes`: hook A adds `custom:x`; hook B
  with `reads=[custom:x]` (after A) is sent that doc.
- `empty_project_runs_project_hooks`: 0 documents; a project hook runs
  once and gets `{}`; build finishes.
- `failing_hook_stops_build`: a document hook errors on doc 2 while a
  later project hook waits -> `Err` within 5 s.
- `output_is_timing_independent`: run `no_per_plugin_barrier`'s setup 10
  times with random per-call sleeps -> identical documents and
  diagnostics each time.

End-to-end: `crates/cli/tests/sample_site.rs` snapshots must not change
(every builtin is still a legacy plugin). If `tests/site` fails at start
with a duplicate definition, add the minimal `overrides` entry to
`tests/site/lsdocs.toml` and note it in the commit message.

- [ ] **Step 2: Run to see them fail**

Run: `cargo test -p lsdocs-host schedule`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `schedule.rs` and switch `lib.rs` to it**

- [ ] **Step 4: Run everything**

Run: `nur test`
Expected: PASS, including `sample_site` with no snapshot changes and the
in-process / stdio / pipe byte-for-byte comparisons.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(host)!: schedule builds from the hook graph"
```

### Task 14: `--graph`, docs and bumps

**Files:**
- Modify: `crates/cli/src/main.rs` (`Build` args ~36), `crates/runtime/src/graph.rs`
  (`BuildGraph::render`), `README.md`, `ROADMAP.md`, `AGENTS.md`
- Test: `crates/cli/tests/build.rs`

**Interfaces:**
- `lsdocs build --graph`: starts the plugins, prints `BuildGraph::render()`
  to stdout, stops them, builds nothing, exits 0. Format, one hook per
  line in `order`:
  `<n>. <stage> <scope> <config name>/<id>` and, if it has predecessors,
  `  after: <label>, <label>` (direct predecessors only, in order).

- [ ] **Step 1: Write the failing test**

`graph_flag_prints_order`: on `tests/site`, `lsdocs build --graph`
exits 0, writes nothing to the output dir, and stdout's first line
starts with `1. resolve document sphinx/`.

- [ ] **Step 2: Run to see it fail**

Run: `cargo test -p lsdocs --test build graph_flag`
Expected: FAIL (unknown argument).

- [ ] **Step 3: Implement; update README (Known limitations: hooks on one
  document run one after another even when unrelated), ROADMAP (a
  decision entry pointing at the proposal), AGENTS (`schedule.rs`,
  `graph.rs` in the table)**

- [ ] **Step 4: Bump and run CI**

Run: `nur unlink; nur bump lsdocs-protocol; nur bump lsdocs-plugin-sdk; nur ci`
Expected: PASS.

- [ ] **Step 5: Commit and push**

```bash
git add -A && git commit -m "feat(cli): lsdocs build --graph" && git push -u origin feat/hook-graph
```

---

## Phase 4: back in lsdocs-plugin-sdk

### Task 15: Toc ports on the hook API

**Files:**
- Modify: `bindings/python/examples/transform_toc.py`,
  `bindings/node/examples/transform-toc.js`,
  `bindings/lua/examples/transform_toc.lua`

**Interfaces:**
- Each port declares one document hook `toc`, stage `decorate`, reads
  `[Node.SECTION, Node.HEADING]`, writes `[Metadata("toc")]` plus the
  node kinds `inline = true` inserts (`list`, `list_item`, `paragraph`,
  `link`), so it is a rewrite hook and returns the document. Declaring
  those writes when `inline` is off only adds ordering; it is never wrong.

- [ ] **Step 1: Rewrite the three ports**

- [ ] **Step 2: Run the byte-identical port tests against Phase 3's lsdocs**

Run: `LSDOCS_BIN=<lsdocs built from feat/hook-graph> nur test python; nur test node; nur test lua`
Expected: PASS (`test_python_port_matches_rust` and its Node and Lua twins).

- [ ] **Step 3: Bump, CI, commit, push**

```bash
nur bump lsdocs-protocol && nur ci
git commit -am "docs(examples): port transform-toc to hooks" && git push
```

Open the three PRs (protocol, SDK, lsdocs) once Phase 4 is green; they
merge in that order.

---

## Phase 5: port the first-party plugins

One repository at a time, each attached to the session when its turn
comes (`add_repo`), on branch `refactor/declare-hooks`, PR title
`refactor: declare hooks` (or `refactor(<crate>): declare hooks` in a
repository with several crates). Order, so that each port sits among
plugins already understood:

1. lsdocs-transform-toc 2. lsdocs-transform-highlight
3. lsdocs-transform-nav 4. lsdocs-transform-links 5. lsdocs-extras
6. lsdocs-sphinx-addons 7. lsdocs-ext-ref (ext-ref, ext-links)
8. lsdocs-render-html (its `render_all` becomes an `assemble` hook)
9. lsdocs-apidoc (apidoc-plugin), then apidoc-python, -typescript,
   -rust, -clang 10. lsdocs-markdown, lsdocs-rst (definitions only, if
   they declare any)

### Task 16 (once per repository): Declare hooks

**Interfaces:**
- Consumes: the SDK's hook API (Task 6); nothing from `legacy`.
- Produces: the plugin's hooks with real `reads`/`writes`; its roles and
  directives as `defines`. Python-domain stand-ins used when
  apidoc-python is off are declared as `py:*` patterns (spec,
  Migration), so they give way to apidoc-python's named roles without an
  override.

- [ ] **Step 1: Write the declaration test**

In the plugin's tests: `declares_hooks` asserts its full
`capabilities().hooks` (and `defines`) as written down in the PR
description, so a later change to a declaration is a visible diff.

- [ ] **Step 2: Port the plugin; its existing tests must pass unchanged**

Run: `nur test`
Expected: PASS.

- [ ] **Step 3: Check the sample site in lsdocs**

Run (in lsdocs, on a scratch branch): `nur link ../<repo>; cargo test -p lsdocs --test sample_site; lsdocs build --graph --config tests/site/lsdocs.toml`
Expected: PASS with no snapshot change. A snapshot change means a
declaration is wrong, or the old config order was hiding a real
dependency: read the diff and the `--graph` output; fix the
declaration, or, if the new output is the intended one, stop and ask
before accepting new snapshots.

- [ ] **Step 4: Bump, CI, commit, push**

```bash
nur bump lsdocs-plugin-sdk && nur ci
git add -A && git commit -m "refactor: declare hooks" && git push -u origin refactor/declare-hooks
```

After it merges, `nur bump lsdocs-<plugin>` in lsdocs (a
`chore(deps): bump lsdocs-<plugin>` PR, or batched with the next).

---

## Phase 6: remove the legacy API

### Task 17: Delete `legacy`

**Files:**
- Delete: `crates/plugin-sdk/src/legacy.rs` and its re-exports;
  `Renderer::RENDERS_ALL`/`render_all`; the bindings' `read`,
  `transform`, `render_all`; the legacy params/result structs in
  lsdocs-protocol (`ParseTransformEachParams` ...), in a
  `refactor(protocol)!` commit on that repository.

- [ ] **Step 1: Check nothing uses it**

Run: `gh api -X GET search/code -f q='org:lsdocs Transformer OR render_all OR OutputFiles' --jq '.items[].repository.full_name' | sort -u`
Expected: only lsdocs-plugin-sdk (and lsdocs-protocol for the structs).

- [ ] **Step 2: Delete, then run each repository's CI**

Run: `nur ci` in lsdocs-protocol, lsdocs-plugin-sdk, lsdocs (after bumps)
Expected: PASS; sample site snapshots unchanged.

- [ ] **Step 3: Commit, push, PR**

```bash
git commit -am "refactor(sdk)!: remove the legacy transform API" && git push -u origin refactor/remove-legacy-api
```

## Follow-ups (not in this plan)

- Same-document concurrency for hooks that write no node kind (the spec
  allows it; Task 13 runs them one after another). The SDK's typed
  results (Task 6) already guarantee such hooks never return a document.
- The SDK testing helper that prints the graph a plugin's hooks make with
  other plugins (spec, "SDKs"): it needs the runtime's graph builder,
  which the SDK cannot depend on. Either move `graph.rs` to a crate both
  can use, or have the helper shell out to `lsdocs build --graph`.
