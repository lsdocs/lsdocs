# Collections, typed syntax nodes and definitions: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace exports, the `pages` export, render `data` and
`assemble` files with shaped, many-writer collections; give directives
and roles their own node types; have parsers declare their built-ins;
require hook declarations; and bring the hosted docs up to date.

**Architecture:** lsdocs-doctree gains `directive` and `role` nodes.
lsdocs-protocol gains the shape types, the `collection`, `directive` and
`role` data items, collection entries in results, parser built-ins and
the stash (protocol `1.0-rc.3`). lsdocs-plugin-sdk gets `Collection<T>`
with a derived `Shape`, a stash handle, and parser built-ins. lsdocs's
runtime checks collections and resolves definitions over built-ins; its
host schedules entries, writes the `files` collection and unwraps
unhandled syntax nodes. Then the parsers, the plugins and the hosted docs
follow.

**Tech Stack:** Rust (serde, schemars, tokio, syn/quote for the derive),
msgpack-rpc, pyo3, napi-rs, mlua; nushell `nur` tasks; the docs site is
built by lsdocs itself.

**Spec:** `lsdocs-protocol/spec/proposals/collections.md` (read it first;
this plan argues from it). `spec/wire.md` there describes rc.2, which
this plan changes.

## Global Constraints

- Protocol version: `PROTOCOL_VERSION = "1.0-rc.3"`. Versions after
  rc.0 were never published; nothing needs a compatibility path.
- Breaking first-party or third-party plugins is fine. No `legacy`
  module this time: each layer changes in place, and dependents are
  ported in later phases.
- Wire rules: maps keyed by field name, `snake_case`, optional fields
  omitted, unknown fields ignored, no msgpack `ext` types.
- `schema/` and `fixtures/` are generated (`nur gen`); never hand-edit.
- Comments and docs: ASCII only. Commits: Conventional Commits, `!` for
  breaking changes.
- No `unwrap`/`expect`/`panic!` outside tests; `missing_docs` is on.
- `nur ci` passes in each repository before its last commit.
- Branches: `feat/collections` in lsdocs-doctree, lsdocs-protocol,
  lsdocs-plugin-sdk and lsdocs; `refactor/collections` in each parser and
  plugin repository; `docs/collections` in lsdocs.github.io. (A session
  that is assigned another branch name uses that instead.) Never commit
  to `main`.
- Cross-repository work: `nur link ../<repo>` while developing (untracked
  `[patch]`); before committing a dependent repo, push the dependency and
  `nur bump <crate>`. Never commit a link-modified `Cargo.lock`.
- Merge order: doctree -> protocol -> SDK -> parsers + plugins (repoint
  SDK to main) -> apidoc -> apidoc languages -> lsdocs last (bump every
  pin) -> lsdocs.github.io.
- Plugin ports keep `tests/site` snapshots in lsdocs byte-identical; ask
  the user before accepting a snapshot change.
- Names: collection names follow today's export-name rule (ASCII letters,
  digits, `-`, `_`, `.`). `pages` and `files` are reserved for the host.
- Output never depends on timing: entries are ordered by writing hook in
  graph order, then document source order, then order in the result.

## Review Focus

1. **A writer whose shape is a strict superset of the reader's.**
   render-html reads `{path, kind}`; a writer sends `{path, kind,
   order}`. The reader gets exactly `{path, kind}`, and a second reader
   that names `order` gets it. Test: Task 9
   `entries_are_projected_per_reader`.
2. **A collection with readers but no writers** (render-html with no
   asset plugin). Readers get an empty list, no warning, and are not
   left waiting. Test: Task 9 `unwritten_collection_is_empty`.
3. **Two plugins writing one output path through `files`**, including a
   path a rendered page takes. The build fails naming both writers.
   Test: Task 10 `files_path_clash_names_both_writers`.
4. **A built-in a plugin overrides in one parser only exists in.**
   `override: true` for `note` when only rst builds it in: info log, no
   error; MyST files still get the plugin's `directive` node. Test:
   Task 8 `override_of_one_parsers_builtin`.
5. **A cached hook result that refers to a stash file.** A second build
   that reuses the cached result still finds the file, and a changed
   stash file changes the reader's cache key. Test: Task 9
   `stash_files_survive_cached_results`.

---

## Phase 1: lsdocs-doctree and lsdocs-protocol

### Task 1: `directive` and `role` nodes (lsdocs-doctree)

**Files:**
- Modify: `crates/doctree/src/lib.rs` (`Node` ~152, `Node::kind` ~232,
  `span`/`span_mut`/`children`/`children_mut`, the decoder's `variants!`
  ~466, `node_struct!` declarations near `Custom` ~1000; the module docs
  at ~13)
- Test: `crates/doctree/src/lib.rs` (`mod tests`)

**Interfaces:**
- Produces:
  - `Node::Directive(Directive)`, `node_struct! Directive { name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] argument:
    Option<String>, #[serde(default, skip_serializing_if =
    "BTreeMap::is_empty")] options: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")] content:
    Option<String>, #[serde(default)] children: Vec<Node> }` (`options`
    values: `true` for a flag, else the text, as the spec's directives
    today).
  - `Node::Role(Role)`, `node_struct! Role { name: String, text: String,
    #[serde(default)] children: Vec<Node> }`.
  - `Node::kind()`: `"directive:<name>"` and `"role:<name>"` (e.g.
    `"role:py:func"`). Data items map onto these strings (Task 2).
  - Type tags `"directive"` and `"role"`.
  - `LinkTarget` gains `#[serde(default, skip_serializing_if =
    "Option::is_none")] pub url: Option<String>` (an external target,
    for the protocol's `target` shape; renderers use it as the href).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn directive_and_role_round_trip() {
    let doc = Document { children: vec![
        Directive { name: "note".into(), argument: Some("Title".into()), ..Default::default() }.into(),
        Paragraph { children: vec![Role { name: "py:func".into(), text: "f".into(), children: vec![text("f")], ..Default::default() }.into()], ..Default::default() }.into(),
    ], ..Document::new("a.md") };
    let json = serde_json::to_value(&doc).unwrap();
    assert_eq!(json["children"][0]["type"], "directive");
    assert_eq!(json["children"][1]["children"][0]["type"], "role");
    assert_eq!(serde_json::from_value::<Document>(json).unwrap(), doc);
}

#[test]
fn syntax_kinds_carry_their_name() {
    assert_eq!(Node::from(Directive { name: "note".into(), ..Default::default() }).kind(), "directive:note");
    assert_eq!(Node::from(Role { name: "py:func".into(), ..Default::default() }).kind(), "role:py:func");
}
```

Extend `kind_matches_the_type_tag` so `directive`/`role` are checked like
`custom` (prefix before the first `:` equals the tag), and add
`link_target_url_round_trips`.

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-doctree`
Expected: FAIL (no `Directive`/`Role`).

