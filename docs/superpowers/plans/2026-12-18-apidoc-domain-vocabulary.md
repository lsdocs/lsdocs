# Apidoc Domain Vocabularies Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each apidoc language declares its own directives, roles and aliases from one vocabulary; transform-links learns roles from a `link-roles` collection instead of a Sphinx table; one apidoc-clang plugin hosts C and C++, and C++ references fall back to C.

**Architecture:** lsdocs-apidoc's `Language` trait gets a `vocabulary()` that the framework turns into every directive, role and `link-roles` entry. A plugin hosts a family of languages (one, or C and C++) with one extraction, one set of hooks and one index, so fallback domains resolve inside the plugin. transform-links reads `link-roles` (written by apidoc, ext-ref and sphinx-addons) and drops its table. apidoc-clang becomes one family: a header's language comes from its extension or a per-path setting, names drop the header, and `extern "C"` items are also C targets.

**Tech Stack:** Rust 2024, lsdocs-plugin-sdk, nur tasks (`mise exec -- nur ci`), libclang (apidoc-clang).

**Spec:** `docs/superpowers/specs/2026-12-18-apidoc-domain-vocabulary-design.md` (lsdocs)

## Global Constraints

- No doctree change: `pending_reference` keeps its fields.
- Directive names are hyphenated real words; role names keep each language's terse names.
- An alias exists only where it behaves exactly like its canonical name; `cpp:namespace` has no Sphinx alias.
- The framework adds no directive or role a vocabulary does not declare (no generic `module`, `currentmodule`, `auto`).
- `link-targets` `kind` is the construct's object type: Sphinx's where Sphinx has one, else the construct name.
- Entries of `link-roles` for one `(domain, role)` are united: `kinds` together, `domains` in order of first appearance.
- Only `std:any` takes every kind of every domain.
- No migration notes in docs; breaking changes go in PR bodies.
- Fallback domains are domains of the same plugin; no plugin reads another apidoc plugin's index.
- Header languages: `.h` is `c`; `.hh`, `.hpp`, `.hxx`, `.h++`, `.ipp`, `.tpp` are `cpp`; `extensions` overrides per extension; a `paths` entry's `language` wins over `extensions`.
- Each repo's work is on a branch `feat/domain-vocabulary`; tier 2 builds against tier 1 with `nur link ../<repo>` and undoes it with `nur unlink <repo>` (never a bare `nur unlink`).
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

- A page using an old Sphinx name that is not an alias (`cpp:namespace` as a scope setter, `py:auto`): it gets an unknown-directive diagnostic, not silent output. Test: Task 2 `undeclared_names_are_not_directives`.
- A domain alias page (`js:func` with the TypeScript plugin) resolves to `ts` items and still reaches a Sphinx JS inventory. Test: Task 4 `alias_domain_searches_target_then_own`, Task 9 `js_func_reaches_a_js_inventory_with_ts_configured`.
- A C++ reference to a name in both `cpp` and `c` links the C++ item, never the C one, on written and generated pages. Test: Task 12 `own_domain_wins_over_fallback`, `generated_page_falls_back_within_family`.
- A scope construct with content followed by siblings: the siblings are outside it. Test: Task 2 `scope_with_content_ends_with_the_block`.
- Two plugins writing `link-roles` for one role with different kinds: the union applies regardless of order. Test: Task 4 `entries_for_one_role_unite`.

---

## Tier 1

### Task 1: The vocabulary and the syntax built from it (lsdocs-apidoc)

**Files:**
- Create: `crates/apidoc-plugin/src/vocabulary.rs`
- Modify: `crates/apidoc-plugin/src/lib.rs` (`Language`, `defines`, `syntax`, `plugin`), `crates/apidoc/src/model.rs` (`Item`), `crates/apidoc/src/index.rs` (`Entry`, `Index::resolve`)
- Test: `crates/apidoc-plugin/src/tests.rs`

**Interfaces:**
- Produces (re-exported from `lsdocs_apidoc_plugin`):

```rust
pub struct Vocabulary {
    pub constructs: Vec<Construct>,
    pub scope_directive: Option<String>, // "current-module"
    pub roles: Vec<RoleDecl>,
    pub aliases: Vec<Alias>,
    pub domain_alias: Option<String>,    // "js"
    pub fallback: Vec<String>,           // ["c"]
}
pub struct Construct { pub name: String, pub kind: ItemKind, pub object_type: String, pub auto: bool, pub scope: ScopeKind }
pub enum ScopeKind { None, Names, Page } // Page: a header (documents, sets no scope)
pub struct RoleDecl { pub name: String, pub takes: Vec<String> } // object types; empty: any
pub struct Alias { pub name: String, pub canonical: String, pub of: AliasOf }
pub enum AliasOf { Directive, Role }
impl Construct { pub fn new(name: &str, kind: ItemKind, object_type: &str) -> Self; pub fn scope(self, s: ScopeKind) -> Self; pub fn no_auto(self) -> Self }
impl RoleDecl { pub fn new(name: &str, takes: &[&str]) -> Self }
impl Alias { pub fn directive(name: &str, canonical: &str) -> Self; pub fn role(name: &str, canonical: &str) -> Self }
pub fn object_type(language: &impl Language, kind: &ItemKind, construct: Option<&str>) -> String;
```

- `Language`: `objects()` and `roles()` removed; `fn vocabulary(&self) -> Vocabulary;` required; `describe(&self, construct: &Construct, signature: &str, scope: &[String]) -> Option<Item>` (default sets `item.construct = Some(construct.name)`).
- `Item.construct: Option<String>` (serde: skip if none). `Entry.object_type: String` (set when indexed, from `object_type`). `Index::resolve(&self, domain: &str, name: &str, scope: &[String], accept: &dyn Fn(&Entry) -> bool) -> Resolved<'_>`.
- `object_type` lookup: the construct named `construct`; else the first construct of `kind`; else `kind.objtype(language.domain())`. `ItemKind::objtype`'s `js` branches also match `ts`. `primary` still declares each role (and role alias) unprefixed.

- [ ] **Step 1: Write the failing tests** in `tests.rs`, with a test language (`domain` `"tl"`, `domain_alias` `Some("tla")`, constructs `module` (Names), `class`, `class-method` (Method, `"classmethod"`), `header` (Page, `no_auto`), scope directive `current-module`, roles `func` takes `["function", "classmethod"]`, alias directive `classmethod` → `class-method`, alias role `meth` → `func`):
  - `declares_exactly_the_vocabulary`: directive names are exactly `tl:module`, `tl:auto-module`, `tl:class`, `tl:auto-class`, `tl:class-method`, `tl:auto-class-method`, `tl:header`, `tl:current-module`, `tl:classmethod`, and the same under `tla:`; role names are `tl:func`, `tl:meth`, `tla:func`, `tla:meth`. No `tl:auto`, `tl:currentmodule`.
  - `aliases_name_their_canonical`: `tl:classmethod`'s description contains `` `tl:class-method` ``.
  - `object_type_prefers_construct`: `object_type(&tl, &ItemKind::Method, Some("class-method")) == "classmethod"`; `(Method, None) == "classmethod"` (first construct of the kind); `(Package, None) == "module"`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin declares_exactly` — Expected: FAIL to compile (`vocabulary` missing).
- [ ] **Step 3: Implement** `vocabulary.rs`, the trait change, `syntax()`/`defines()` from the vocabulary (describe directives keep today's `noindex`/`module` options; `auto-*` keep `no-members`; aliases declared as their own directives and roles with description ``Alias of `<domain>:<canonical>`.``), `Item.construct`, `Entry.object_type`, `Index::resolve`'s `accept`. Port the framework's own tests to the test language; delete those about `module`/`currentmodule`/`auto`.
- [ ] **Step 4: Run** `mise exec -- nur ci` — Expected: PASS.
- [ ] **Step 5: Commit** `feat: declare each domain's syntax from a vocabulary`.

### Task 2: Directive behavior from the vocabulary (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc-plugin/src/domain.rs` (`Directive`, `directive`, `described`, `expand`, `apply`)
- Test: `crates/apidoc-plugin/src/tests.rs`

**Interfaces:**
- Consumes: Task 1's `Vocabulary`, `Construct`, `ScopeKind`, `Alias`.
- Produces: `enum Directive { Describe(Construct), Auto(Construct), SetScope }`; `directive()` accepts the domain and its `domain_alias` prefix and resolves aliases to their canonical construct.