- [ ] **Step 3: Add the node types**, and update the module docs: parsers
  make `directive` and `role` nodes for syntax; `custom` is only for
  nodes plugins make.

- [ ] **Step 4: Run, see them pass; `nur ci`**

Run: `nur ci`
Expected: PASS.

- [ ] **Step 5: Commit and push**

```bash
git commit -am "feat(doctree)!: directive and role nodes" && git push -u origin feat/collections
```

### Task 2: Shapes and data items (lsdocs-protocol)

**Files:**
- Create: `crates/protocol/src/shape.rs` (shape types and checks)
- Modify: `crates/protocol/src/lib.rs` (`Data` ~458, `HookDecl` ~511,
  `ParseCapability` ~609, `RenderCapability` ~617, `PROTOCOL_VERSION` ~40)
- Test: `crates/protocol/src/shape.rs` and `lib.rs` (`mod tests`)

**Interfaces:**
- Produces (all `Serialize, Deserialize, Clone, Debug, PartialEq`, and
  `JsonSchema` under the `schema` feature):
  - `pub enum Shape { Named(NamedShape), Compound(CompoundShape) }`,
    `#[serde(untagged)]`.
  - `pub enum NamedShape { String, Integer, Float, Boolean, Any, File,
    OutputPath, Source, Target, Inline, Blocks }`, `snake_case` with
    `OutputPath` as `"output-path"` (`#[serde(rename = "output-path")]`).
  - `pub enum CompoundShape { List(Box<Shape>), Map(Box<Shape>),
    Record(BTreeMap<String, Field>), Enum(Vec<String>) }`,
    `snake_case`, one-key maps (`{"list": "string"}`).
  - `pub enum Field { Required(Shape), Optional { optional: Shape } }`,
    `#[serde(untagged)]` (`{"optional": <shape>}` marks it optional).
  - `pub struct Mismatch { pub path: String, pub reason: String }`
    (`path` like `"record.order"`; `Display`).
  - `pub fn provides(writer: &Shape, reader: &Shape) -> Result<(), Mismatch>`:
    the spec's rules (Design, Shapes): reader-required fields present
    with compatible types; enum subset; list/map/record element-wise;
    reader-optional may be missing; writer-optional vs reader-required
    is a mismatch; reader `any` accepts anything; writer `any` provides
    only `any`.
  - `pub fn check(value: &Value, shape: &Shape) -> Result<(), Mismatch>`
    (a value fits a shape; `file`: a map `{"stash": string}` or
    `{"bytes": bin}`; `output-path`: a safe relative path, see
    `is_safe_output_path`; `source`, `target`, `inline`, `blocks`: decode
    as `String`, `doctree::LinkTarget` (with Task 1's `url`), `Vec<Node>`).
  - `pub fn project(value: &Value, reader: &Shape) -> Value` (drops
    record fields the reader does not name, recursively).
  - `pub fn is_safe_output_path(path: &str) -> bool` (moved here from
    the host's output-path check, `lsdocs/crates/host/src/lib.rs`
    `output_paths_stay_inside_the_output_dir`; keep its cases).
  - `pub enum Data { Node(String), Directive(String), Role(String),
    Metadata(String), Collection(CollectionItem), Documents(Empty) }`;
    `Export` and `Any` removed.
  - `pub struct CollectionItem { pub name: String, pub shape: Shape }`
    (wire `{"collection": {"name": ..., "shape": ...}}`, keeping every
    data item a one-key map; update the proposal's example to match).
  - `Data::is_valid_collection_name` (the old export-name rule, renamed).
  - `impl Data { pub fn kind_pattern(&self) -> Option<String> }`: `Node(k)`
    gives `k`, `Directive(n)` gives `"directive:<n>"`, `Role(n)` gives
    `"role:<n>"`; `Node("*")` gives `"*"`.
  - `pub fn kind_matches(pattern: &str, kind: &str) -> bool`: `"*"`
    matches every kind; `"role:<domain>:*"` matches every
    `"role:<domain>:<x>"`; otherwise equality.
  - `HookDecl.reads` / `writes`: `Vec<Data>`, required (no `default`,
    no `Option`). `HookDecl::reads()`/`writes()` removed.
    `node_filter()` returns the `kind_pattern`s of `reads`, except `"*"`
    (which does not narrow documents).
  - `ParseCapability { extensions, #[serde(default, skip_serializing_if
    = "Builtins::is_empty")] builtins: Builtins }`, `pub struct Builtins
    { directives: Vec<DirectiveSyntax>, roles: Vec<RoleSyntax> }`.
  - `RenderCapability { formats, #[serde(default)] reads: Vec<Data>,
    #[serde(default)] writes: Vec<Data> }` (collection items only;
    Task 6 rejects others).
  - `PROTOCOL_VERSION = "1.0-rc.3"`.

- [ ] **Step 1: Write the failing tests** (in `shape.rs`)

```rust
fn rec(fields: &[(&str, Field)]) -> Shape { /* record helper */ }
fn req(s: NamedShape) -> Field { Field::Required(Shape::Named(s)) }
fn opt(s: NamedShape) -> Field { Field::Optional { optional: Shape::Named(s) } }

#[test]
fn shapes_encode_as_documented() {
    let s = rec(&[("path", req(NamedShape::OutputPath)), ("order", opt(NamedShape::Integer))]);
    assert_eq!(serde_json::to_value(&s).unwrap(),
        json!({"record": {"path": "output-path", "order": {"optional": "integer"}}}));
}

#[test]
fn superset_writer_provides_reader() {
    let reader = rec(&[("path", req(NamedShape::OutputPath)), ("kind", req(NamedShape::String))]);
    let writer = rec(&[("path", req(NamedShape::OutputPath)), ("kind", req(NamedShape::String)), ("order", req(NamedShape::Integer))]);
    assert!(provides(&writer, &reader).is_ok());
    assert_eq!(provides(&reader, &writer).unwrap_err().path, "record.order");
}

#[test]
fn optional_writer_field_does_not_provide_required_reader_field() { /* -> Err at the field */ }
#[test]
fn enum_writer_must_be_subset() { /* ["css"] provides ["css","js"]; not the reverse */ }
#[test]
fn any_rules() { /* reader any accepts integer; writer any does not provide string */ }
#[test]
fn project_drops_unnamed_fields() {
    let v = json!({"path": "a.css", "kind": "css", "order": 2});
    assert_eq!(project(&v, &reader_path_kind()), json!({"path": "a.css", "kind": "css"}));
}
#[test]
fn check_rejects_unsafe_output_path() { /* "../x" fails, "_assets/a.css" passes */ }
```

In `lib.rs` tests: `data_items_are_one_key_maps` updated for
`directive`, `role`, `collection`; `hook_decl_requires_reads_and_writes`
(decoding `{"id","scope","stage"}` without them fails);
`kind_patterns_match` (`"*"`, `"role:py:*"` vs `"role:py:func"` and not
`"role:pyx:f"`); `version_is_rc3`.

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-protocol`
Expected: FAIL (no `shape` module, old `Data`).

- [ ] **Step 3: Implement** `shape.rs` and the `lib.rs` changes above.
  `pub mod shape;` and re-export `Shape`, `NamedShape`, `CompoundShape`,
  `Field`.

- [ ] **Step 4: Run, see them pass**

Run: `cargo test -p lsdocs-protocol`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(protocol)!: shapes, collection, directive and role data items"
```

### Task 3: Entries, files, stash and requests (lsdocs-protocol)

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`InitializeParams` ~207,
  `RenderResult` ~753, `RenderedPage` ~775, `HookDocumentResult` ~802,
  `HookProjectResult` ~831, `ExportParams` ~852, `OutputFile` ~862)
- Test: `crates/protocol/src/lib.rs` (`mod tests`)

**Interfaces:**
- Consumes: Task 2's `Shape`, `Data`.
- Produces:
  - `pub type Entries = BTreeMap<String, Vec<Value>>` (collection name to
    entries a result adds).
  - `HookDocumentResult.entries: Entries`, `HookProjectResult.entries:
    Entries`, `RenderResult.entries: Entries` (all `default`, omitted
    when empty). `exports`, `files` and `data` fields removed.
  - `pub struct Entry { pub from: String, #[serde(default,
    skip_serializing_if = "Option::is_none")] pub source: Option<String>,
    pub value: Value }`.
  - `pub struct CollectionParams { pub name: String, pub entries:
    Vec<Entry> }`; method `collection` replaces `export`
    (`ExportParams` removed).
  - `pub struct InitializedParams { #[serde(default, skip_serializing_if
    = "Vec::is_empty")] pub unread: Vec<String> }`; `initialized` now
    carries it.
  - `InitializeParams.stash: String` (absolute directory, this plugin's).
  - `pub enum FileContent { Stash(String), Bytes(#[serde(with =
    "serde_bytes")] Vec<u8>) }` (`snake_case`, one-key map), and
    `pub struct FileEntry { pub path: String, pub content: FileContent }`
    (an entry of `files`). `OutputFile` removed.
  - `pub const PAGES: &str = "pages"; pub const FILES: &str = "files";`
    and `pub fn pages_shape() -> Shape` (`{source: source, path:
    output-path, metadata: {map: any}}`; no `data`: a renderer that
    wants per-page data writes its own collection, per the proposal's
    "What collections replace" table, so Task 4 drops `data?` from its
    `pages` row) and
    `pub fn files_shape() -> Shape` (`{path: output-path, content:
    file}`). `RenderedPage` loses `data` and stays as the Rust type of a
    `pages` entry.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn results_carry_entries() {
    let r: HookProjectResult = serde_json::from_value(json!({
        "entries": {"html-assets": [{"path": "_assets/a.css", "kind": "css"}]},
        "diagnostics": [], "dependencies": []})).unwrap();
    assert_eq!(r.entries["html-assets"].len(), 1);
}
#[test]
fn file_content_is_stash_or_bytes() {
    assert_eq!(serde_json::to_value(FileContent::Stash("i/a.svg".into())).unwrap(), json!({"stash": "i/a.svg"}));
}
#[test]
fn initialized_carries_unread() { /* {"unread": ["html-assets"]} round-trips; {} decodes to empty */ }
#[test]
fn files_shape_requires_path_and_content() { /* check(json!({"path":"a"}), &files_shape()) is Err */ }
```

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-protocol`
Expected: FAIL.

- [ ] **Step 3: Implement**; update `lsdocs-gen` (`tools/gen`) for the
  renamed and new method schemas (`collection.params`,
  `initialized.params`) and fixtures (one per new message).

- [ ] **Step 4: Regenerate and run**

Run: `nur gen && cargo test -p lsdocs-protocol && nur test fixtures`
Expected: PASS; `git status` shows only generated files that match
the changes.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(protocol)!: collection entries, files, stash and initialized params"
```

### Task 4: The wire spec (lsdocs-protocol)

**Files:**
- Modify: `spec/wire.md` (status line; Running a plugin; Methods;
  Capabilities; Lifecycle; Hooks: Data, Stages, Ordering rules,
  Undeclared (removed), Running the graph, Requests; Document shape;
  Syntax extensions; Definitions and overrides; Caching)
- Modify: `spec/proposals/collections.md` (status: implemented in
  `1.0-rc.3`, `spec/wire.md` authoritative; the collection item's wire
  form as in Task 2; the `pages` row without `data?`, as in Task 3)

- [ ] **Step 1: Move every Design section of the proposal into
  `spec/wire.md`**, replacing what it supersedes. A checklist, one line
  per proposal section: Collections (entries, order, completeness,
  delivery, host collections, renderers, caching), Shapes, Writes nobody
  reads, Generic types, What collections replace, Files and the stash,
  Typed syntax nodes, Definitions and overrides, References (the host
  part: `missing-reference` unwrapping only), Changing nodes,
  Declarations are required. Remove "Undeclared", `export`, `any` and
  "the first renderer renders" wording that collections replace (keep
  the renderer rule itself: lsdocs/lsdocs#32 changes it separately).

- [ ] **Step 2: Check no stale term remains**

Run: `grep -n -E '\bexport|"any"|\{"any"|writes `any`|Undeclared|OutputFile|data\?' spec/wire.md`
Expected: no match outside "Versions" history notes.

- [ ] **Step 3: `nur ci`, commit, push, PR**

```bash
nur ci
git commit -am "docs(spec)!: collections, typed syntax nodes and parser built-ins"
git push -u origin feat/collections
```

PR title: `feat(protocol)!: collections, typed syntax nodes and parser built-ins`.

---

## Phase 2: lsdocs-plugin-sdk

`nur link ../lsdocs-protocol` and `../lsdocs-doctree` while developing.

### Task 5: `Shape` derive and shaped types

**Files:**
- Create: `crates/plugin-sdk-derive/` (`Cargo.toml`, `src/lib.rs`), a
  `proc-macro` crate depending on `syn`, `quote`, `proc-macro2`; add to
  `[workspace.dependencies]` and `scripts/org.nuon` if it lists crates.
- Create: `crates/plugin-sdk/src/shape.rs`
- Modify: `crates/plugin-sdk/src/lib.rs` (re-exports)
- Test: `crates/plugin-sdk/tests/shape.rs`

**Interfaces:**
- Consumes: `lsdocs_protocol::shape::*`.
- Produces:
  - `pub trait Shaped { fn shape() -> Shape; fn optional() -> bool { false } }`
    implemented for `String`, `bool`, integer types (`integer`), `f32`,
    `f64` (`float`), `serde_json::Value` (`any`), `Vec<T>` (`list`),
    `BTreeMap<String, T>` and `HashMap<String, T>` (`map`), `Option<T>`
    (T's shape, `optional() == true`).
  - SDK newtypes, each `Serialize + Deserialize + Shaped`:
    `File(FileContent)` (`file`), `OutputPath(String)` (`output-path`),
    `Source(String)` (`source`), `Target(LinkTarget)` (`target`),
    `Inline(Vec<Node>)` (`inline`), `Blocks(Vec<Node>)` (`blocks`).
  - `#[derive(Shape)]` (from `lsdocs-plugin-sdk-derive`, re-exported as
    `lsdocs_plugin_sdk::Shape`): named-field structs become `record`s
    (an `Option` field is `{"optional": ...}`); enums of unit variants
    become `enum`. Honors `#[serde(rename = "...")]` and
    `#[serde(rename_all = "snake_case" | "kebab-case")]`; any other
    serde attribute that changes the encoding (`flatten`, `tag`,
    `untagged`) is a compile error saying so.

- [ ] **Step 1: Write the failing tests**

```rust
#[derive(Serialize, Deserialize, Shape)]
struct Icon { name: String, file: File, license: Option<String> }

#[derive(Serialize, Deserialize, Shape)]
#[serde(rename_all = "snake_case")]
enum AssetKind { Css, Js }

#[test]
fn derived_record_shape() {
    assert_eq!(serde_json::to_value(Icon::shape()).unwrap(),
        json!({"record": {"name": "string", "file": "file", "license": {"optional": "string"}}}));
}
#[test]
fn derived_enum_shape() {
    assert_eq!(serde_json::to_value(AssetKind::shape()).unwrap(), json!({"enum": ["css", "js"]}));
}
```

Plus a `trybuild` compile-fail test `flatten_is_rejected` if the repo
already uses `trybuild`; otherwise a doc test marked `compile_fail`.

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-plugin-sdk --test shape`
Expected: FAIL.

- [ ] **Step 3: Implement** the derive and `shape.rs`.

- [ ] **Step 4: Run, see them pass**

Run: `cargo test -p lsdocs-plugin-sdk --test shape`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A && git commit -m "feat(sdk): derive shapes for collection entries"
```

### Task 6: Collections, stash and built-ins in the hook API

**Files:**
- Modify: `crates/plugin-sdk/src/hooks.rs` (`PerDocument`/`Whole` ~297,
  `ExportHandle` ~356, `Exports` ~400, the `Hook` builder ~469-690,
  `check_data`/`check_decl` ~697-750, `DocumentOutput` ~757,
  `ProjectOutput` ~864)
- Modify: `crates/plugin-sdk/src/lib.rs` (`Parser` ~127, `Renderer`
  ~140, `Plugin` builder ~261-430, `Context` ~556-650, the `collection`
  and `initialized` handlers in `main` ~1032, `testing` ~776)
- Test: `crates/plugin-sdk/src/hooks.rs` and `lib.rs` (`mod tests`)

**Interfaces:**
- Consumes: Task 5's `Shaped`, `File`; Task 3's `Entry`,
  `CollectionParams`, `InitializedParams`, `FileContent`.
- Produces:
  - `pub struct Collection<T> { name: &'static str, .. }` with
    `pub const fn new(name: &'static str) -> Self` and
    `pub fn name(&self) -> &str`; `T: Shaped + Serialize +
    DeserializeOwned + Send + Sync + 'static` at use sites.
    `pub const PAGES: Collection<RenderedPage>`, `pub const FILES:
    Collection<FileEntry>` (SDK-provided).
  - `pub struct EntryOf<T> { pub from: String, pub source: Option<String>, pub value: T }`.
  - Hook builder: `reads(&Collection<T>)`, `writes(&Collection<T>)`
    (any scope; both carry `T::shape()`); `reads_directive(&str)`,
    `reads_role(&str)` (patterns allowed), `writes_directive(&str)`,
    `writes_role(&str)` (these make a document hook `Rewrite`, as
    `writes_custom` does); `writes_all_nodes()` (`{"node": "*"}`,
    `Rewrite`). Removed: `PerDocument`, `Whole`, `ExportHandle`,
    `reads_export`, `writes_export`, `reads_any`, `writes_any`.
    `Hook::decl()` always emits `reads` and `writes` (empty lists when
    none). `check_decl` rejects a render capability item that is not a
    collection, and `"*"` in a non-`node` item.
  - Outputs: `DocumentOutput::add<T>(&mut self, c: &Collection<T>,
    value: T) -> PluginResult<()>` and the same on `ProjectOutput`;
    `ProjectOutput::file` removed (write `FILES`); `add_value(&mut self,
    name: &str, value: Value)` for the value-based bindings. Adding to a
    collection the hook did not declare is a `PluginError` naming it.
  - `Context::entries<T>(&self, c: &Collection<T>) ->
    PluginResult<Arc<Vec<EntryOf<T>>>>` (replaces `read`);
    `Context::entries_value(&self, name: &str)`;
    `Context::is_unread<T>(&self, c: &Collection<T>) -> bool` (from
    `initialized`); `Context::stash(&self) -> &Stash`.
  - `pub struct Stash` with `pub fn write(&self, path: &str, bytes:
    &[u8]) -> PluginResult<File>` (relative path; rejects `..` and
    absolute paths; creates directories) and `pub fn read(&self, file:
    &File) -> PluginResult<Vec<u8>>` (stash paths of other plugins come
    absolute from the host, Task 9; bytes return as-is).
  - `Parser` gains `fn builtins(&self) -> Builtins { Builtins::default() }`,
    emitted in `ParseCapability.builtins`.
  - `Renderer` gains `fn reads(&self) -> Vec<Data> { vec![] }` and
    `fn writes(&self) -> Vec<Data> { vec![] }` (built with
    `Data::collection::<T>(&Collection<T>)`, a helper here), and
    `render` returns `RenderResult` whose `entries` it fills with
    `RenderResult::add(&mut self, c, value)` (an extension trait
    `RenderResultExt`).
  - `testing`: `testing::run_hooks(&plugin, &init, documents) ->
    TestRun` (its existing helper, adapted) delivers entries between
    hooks as the host would (stamping `from`, `source`) and exposes
    `TestRun::entries(name) -> Vec<Entry>`.

- [ ] **Step 1: Write the failing tests**

```rust
const ASSETS: Collection<Asset> = Collection::new("html-assets");

#[test]
fn collection_items_carry_their_shape() {
    let decl = Hook::project("css", Stage::Decorate).writes(&ASSETS).decl();
    assert_eq!(serde_json::to_value(&decl.writes).unwrap(),
        json!([{"collection": {"name": "html-assets", "shape": Asset::shape()}}]));
    assert_eq!(decl.reads, vec![]);
}
#[test]
fn adding_to_an_undeclared_collection_fails() { /* ProjectOutput for a hook writing nothing; add(&ASSETS, ..) is Err naming "html-assets" */ }
#[test]
fn role_patterns_in_declarations() { /* reads_role("py:*") -> Data::Role("py:*") */ }
#[test]
fn stash_rejects_escaping_paths() { /* write("../x", ..) is Err; write("i/a.svg", ..) gives File(Stash("i/a.svg")) */ }
#[test]
fn unread_comes_from_initialized() { /* after handling initialized {unread:["html-assets"]}, ctx.is_unread(&ASSETS) */ }
#[tokio::test]
async fn testing_run_stamps_from_and_source() { /* a document hook adds one entry per doc; a project hook reads them: from == plugin name, source == doc source, in source order */ }
```

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-plugin-sdk`
Expected: FAIL.

- [ ] **Step 3: Implement.** Port the SDK's own examples and tests off
  exports; `crates/rpc/examples` unchanged.

- [ ] **Step 4: Run, see them pass**

Run: `cargo test -p lsdocs-plugin-sdk`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(sdk)!: collections, stash and parser built-ins in the hook API"
```

### Task 7: Bindings

**Files:**
- Modify: `crates/plugin-sdk-bindings/src/lib.rs` (`exports` ~308,
  `common` ~426, `DynamicPlugin`)
- Modify: `bindings/python/src/lib.rs`,
  `bindings/python/python/lsdocs_plugin/__init__.py`,
  `bindings/node/src/lib.rs`, `bindings/node/index.js`,
  `bindings/lua/src/lib.rs`
- Test: `bindings/python/tests/test_plugin.py`,
  `bindings/node/test/plugin.test.js`, `bindings/lua/spec/plugin_spec.lua`,
  bindings `mod tests`

**Interfaces:**
- Consumes: Task 6's `add_value`, `entries_value`, `Stash`,
  `is_unread`.
- Produces: in each binding, a hook declaration takes `reads`/`writes`
  as lists of data items in wire form (shapes written by hand, as JSON);
  a hook result's `entries` map; `ctx.entries(name)`,
  `ctx.is_unread(name)`, `ctx.stash.write(path, bytes)` returning the
  `{"stash": path}` value. A declaration without `reads` or `writes` is
  an error at plugin construction, naming the hook.

- [ ] **Step 1: Write the failing tests** (Python shown; Node and Lua
  mirror it)

```python
def test_collection_round_trip():
    p = Plugin("t", "0.1.0")
    shape = {"record": {"n": "integer"}}
    @p.hook("count", scope="document", stage="resolve", reads=[], writes=[{"collection": {"name": "counts", "shape": shape}}])
    def count(doc, ctx): return {"entries": {"counts": [{"n": len(doc["children"])}]}}
    @p.hook("sum", scope="project", stage="resolve", reads=[{"collection": {"name": "counts", "shape": shape}}], writes=[])
    def total(ctx): return {"diagnostics": [{"severity": "info", "message": str(sum(e["value"]["n"] for e in ctx.entries("counts")))}]}
    run = testing.run_hooks(p, init(), [doc("a.md", 2), doc("b.md", 3)])
    assert run.diagnostics[-1]["message"] == "5"

def test_missing_writes_is_an_error(): ...
```

- [ ] **Step 2: Run, see them fail**

Run: `nur test` (it runs the Rust, Python, Node and Lua suites)
Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run, see them pass; `nur ci`; push; PR**

```bash
nur bump lsdocs-protocol && nur ci
git commit -am "feat(bindings)!: collections and required declarations" && git push -u origin feat/collections
```

PR title: `feat(sdk)!: collections, typed syntax items and parser built-ins`.

---

## Phase 3: lsdocs

`nur link` the doctree, protocol and SDK checkouts while developing.

### Task 8: Definitions over parser built-ins (lsdocs-runtime)

**Files:**
- Modify: `crates/runtime/src/definitions.rs` (`Definer` ~20, `Resolved`
  ~31, `DefinitionError` ~50, `Collector` ~107-180, `resolve` ~182)
- Modify: `crates/runtime/src/plugins.rs` (`syntax()` ~172, building the
  definers)
- Test: `crates/runtime/src/definitions.rs` (`mod tests`)

**Interfaces:**
- Consumes: Task 2's `Builtins`.
- Produces:
  - `Definer` gains `builtins: Option<&'a Builtins>` (a parser's).
  - Resolution, exactly the spec's rules 1-5 (Definitions and
    overrides): built-ins of every parser form the base layer whatever
    their config position; a plugin definition of a name already
    defined (built-in or an earlier plugin) without `override` (own or
    forced by `lsdocs.toml`) is
    `DefinitionError::Redefined { name, kind, earlier: Origin, later: String }`
    where `pub enum Origin { Builtin { parsers: Vec<String> }, Plugin(String) }`;
    the last override in config order wins.
  - `Resolved.replaced: Vec<Replacement>` with `pub struct Replacement {
    pub kind: &'static str, pub name: String, pub by: String, pub
    replaced: Origin }`; the host logs each at `info` as
    `"<by> overrides `<name>` (<origin>)"` (`rst built-in`,
    `rst, myst built-in`, or the plugin name).
  - `Resolved.syntax` still holds only plugin definitions (what parsers
    receive); a built-in no plugin overrides is not sent.
  - Remove the "shared node overrides are noted quietly" special case
    and its test (apidoc's override goes with apidoc's port).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn redefining_a_builtin_without_override_is_an_error() {
    let rst = builtins(&["note"], &[]);
    let err = resolve(&[parser("rst", &rst), definer("extras", defines_directive("note", false))]).unwrap_err();
    assert!(matches!(err, DefinitionError::Redefined { ref name, earlier: Origin::Builtin { .. }, .. } if name == "note"));
}
#[test]
fn override_of_one_parsers_builtin() {
    let rst = builtins(&["note"], &[]);
    let r = resolve(&[parser("rst", &rst), parser("myst", &Builtins::default()), definer("extras", defines_directive("note", true))]).unwrap();
    assert_eq!(r.replaced[0].by, "extras");
    assert!(r.syntax.directives.iter().any(|d| d.name == "note"));
}
#[test]
fn builtins_are_the_base_whatever_the_config_order() { /* extras listed before rst, no override: still an error */ }
#[test]
fn two_parsers_building_in_one_name_is_not_a_clash() { /* rst and myst both build in "note": Ok */ }
#[test]
fn project_forced_override_replaces_a_builtin() { /* overrides = [{directive="note"}] */ }
```

Keep the existing tests that still apply (`last_override_wins`,
`role_name_beats_pattern`, `two_patterns_for_one_domain_clash`, ...).

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-runtime definitions`
Expected: FAIL.

- [ ] **Step 3: Implement**; log `replaced` in `plugins.rs` where the
  winner is logged today.

- [ ] **Step 4: Run, see them pass**

Run: `cargo test -p lsdocs-runtime definitions`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(runtime)!: resolve definitions over parser built-ins"
```

### Task 9: Collections in the graph and the scheduler

**Files:**
- Create: `crates/runtime/src/collections.rs`
- Modify: `crates/runtime/src/graph.rs` (`overlap` ~233, `build_graph`
  ~313: data matching and the export rules), `crates/runtime/src/lib.rs`
- Modify: `crates/runtime/src/plugin.rs` (`hook_wants` ~441 via
  `kind_matches`, `send_export` ~520 becomes `send_collection`,
  `initialized` with params, `InitializeParams.stash`)
- Modify: `crates/host/src/schedule.rs` (`names_export` ~341, export
  merging and delivery ~938-1083, `key_extra` ~714)
- Modify: `crates/host/src/cache.rs` (stash directory under `DIR`)
- Test: `crates/runtime/src/collections.rs`, `crates/runtime/src/graph.rs`,
  `crates/host/src/schedule.rs` (`mod tests`)

**Interfaces:**
- Consumes: Tasks 2-3 (protocol), Task 6 (SDK, for the test plugins).
- Produces:
  - `pub struct CollectionPlan { pub collections: BTreeMap<String,
    CollectionInfo>, pub warnings: Vec<String> }`,
    `pub struct CollectionInfo { pub readers: Vec<(HookOrRender,
    Shape)>, pub writers: Vec<(HookOrRender, Shape)> }`,
    `pub enum HookOrRender { Hook(HookRef), Render(usize /* plugin */) }`.
  - `pub fn plan_collections(plugins: &[PluginHooks]) ->
    Result<CollectionPlan, CollectionError>`: every reader/writer pair
    checked with `shape::provides`; `CollectionError::Mismatch { name,
    writer: String, reader: String, mismatch: Mismatch }`;
    `CollectionError::Reserved { name, hook }` for a hook writing
    `pages` or reading it outside `assemble`, or reading `files`; a
    warning per collection with writers and no reader (`files` counts as
    read; text exactly `"<plugin> writes `<name>`, which no configured
    plugin reads; its entries are dropped"`).
  - `pub fn unread_for(plan: &CollectionPlan, plugin: &str) ->
    Vec<String>` (sent in `initialized`).
  - `PluginHooks` gains `render: Option<(Vec<Data>, Vec<Data>)>`; render
    readers/writers take part in ordering (a renderer reading a
    collection an `assemble` hook writes is
    `GraphError::RenderReadsAssemble { name, hook }`).
  - `graph.rs`: two hooks overlap when an item of one matches an item
    of the other: node/directive/role by `kind_matches` both ways
    (`"*"` matches every node, directive and role item), metadata and
    collections by name, documents with documents. The data-flow rule's
    export-first pass becomes collection-first. Removed:
    `mixed_export_writers_are_an_error`,
    `two_project_writers_are_an_error`, `undeclared_hooks_run_in_config_order`,
    the `any` handling.
  - Scheduler: per collection, entries gathered as `Entry { from:
    plugin.name (initialize result's), source, value }`, ordered by
    writing hook's graph order, then source order, then result order;
    an entry is checked with `shape::check` against the writer's declared
    shape (dropped with a warning `"<hook> wrote an entry to `<name>`
    that does not fit its shape: <mismatch>"` otherwise); an entry for
    an undeclared collection is dropped with the warning `"<hook> wrote
    to `<name>` without declaring it"`; entries for unread collections
    are dropped silently. Delivery: before a plugin's first reader runs,
    `collection` with entries `project`ed to that reader's shape (one
    request per distinct shape per plugin). A file value whose content
    is `{"stash": p}` is rewritten to the writer's absolute stash path
    before delivery to another plugin. A collection nobody writes is
    complete at once and delivered as `[]`.
  - Stash: `.lsdocs-cache/stash/<plugin name>/`, created at start,
    sent as `InitializeParams.stash`; never cleared by the host except
    with the cache. Cache keys: `key_extra` covers each read
    collection's digest (as exports today) plus the bytes of every
    `file` value in it.

- [ ] **Step 1: Write the failing tests**

`collections.rs`:

```rust
#[test]
fn mismatch_names_both_plugins_and_the_field() { /* reader {path,kind}, writer {path}: Err Mismatch, path "record.kind" */ }
#[test]
fn unread_collection_warns_once() { /* writer only: one warning with the exact text; unread_for(plugin) == ["html-assets"] */ }
#[test]
fn files_is_always_read() { /* writer of files only: no warning */ }
#[test]
fn pages_is_reserved() { /* a hook writing pages: Err Reserved */ }
```

`graph.rs`:

```rust
#[test]
fn star_relates_to_every_node_writer() { /* writes node:* vs reads role:py:func: ordered */ }
#[test]
fn role_pattern_relates_to_named_role() { /* reads role:py:* vs writes role:py:func: ordered; vs role:cpp:x: unordered */ }
#[test]
fn collection_writer_before_reader() { /* doc hook writes c, project hook reads c: ordered, no error even with a second project writer */ }
#[test]
fn render_reading_an_assemble_collection_is_an_error() { ... }
```

`schedule.rs` (tokio tests with in-process SDK plugins):

```rust
async fn entries_are_projected_per_reader()       // Review Focus 1
async fn unwritten_collection_is_empty()          // Review Focus 2
async fn entries_are_stamped_and_ordered()        // from/source, source order, two writers in graph order
async fn undeclared_entries_are_dropped_with_a_warning()
async fn misshapen_entries_are_dropped_with_a_warning()
async fn stash_files_survive_cached_results()     // Review Focus 5: run_cached twice; second run hits the cache, reader still gets readable bytes; editing the stash file changes the reader's key
```

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-runtime && cargo test -p lsdocs-host schedule`
Expected: FAIL.

- [ ] **Step 3: Implement**, porting the host's own test plugins and
  `crates/cli/tests/plugins` off exports.

- [ ] **Step 4: Run, see them pass**

Run: `cargo test -p lsdocs-runtime && cargo test -p lsdocs-host`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(host)!: collections in the graph and the scheduler"
```

### Task 10: Render, `pages`, `files` and unhandled syntax nodes

**Files:**
- Modify: `crates/host/src/lib.rs` (`run_pipeline` ~443-725: pages
  ~579-660, assemble ~662, file writing ~690-730; module docs ~1-40)
- Modify: `crates/host/src/normalize.rs` (beside `pending_references`
  ~186: `unhandled_syntax`)
- Test: `crates/host/src/lib.rs` and `normalize.rs` (`mod tests`),
  `crates/cli/tests/build.rs`

**Interfaces:**
- Consumes: Task 9's plan, delivery and entry gathering.
- Produces:
  - Render: the renderer's read collections are delivered before its
    first `render`; `RenderResult.entries` gathered like a hook's
    (stamped with the page's `source`).
  - `pages`: after render, the host writes one `pages` entry per page
    (`RenderedPage`), only if some hook reads `pages`.
  - `files`: every `files` entry from any hook or renderer, written at
    the end. A path taken twice (two entries, or an entry and a page or
    copied file) is an `error` diagnostic `"`<path>` is written by both
    <a> and <b>"` (code `output-path-clash`) and fails the build;
    unsafe paths are already rejected by the shape check.
  - `pub(crate) fn unhandled_syntax(doc: &mut Document) -> Vec<Diagnostic>`:
    replaces each remaining `directive`/`role` node by its children
    with a `warning`, codes `unhandled-directive` / `unhandled-role`,
    message `"no plugin handles the directive `<name>`"` (role
    likewise), run where `pending_references` runs today, after it.

- [ ] **Step 1: Write the failing tests**

```rust
async fn files_path_clash_names_both_writers()   // Review Focus 3; replaces two_plugins_writing_one_output_file_is_an_error
async fn files_from_a_decorate_hook_are_written() // a pre-render hook writes files; the file is in the output
async fn renderer_reads_a_collection()           // a decorate hook writes html-assets; the test renderer's output lists it
#[test] fn unhandled_directive_is_unwrapped_with_a_warning()
#[test] fn unhandled_role_is_unwrapped_with_a_warning()
```

Update `output_files_from_a_plugin_that_does_not_render` and
`the_renderer_writes_its_files_first` to the `files` collection (the
second becomes: the renderer's pages are placed first, so a `files`
entry on a page's path is the clash error).

- [ ] **Step 2: Run, see them fail**

Run: `cargo test -p lsdocs-host`
Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run, see them pass**

Run: `cargo test -p lsdocs-host && cargo test -p lsdocs --test build`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git commit -am "feat(host)!: files and pages collections, unhandled syntax nodes"
```

### Task 11: `lsdocs shapes`, `--graph` and lsdocs docs

**Files:**
- Modify: `crates/cli/src/main.rs` (`Commands` ~35, beside
  `print_graph` ~292)
- Modify: `crates/runtime/src/graph.rs` (`render` ~180: label
  collection items `collection:<name>`, directive and role items as
  `directive:<n>` / `role:<n>`)
- Modify: `README.md` and any `docs/` in lsdocs that mention exports or
  `any`
- Test: `crates/cli/tests/build.rs`

**Interfaces:**
- Produces: `lsdocs shapes [--config <path>] [--rust]`: starts the
  plugins and prints, per collection in name order, its writers and
  readers (`plugin/hook`, or `plugin (render)`) and each one's shape as
  one-line JSON; with `--rust`, a `#[derive(Shape)]` struct per distinct
  shape. Exit code 1 and the error if `plan_collections` fails.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn shapes_lists_writers_readers_and_shapes() {
    // a test site with one writer and one reader of `counts`
    let out = lsdocs(&["shapes", "--config", site]).output();
    assert!(stdout.contains("counts\n  writes: t/count {\"record\":{\"n\":\"integer\"}}\n  reads:  t/sum {\"record\":{\"n\":\"integer\"}}"));
}
```

- [ ] **Step 2: Run, see it fail; implement; run, see it pass**

Run: `cargo test -p lsdocs --test build shapes`
Expected: FAIL, then PASS.

- [ ] **Step 3: Commit and push** (the PR waits for the plugin ports;
  its sample-site job needs them)

```bash
git commit -am "feat(cli): lsdocs shapes" && git push -u origin feat/collections
```

PR title: `feat(host)!: collections, typed syntax nodes and parser built-ins`.

---

## Phase 4: the parsers

### Task 12 (lsdocs-rst, then lsdocs-markdown): built-ins and syntax nodes

**Files:**
- lsdocs-rst: `crates/parser-rst/src/lib.rs` (parser setup ~180-210,
  capabilities), `crates/parser-rst/src/convert.rs` (`directive` ~789,
  role conversion ~966), `crates/parser-rst/src/tests.rs`
- lsdocs-markdown: `crates/parser-myst/src/lib.rs`,
  `crates/parser-myst/src/convert.rs` (directives ~290-300, `DirectiveArgument`
  ~304, roles ~320), its tests; `crates/parser-markdown` declares none

**Interfaces:**
- Consumes: Task 1's nodes, Task 6's `Parser::builtins`.
- Produces:
  - parser-rst `builtins()`: every name its `lsdocs_rst` standard set
    handles (`crates/rst/src/parser/directives/standard.rs` ~105-340 and
    the aliases at `directives/mod.rs` ~221-223; roles from
    `crates/rst/src/parser/roles.rs` ~13-30), with declarations matching
    their arguments and options. Generate the list from the same match
    arms (one `pub const STANDARD_DIRECTIVES: &[...]` in `lsdocs_rst`
    used by both the dispatcher and `builtins()`) so they cannot drift.
  - parser-myst `builtins()`: `eval-rst` (the only directive it builds
    in) and no roles.
  - Syntax nodes: a plugin-defined (or unknown) directive becomes
    `Node::Directive` with `argument`, `options`, `content`, children
    (an inline argument's `directive_argument` stays the first child, as
    a `custom` node); a role becomes `Node::Role { name, text, children:
    [text] }`. No parser makes `custom:role` or a `custom` node named
    after a directive any more.

- [ ] **Step 1: Update the tests first**: every assertion on
  `Custom { kind: "role" | <directive name> }` becomes `Role` /
  `Directive`; add `builtins_list_the_standard_directives` (rst: contains
  `note`, `code-block`, `figure`, `include`, `table`, and the roles
  `sub`, `sup`, `code`) and `myst_builds_in_eval_rst`.

- [ ] **Step 2: Run, see them fail**

Run: `nur test`
Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run, see them pass; CI; push**

```bash
nur bump lsdocs-plugin-sdk && nur ci
git commit -am "refactor!: declare built-ins, make directive and role nodes" && git push -u origin refactor/collections
```

---

## Phase 5: port the plugins

One repository at a time (attach it with `add_repo`), branch
`refactor/collections`, PR title `refactor!: collections and typed
syntax items`. Order: transform-toc, transform-highlight, transform-nav,
transform-links, extras, sphinx-addons, ext-ref (ext-ref, ext-links),
render-html, apidoc (apidoc-plugin), then apidoc-python, -typescript,
-rust, -clang.

### Task 13 (once per repository): Port to collections

**Interfaces:**
- Consumes: Task 6's API, Task 12's parsers.
- Produces: per repository, the changes in this table, plus: every hook
  declares `reads` and `writes`; every `custom:role` read becomes
  `reads_role(<name or domain:*>)`; every `custom:<directive>` read of a
  parsed directive becomes `reads_directive(<name>)`; every export
  becomes a `Collection` with a derived entry type; definitions that
  replace a parser built-in gain `override: true` (Task 8 reports any
  missed one as a startup error).

| Repository | Changes beyond the common ones |
|---|---|
| transform-toc, transform-highlight | Common only. |
| transform-nav | Exports `entries`, `headings`, `tree` become collections. |
| transform-links | Becomes the resolver: defines and reads `link-targets` (`{domain, kind, name, target: Target, title: Option<Inline>, priority: Option<i64>}`), reads `pending_reference`, resolves local targets first then external, by `priority` within each. Its own `collect` writes `link-targets` instead of export `pages`/`index`. |
| extras | `expand` reads its directives as `directive` items. |
| sphinx-addons | `apply` writes `{"node": "*"}` (plus any metadata keys it sets) instead of `any`; `doc`/`ref` roles become `pending_reference`s; it writes `link-targets` for labels and documents instead of resolving them. |
| ext-ref | `objects` writes `link-targets` (external `target.url`); `apply` and its `after(...)` rules are removed; `files` (assemble) writes `files`. ext-links reads its roles as `role` items. |
| render-html | Reads `html-assets` (`{path: OutputPath, kind: AssetKind}`, `AssetKind` = `css` / `js`) in its render capability and links each from every page, in entry order; its assemble `files` hook writes `files`; drops the `api-item` special case only if apidoc's per-language kinds land in the same release (otherwise leave it). |
| apidoc and languages | `apply` writes `{"node": "*"}`; `collect`/`generate`/`index` exports become collections; each language turns its roles into `pending_reference`s and writes `link-targets`. |

- [ ] **Step 1: Write the declaration test**: `declares_hooks` asserts
  the plugin's full `capabilities().hooks` and `defines` (as in the last
  migration), updated to the new items.

- [ ] **Step 2: Port; existing tests pass unchanged except declaration
  and export-name assertions**

Run: `nur test`
Expected: PASS.

- [ ] **Step 3: Check the sample site in lsdocs**

Run (in lsdocs, on `feat/collections`): `nur link ../<repo>; cargo test -p lsdocs --test sample_site; lsdocs build --graph --config tests/site/lsdocs.toml; lsdocs shapes --config tests/site/lsdocs.toml`
Expected: PASS with no snapshot change, and `shapes` shows no unread
collection except ones the site does not use. A snapshot change: stop
and ask before accepting it.

- [ ] **Step 4: Bump, CI, commit, push**

```bash
nur bump lsdocs-plugin-sdk && nur ci
git add -A && git commit -m "refactor!: collections and typed syntax items" && git push -u origin refactor/collections
```

After the last port: in lsdocs, `nur bump` every plugin pin, drop any
test overrides in `crates/cli/tests/ext_ref.rs` that the new
resolver makes unnecessary, run `nur ci` and `nur sample`, and push
`feat/collections`.

---

## Phase 6: the hosted docs (lsdocs.github.io)

The site still describes protocol `1.0-rc.1` (`transform/each`,
`Transformer`, `@plugin.read`). This phase brings it to rc.3, covering
the hook graph (rc.2) as well as this plan.

### Task 14: Update the hosted docs

**Files:**
- Modify: `docs/content/reference/protocol.md` (version, methods table,
  capabilities table: hooks, collections, built-ins, stash)
- Modify: `docs/content/reference/document-tree.md` (`directive` and
  `role` nodes; `custom` only for plugin nodes; lines ~55-83)
- Modify: `docs/content/authoring/index.md` (the build as stages and a
  hook graph; collections as the way plugins share data; the icon flow
  as the example), `authoring/rust.md` (hook builder, `Collection<T>`,
  `#[derive(Shape)]`, stash, testing), `authoring/python.md`,
  `authoring/node.md`, `authoring/other-languages.md` (`1.0-rc.3`, a
  declared hook and a collection item in wire form)
- Modify: `docs/content/plugins/index.md` (per plugin: the collections it
  writes and reads, and their shapes, from `lsdocs shapes` on the sample
  site; transform-links as the reference resolver; render-html's
  `html-assets`)
- Modify: `docs/content/guide/configuration.md` (`overrides` and the
  override rules over built-ins; the unread-collection warning)

- [ ] **Step 1: Write each page against the merged code.** Every code
  sample is copied from a compiling example (the SDK's tests or a
  first-party plugin), not written fresh.

- [ ] **Step 2: Check no stale term remains**

Run: `grep -rn -E 'transform/(each|all)|Transformer|render_all|@plugin\.(read|transform)|rc\.1|rc\.2|\bexport' docs/content`
Expected: no match.

- [ ] **Step 3: Build the site and check links**

Run: `nur ci`
Expected: PASS (it builds the site with the pinned lsdocs).

- [ ] **Step 4: Commit, push, PR**

```bash
git commit -am "docs: protocol 1.0-rc.3: hook graph, collections and typed syntax nodes" && git push -u origin docs/collections
```

Merge after lsdocs's PR, with its pin bumped to that merge.

## Not in this plan

- Every configured renderer renders (lsdocs/lsdocs#32), apidoc node
  kinds per language, settings-dependent hooks (lsdocs-plugin-sdk#47),
  the default language (lsdocs/lsdocs#51): decided, tracked in their
  issues.
- An icon plugin (lsdocs-extras#8, #9, #10, lsdocs-render-html#13, #16):
  builds on this plan's collections and stash; its own design.
- What each stage promises (the proposal's Open section).
- Closing as not planned the instance issues the proposal lists under
  Kept (lsdocs-transform-links#20, lsdocs-sphinx-addons#28,
  lsdocs-ext-ref#21, lsdocs-apidoc#22, part of lsdocs-transform-nav#14):
  ask the user before closing.