- [ ] **Step 1: Write the failing tests** (test language from Task 1):
  - `alias_directive_behaves_as_canonical`: `tl:classmethod:: m()` under `tl:class:: C` yields the same `api-item` (path `["C","m"]`, construct `class-method`) as `tl:class-method:: m()`.
  - `domain_alias_prefix_works`: `tla:class:: C` describes `C` in domain `tl` (anchor `tl.C`).
  - `scope_with_content_ends_with_the_block`: `tl:module:: a` with content `tl:class:: X`, then a sibling `tl:class:: Y` after the block → paths `["a","X"]` and `["Y"]`.
  - `scope_without_content_lasts`: `tl:module:: a` (no content), then `tl:class:: Y` → `["a","Y"]`; `tl:current-module:: b` then `tl:class:: Z` → `["b","Z"]` with no target for `b`.
  - `page_scope_sets_no_scope`: `tl:header:: foo.h` with content `tl:class:: X` → `X` has path `["X"]`; `foo.h` gets an object target.
  - `auto_checks_construct_then_kind`: `tl:auto-class-method:: C.m` on a generated method whose construct is `class-method` renders; on a plain method (construct `None`, kind `Method`) renders; on a class warns `tl:auto-class-method: "C" is a class, not a class-method`.
  - `undeclared_names_are_not_directives`: `tl:auto:: C` and `tl:currentmodule:: a` are left as unknown directives (no expansion).
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin scope_with_content` — Expected: FAIL.
- [ ] **Step 3: Implement** the dispatch and scope rules; `described()` follows the same rules so `collect` and `apply` agree.
- [ ] **Step 4: Run** `mise exec -- nur ci` — Expected: PASS.
- [ ] **Step 5: Commit** `feat: directives behave as the vocabulary declares`.

### Task 3: Link targets, `link-roles` and the fallback lookup (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc-plugin/src/lib.rs` (`link_target`, `plugin`, `Generate`, `Apply`), `crates/apidoc-plugin/src/domain.rs` (`role`)
- Test: `crates/apidoc-plugin/src/tests.rs`

**Interfaces:**
- Produces, in `lib.rs` (same shape as transform-links' in Task 4):

```rust
pub const LINK_ROLES: Collection<LinkRoleEntry> = Collection::new("link-roles");
pub struct LinkRoleEntry { pub domain: String, pub role: String, pub kinds: Vec<String>, pub domains: Vec<String> }
```

- `generate` writes one `LinkRoleEntry` per declared role and role alias: `domains` = `[domain] + fallback`; for the domain alias, `(alias, role)` with `domains` = `[domain, alias] + fallback`. `link_target` uses `entry.object_type`.
- `apply` reads `apidoc-<f>-index` for each fallback `f` (declared reads at plugin build); a role that misses its own index tries each fallback's index in order before leaving a `pending_reference`. (Superseded by Task 12: the fallback moves inside a family's own index.)

- [ ] **Step 1: Write the failing tests:**
  - `link_roles_entries`: the test language with `fallback: ["c"]` writes `{domain:"tl", role:"func", kinds:["function","classmethod"], domains:["tl","c"]}` and `{domain:"tla", role:"func", kinds:[...], domains:["tl","tla","c"]}`, and the same for `meth`.
  - `link_target_kind_is_object_type`: a generated method with construct `class-method` gets `kind: "classmethod"`.
  - `role_falls_back_to_c_index`: with an `apidoc-c-index` holding function `add` on page `api/c/foo`, `:tl:func:`add`` becomes a link to `api/c/foo#c.add`, not a `pending_reference`.
  - `own_domain_wins_over_fallback`: with `add` in both indexes, the link goes to the `tl` item.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin link_roles_entries` — Expected: FAIL.
- [ ] **Step 3: Implement.** The role's `accept` is `|e| takes.is_empty() || takes.contains(&e.object_type)`.
- [ ] **Step 4: Run** `mise exec -- nur ci` — Expected: PASS.
- [ ] **Step 5: Commit** `feat: publish link roles and fall back to other domains`. Update the crate docs (`lib.rs` header) to describe vocabularies, `link-roles` and fallback in the same commit.

### Task 4: Resolve from `link-roles` (lsdocs-transform-links)

**Files:**
- Modify: `crates/transform-links/src/resolve.rs` (`TABLE` removed, `takes`, `Targets`, `Resolve`), `crates/transform-links/src/lib.rs` (hook reads, crate docs, `README.md` section on resolution)
- Test: `crates/transform-links/src/resolve.rs` tests

**Interfaces:**
- Produces: `pub const LINK_ROLES: Collection<LinkRoleEntry>` and `pub struct LinkRoleEntry { domain, role, kinds, domains }` (as Task 3), re-exported from the crate root. `const STD_ROLES: &[(&str, &[&str])]` = `ref: [label]`, `numref: [label]`, `keyword: [keyword, label]`, `option: [cmdoption, option]`, merged as `std` entries.
- Resolution of `(domain, role)`: united entry → for each domain in `domains`, today's scope and locality rules with entries of `kinds`; no entry → kind == role in `[domain]`; `(std, any)` → every kind of every domain.

- [ ] **Step 1: Write the failing tests:**
  - `entries_for_one_role_unite`: entries `py/func [function] [py]` and `py/func [method] [py]` in either order → `:py:func:` resolves a `method` target.
  - `alias_domain_searches_target_then_own`: entry `js/func [function] [ts, js]`; targets `ts function f` and `js function g` → `js:func f` and `js:func g` both resolve; with both named `f`, the `ts` one wins.
  - `fallback_domain_order`: entry `cpp/func [function] [cpp, c]`; only `c function add` exists → resolves.
  - `no_entry_matches_role_name`: no entry; target `py method m` → `py:method m` resolves, `py:func m` does not.
  - `only_std_any_takes_everything`: `std:any x` reaches a `py class x`; `cpp:any x` with entry `cpp/any [] [cpp, c]` does not reach a `py` target.
  - Port `roles_take_kinds_and_scopes_are_tried_innermost_first` to use entries instead of the table.
- [ ] **Step 2: Run** `cargo test -p lsdocs-transform-links entries_for_one_role` — Expected: FAIL.
- [ ] **Step 3: Implement.** Declare `.reads(&LINK_ROLES)` on `resolve`; build the united map once per run.
- [ ] **Step 4: Run** `mise exec -- nur ci` — Expected: PASS (update the hook-declaration snapshot test for the new read).
- [ ] **Step 5: Commit** `feat!: resolve roles from link-roles; drop the Sphinx table`.

### Task 12: Language families (lsdocs-apidoc)

Numbered 12 so Tasks 1–11 keep their numbers; it belongs to tier 1 and lands on lsdocs-apidoc's `feat/domain-vocabulary` branch (lsdocs-apidoc#35), after Task 3.

**Files:**
- Create: `crates/apidoc-plugin/src/family.rs`
- Modify: `crates/apidoc-plugin/src/lib.rs` (`plugin`, `Options`, `FRAMEWORK_SETTINGS`, `Generate`, `Apply`, crate docs), `crates/apidoc-plugin/src/domain.rs`, `crates/apidoc-plugin/src/render.rs`, `crates/apidoc-plugin/src/vocabulary.rs` (`problems`), `crates/apidoc/src/model.rs` (`Item.domain`), `README.md`
- Test: `crates/apidoc-plugin/src/tests.rs`

**Interfaces:**
- Consumes: Tasks 1–3.
- Produces (re-exported from `lsdocs_apidoc_plugin`):

```rust
pub trait Family: Send + Sync + 'static {
    type Language: Language;
    /// "clang": the plugin is `apidoc-<name>`, its index `apidoc-<name>-index`.
    fn name(&self) -> &str;
    /// One per domain, in declaration order.
    fn languages(&self) -> Vec<Self::Language>;
    /// The package's own settings, besides the framework's.
    fn settings(&self) -> &[(&str, lsdocs_plugin_sdk::config::Kind)];
    /// One extraction for every language; top-level items name their domain.
    fn extract(&self, options: &Value, root: &Path) -> Result<Extracted, String>;
}
pub fn family<F: Family>(family: F, version: &str) -> Plugin;
// unchanged signature: a family of one whose name is the language's domain
pub fn plugin<L: Language>(language: L, version: &str) -> Plugin;
```

- `Item.domain: Option<String>` (serde: skip if none) on top-level items; `None` is the family's first language; members inherit their parent's.
- One index collection, `apidoc-<name>-index`, holding every domain's entries (`Entry.domain` already records it). The cross-plugin `apidoc-<f>-index` reads and `Fallbacks` from Task 3 are removed; a role that misses its own domain tries each fallback domain in the same index, in `apply` and on generated pages (`render.rs` no longer passes `&[]`).
- `Vocabulary::problems` (as a family check, `family_problems(&F) -> Vec<String>`) also reports a fallback naming a domain outside the family.
- Settings: `primary` is a flag in a family of one (unchanged) and a domain name in a family of several (`true` there is an error listing the domains); a table named after a domain overrides `output` and `title` for it (`[cpp] output = "api/cxx"`); `output` defaults to `api/<domain>` per domain.
- The `Language::extract` and `Language::settings` methods stay for a family of one; a `Family` implementation is what multi-language packages write.
- `Family::also_in(&self, item: &Item) -> Vec<(String, Vec<String>)>` (default empty): other domains an item is also indexed and linked under, with its name there (C linkage); same page and anchor.
- `apply` expands every domain's directives, then resolves every domain's roles; `api-scope`, `api-item` and `api-auto` nodes carry their `domain`.

- [ ] **Step 1: Write the failing tests** with a test family `tf` of the existing `Tl` language (domain `tl`, `fallback: ["c"]`) and a minimal `c` language (constructs function; role `func` [function]):
  - `family_declares_every_language`: the plugin is `apidoc-tf`; it declares `c:function`, `c:auto-function`, `tl:...` (Task 1's list) and both domains' roles; it reads and writes `apidoc-tf-index` and no `apidoc-c-index`.
  - `role_falls_back_within_family`: a written page `{tl:func}`add`` with `add` extracted as a `c` function → link to `api/c/<page>#c.add`.
  - `generated_page_falls_back_within_family`: a generated `tl` item whose docstring has `{tl:func}`add`` → the same link, with no transform-links in the run.
  - `own_domain_wins_over_fallback` (ported): `add` in both domains → the `tl` item.
  - `fallback_outside_family_is_a_problem`: a family of `Tl` alone (fallback `c` absent) → `family_problems` names `c`.
  - `primary_names_a_domain`: in `tf`, `primary = "c"` declares unprefixed `func` for `c` only; `primary = true` is a settings error listing `tl` and `c`; a family of one still takes `primary = true`.
  - `output_per_domain`: default pages under `api/tl/` and `api/c/`; `[c] output = "api/cee"` moves only `c`'s.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin family_declares` — Expected: FAIL to compile (`family` missing).
- [ ] **Step 3: Implement** `family.rs`; `plugin()` wraps a language as a family of one; delete Task 3's cross-plugin reads and the `role_falls_back_to_c_index` / `apply_reads_fallback_indexes` tests they replaced.
- [ ] **Step 4: Run** `mise exec -- nur ci` — Expected: PASS.
- [ ] **Step 5: Commit** `feat!: language families share one plugin, index and fallback`. Update the crate docs and README (families, `primary` in a family of several, per-domain tables) in the same commit, and the PR body (#35) for the new breaking changes.

Open the tier 1 PRs (lsdocs-apidoc, lsdocs-transform-links). Tier 2 waits for their merge.

## Tier 2

Each plugin task: replace `objects()`/`roles()` with `vocabulary()`, set `construct` where the extractor knows it, update the declared-syntax snapshot test, update the crate docs (`lib.rs` header) and README domain section, run `mise exec -- nur ci`, commit `feat!: <lang> vocabulary`.

### Task 5: Python vocabulary (lsdocs-apidoc-python)

**Files:** `crates/apidoc-python/src/lib.rs`, `src/extract.rs`, `src/tests.rs`

- Constructs (name, kind, object type): module (Module, module, Names), class (Class, class), exception (Class, exception), function (Function, function), method (Method, method), class-method (Method, classmethod), static-method (Method, staticmethod), property (Property, property), attribute (Field, attribute), variable (Variable, data), constant (Constant, data), type-alias (TypeAlias, type), decorator (Function, function). Scope directive `current-module`.
- Roles: `func` [function, method, classmethod, staticmethod], `class` [class, exception], `exc` [exception, class], `attr` [attribute, property], `data` [data], `const` [data, attribute], `mod` [module], `type` [type], `obj` [].
- Aliases: role `meth`→`func`; directives `currentmodule`→`current-module`, `data`→`variable`, `classmethod`→`class-method`, `staticmethod`→`static-method`, `automodule`→`auto-module`, `autoclass`→`auto-class`, `autoexception`→`auto-exception`, `autofunction`→`auto-function`, `automethod`→`auto-method`, `autoproperty`→`auto-property`, `autoattribute`→`auto-attribute`, `autodata`→`auto-variable`, `autodecorator`→`auto-decorator`.
- Extractor: methods decorated `@classmethod`/`@staticmethod` get construct `class-method`/`static-method`.

- [ ] **Step 1: Failing tests:** `declares_the_python_vocabulary` (snapshot of the names above) and asserts `vocabulary().problems()` is empty; `classmethod_has_its_construct` (generated `C.m` with `@classmethod` → construct `class-method`, link target kind `classmethod`); `py_func_resolves_a_method` (`:py:func:`C.m`` links); `meth_alias_is_func` (`:py:meth:` resolves the same as `:py:func:`).
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-python declares_the_python` — Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `mise exec -- nur ci` — Expected: PASS.
- [ ] **Step 5: Commit.**

### Task 6: Rust vocabulary (lsdocs-apidoc-rust)

**Files:** `crates/apidoc-rust/src/lib.rs`, `src/extract.rs`, `src/tests.rs`

- Constructs: module (Module, module, Names), struct, enum, variant, union, trait (their kinds, object type = name), function (Function, function), method (Method, method), field (Field, field), constant (Constant, constant), static (Variable, static), type-alias (TypeAlias, type), macro (Macro, macro). Scope directive `current-module`.
- Roles (rustdoc's prefixes): `fn` [function, method], `method` [function, method], `mod` [module], `struct`, `enum`, `union`, `trait`, `macro`, `field`, `variant`, `static` (each [its name]), `type` [type, struct, enum, union, trait], `const` [constant], `obj` [].
- Aliases: directive `currentmodule`→`current-module`.
- Extractor: statics get construct `static`.

- [ ] **Step 1: Failing tests:** `declares_the_rust_vocabulary` and asserts `vocabulary().problems()` is empty; `static_is_its_own_construct` (a `pub static X` → link target kind `static`, `:rs:static:`X`` links, `:rs:const:`X`` does not).
- [ ] **Steps 2–5** as Task 5 (`cargo test -p lsdocs-apidoc-rust declares_the_rust`).

### Task 7: TypeScript vocabulary and the `ts` domain (lsdocs-apidoc-typescript)

**Files:** `crates/apidoc-typescript/src/lib.rs`, `src/tests.rs`, `README.md`

- `domain()` returns `"ts"`; `domain_alias: Some("js")`. Anchors become `ts.<name>`; default `output` becomes `api/ts`.
- Constructs: module (Module, module, Names), namespace (Namespace, namespace, Names), class (Class, class), interface (Interface, interface), function (Function, function), method (Method, method), property (Property, attribute), variable (Variable, data), type-alias (TypeAlias, type), enum (Enum, enum). Scope directive `current-module`.
- Roles: `func` [function, class], `meth` [method], `class` [class], `interface` [interface], `type` [type, class, interface, enum], `enum` [enum], `attr` [attribute], `data` [data], `mod` [module, namespace], `obj` [].
- Aliases: directives `currentmodule`→`current-module`, `data`→`variable`, `attribute`→`property`.

- [ ] **Step 1: Failing tests:** `declares_the_ts_vocabulary` (with the `js:` names) and asserts `vocabulary().problems()` is empty; `js_prefix_describes_ts_items` (`js:function:: f()` → anchor `ts.f`); `link_roles_for_js_search_ts_then_js`.
- [ ] **Steps 2–5** as Task 5 (`cargo test -p lsdocs-apidoc-typescript declares_the_ts`).

### Task 8: apidoc-clang as one family: vocabularies, header languages, C linkage (lsdocs-apidoc-clang)

**Files:** `crates/apidoc-clang/src/lib.rs`, `src/extract.rs`, `src/tests.rs`, `src/bin/` (`lsdocs-apidoc-c.rs` and `lsdocs-apidoc-cpp.rs` replaced by `lsdocs-apidoc-clang.rs`), `Cargo.toml` (`[[bin]]`), `pyproject.toml`, `tests/executable.rs`, `.github/workflows/release-check.yml` and `tag.yml` (binary names), `README.md`, `crates/apidoc-clang/README.md`, `AGENTS.md`, `api/` (the sample project's `lsdocs.toml`, settings and pages)

- **The family:** `pub fn plugin() -> Plugin` = `family(Clang, version)` with name `clang` and languages `c`, then `cpp`; `plugin_c` and `plugin_cpp` are removed. The executable is `lsdocs-apidoc-clang`.
- **Settings** (`Clang::settings`): `paths` (entries are a path or `{ path, module, language }`), `args`, `c_args`, `cpp_args`, `extensions` (a table of extension → `"c"` or `"cpp"`).
- **Header language:** `paths` entry `language` (at or below that path) > `extensions` > defaults (`h` → `c`; `hh`, `hpp`, `hxx`, `h++`, `ipp`, `tpp` → `cpp`). A path's `language` picks the language, never the files: a walk keeps only mapped extensions and skips other files silently; an unmapped header given by name without `language`, or an unmapped header-like file in a walk (`inl`, `inc`, `ixx`), is skipped with a warning naming `extensions`. Each header is parsed once: `-x c -std=c17` + `args` + `c_args`, or `-x c++ -std=c++20` + `args` + `cpp_args`; its top-level item gets `domain` `c` or `cpp`.
- C constructs: header (Module, header, Page, no auto), function (Function, function), struct (Struct, struct), union (Union, union), enum (Enum, enum), enumerator (Variant, enumerator), member (Field, member), variable (Variable, var), type-alias (TypeAlias, type), macro (Macro, macro). No scope directive.
- C++ constructs: the C set with struct's object type `class` and variable's `member`, plus namespace (Namespace, namespace, Names), class (Class, class), enum-class (Enum, enum-class), enum-struct (Enum, enum-struct), concept (`Other("concept")`, concept). Scope directive `current-namespace`. `fallback: ["c"]`.
- C roles: `func` [function], `member`/`var`/`data` [member, var], `macro`, `struct`, `union`, `enum`, `enumerator` (each [its name]), `type` [type, struct, union, enum], `obj` [].
- C++ roles: `func` [function], `member`/`var`/`data` [member, var], `macro` [macro], `class`/`struct` [class, struct], `union` [union], `enum` [enum, enum-class, enum-struct], `enumerator` [enumerator], `type` [type, class, struct, union, enum, enum-class, enum-struct], `concept` [concept], `any` [], `obj` [].
- Aliases (both): directives `var`→`variable`, `type`→`type-alias`.
- Extractor: member paths no longer start with the header's module name (a header item is named by its file name with its extension, `[geo.hpp]`, so it never clashes with a namespace or type of the same stem; its members are named by namespaces and classes only); headers get construct `header`; scoped enums `enum-class`/`enum-struct`; items in `extern "C"` blocks of a `cpp` header, and in namespaces inside them (not record members, not a nested `extern "C++"` block), get `extra["linkage"] = "C"`, and `Clang` implements `Family::also_in` to return `("c", [name])` for them (the framework indexes and links them as `c` too, at the `cpp` item's page and anchor; no priority).

- [ ] **Step 1: Failing tests:** `declares_the_c_and_cpp_vocabularies` (`family_problems` empty); `nested_namespaces` (`cpp:namespace:: inner` in `outer`'s content → `cpp.outer::inner`); `names_carry_no_header` (`add` in `mylib/foo.h` → path `["add"]`, anchor `c.add`; `ns::f` → `["ns","f"]`); `header_language_by_extension` (`a.h` → `c` items, `b.hpp` → `cpp` items, in one run); `extensions_override` (`extensions = { h = "cpp" }` → `a.h`'s items are `cpp`); `path_language_wins` (`{ path = "include/a.h", language = "c" }` with `extensions = { h = "cpp" }` → `c`); `unmapped_extension_warns` (`x.inl` under a path → skipped, a warning naming `extensions`); `language_args` (`c_args = ["-DONLY_C"]` reaches the C parse only); `cpp_ref_reaches_c_function` (a generated C++ item's doc comment `\ref add`, `add` in a `.h` header → link to `api/c/...#c.add` with no transform-links); `extern_c_is_a_c_target` (an `extern "C"` function in a `.hpp` header → a `cpp` item and a `c` `link-targets` entry); `scoped_enum_construct`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-clang declares_the_c_and_cpp` — Expected: FAIL.
- [ ] **Steps 3–5** as Task 5. Check lsdocs-apidoc-clang#27 (the sample's `@ref largest_of`) against the new naming while there, and close it in the PR if it now resolves.

### Task 9: Sphinx role tables in ext-ref (lsdocs-ext-ref)

**Files:** `crates/ext-ref/src/targets.rs` (`LINK_ROLES`, `LinkRoleEntry` copy), `src/roles.rs` (`SPHINX_ROLES` table), `src/lib.rs` (`targets` hook writes), `src/tests.rs`

- `SPHINX_ROLES`: the `py`, `c`, `cpp`, `js` and `rst` rows of transform-links' former `TABLE`, except that `py:func` and `py:meth` both take `[function, method, classmethod, staticmethod]`. The `targets` hook writes `{domain, role, kinds, domains: [domain]}` for each row whose domain some inventory holds. Update `roles.rs`' module docs (the table is no longer transform-links').

- [ ] **Step 1: Failing tests:** `writes_sphinx_roles_for_inventory_domains` (an inventory with `py` objects → entries for every `py` row, none for `c`); `py_func_reaches_an_inventory_method_with_python_configured` (end-to-end through transform-links' resolver with apidoc-python's `func` entry also present); `js_func_reaches_a_js_inventory_with_ts_configured`.
- [ ] **Steps 2–5** as Task 5 (`cargo test -p lsdocs-ext-ref writes_sphinx_roles`), commit `feat: publish Sphinx role tables to link-roles`.

### Task 10: `rst` roles in sphinx-addons (lsdocs-sphinx-addons)

**Files:** `crates/sphinx-addons/src/lib.rs` (`LINK_ROLES` copy; the hook that writes `LINK_TARGETS` also writes roles), `src/tests.rs`

- Entries: `rst/dir [directive, directive:option] [rst]`, `rst/role [role] [rst]`.

- [ ] **Step 1: Failing test:** `writes_rst_link_roles`.
- [ ] **Steps 2–5** as Task 5, commit `feat: publish rst link roles`.

Open the tier 2 PRs once tier 1 has merged (run `nur unlink lsdocs-apidoc` / `nur unlink lsdocs-transform-links` first and confirm CI builds against main).

## Tier 3

Tasks 11 and 13 are independent of each other.

### Task 11: Docs (lsdocs.github.io)

**Files:** `docs/content/plugins/index.md` (apidoc-python, apidoc-typescript, apidoc-rust, apidoc-c and apidoc-cpp sections; transform-links and ext-ref sections), `docs/content/guide/writing.md` and any page a `grep -rnE ':(py|js|cpp|c|rs):|currentmodule|::auto' docs/content` finds.

- Each apidoc section lists its constructs, `auto-*` directives, scope directive, roles and aliases as Tasks 5–8 declare them; TypeScript's domain is `ts` (`js` accepted).
- One apidoc-clang section replaces the apidoc-c and apidoc-cpp ones: `builtin = "apidoc-clang"`, header languages (defaults, `extensions`, a `paths` entry's `language`), `c_args`/`cpp_args`, per-domain `output`, `primary = "c"` or `"cpp"`, C++ references falling back to C, `extern "C"` items as C targets.
- The framework settings table: `primary` names a domain in a plugin of several languages; per-domain tables for `output` and `title`.
- transform-links: roles come from `link-roles`; no-entry rule; `std:any`.
- ext-ref: publishes Sphinx's role tables for inventory domains.
- No headings with apostrophes; no mention of superseded names except as aliases.

- [ ] **Step 1:** Edit the pages.
- [ ] **Step 2: Run** `LSDOCS_ORG_DIR="C:/dev/lsdocs WS" mise exec -- nur ci` — Expected: PASS with no unresolved-reference diagnostics.
- [ ] **Step 3: Commit** `docs: per-language domain vocabularies`.

### Task 13: The CLI's builtins (lsdocs)

Independent of Task 11; both wait for tier 2.

**Files:** `crates/cli/src/main.rs` (builtins and the builtin-names test), `crates/cli/Cargo.toml` (the `apidoc-clang` feature comment), `crates/cli/tests/build.rs`

- `builtins.with("apidoc-clang", lsdocs_apidoc_clang::plugin)` replaces the `apidoc-c` and `apidoc-cpp` registrations; the builtin-names list has `apidoc-clang` instead of both.

- [ ] **Step 1: Failing test:** update the builtin-names test to expect `apidoc-clang` and neither `apidoc-c` nor `apidoc-cpp`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-cli` (with the `apidoc-clang` feature) — Expected: FAIL.
- [ ] **Steps 3–5:** implement, `mise exec -- nur ci`, commit `feat!: one apidoc-clang builtin for C and C++`.
