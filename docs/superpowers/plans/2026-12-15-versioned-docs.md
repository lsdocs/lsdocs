# Versioned docs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A `versions` plugin that builds each version into its own folder
of a shared output folder, keeps `versions.json` and alias redirects next
to them, and a default theme with a version picker (lsdocs' list or
ReadTheDocs') and a repository link.

**Architecture:** Protocol 1.0-rc.6 lets a plugin declare an output prefix
at startup, tells every plugin the adjusted site in `initialized`, sends
the output folder, lets `files` entries be written outside the writer's
prefix, and carries a version request (`project.versioning`) to every
plugin. The host applies
prefixes; the `versions` plugin (new repository) declares `<version>` and
writes the `versions` collection and the files outside its prefix;
render-html reads `versions` and draws the picker. `lsdocs build version`
sets `[project] version` and the version request; it never names a
plugin, so a third-party plugin replacing `versions` works the same.

**Tech Stack:** Rust (edition 2024), serde, clap, minijinja (render-html),
TypeScript compiled with tsc and tested with `node:test` (default theme).

**Spec:** `docs/superpowers/specs/2026-12-15-versioned-docs-design.md`
(lsdocs). Read it before any task.

## Global Constraints

- Protocol version becomes `"1.0-rc.6"`; every change is described in
  `spec/wire.md` (lsdocs-protocol) and in the hosted protocol reference.
- Branch in every repository: `claude/jolly-volta-m2t89x`. Cross-repo
  dependencies point at that branch while in review
  (`branch = "claude/jolly-volta-m2t89x"`), repointed to `main` at merge.
  Develop against local clones with an untracked `.cargo/config.toml`
  `[patch]` (what `nur link` writes; nushell is not in the container, so
  write it by hand) and never commit a lock that patch changed.
- Conventions of every lsdocs repository (AGENTS.md): Conventional
  Commits; LF; ASCII-only comments and docs; `missing_docs` on; no
  `unwrap`/`expect`/`panic!` outside tests; dependencies through
  `[workspace.dependencies]`; README TODO / Known limitations kept.
- `nur` is unavailable here: run the cargo commands the nurfile runs
  (`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
  -- -D warnings`, `cargo test --workspace`; protocol: `cargo run
  --quiet --package lsdocs-gen`; theme: `npx tsc -p
  crates/render-html/themes/default/src` and `node --test`).
- Plain `lsdocs build` without the `versions` plugin produces
  byte-identical output: the existing snapshots must not change except
  where a task says so (ask the user before accepting other changes).
- Commit and push after every task (a fresh session resumes from
  `git log`).

## Review Focus

1. **Sibling versions survive.** Building 2.1, then 2.0, then 2.1 again
   from one checkout never deletes another version's files; order in
   `versions.json` is 2.1, 2.0 (rebuild keeps place). Pinned in Task 4
   (host manifest) and Task 10 (end to end).
2. **An alias moves.** `latest` on 2.1, then on 2.2: `latest/` holds only
   2.2's redirects, 2.1's entry loses the alias; a symlinked `latest/`
   (mike) is removed, not followed, and 2.1's files are untouched.
   Pinned in Task 8.
3. **A broken or hand-edited `versions.json`.** Missing: start a new
   list. Not JSON or not a list of `{version}`: the build fails and the
   file is left as it is. Extra fields (`properties`) survive. Pinned in
   Task 7.
4. **A bad version string.** Empty, `.`, `..`, containing `/`, `\` or
   `:`: startup error naming the setting, before anything is written.
   Pinned in Task 6.
5. **The picker off the happy path.** `versions.json` fails to load
   (404, `file://`): use the entry's list; the current page is missing in
   the chosen version: go to its home page; an RTD version list with
   lsdocs' own list present: lsdocs' wins. Pinned in Task 13.

---

## Phase 1: Protocol 1.0-rc.6 (lsdocs-protocol)

### Task 1: Prefixes, outside files, output folder, version request

**Files:**
- Modify: `crates/protocol/src/lib.rs`
- Modify: `crates/config/src/lib.rs`
- Modify: `spec/wire.md` (Versions, Lifecycle, Hooks/Files and the stash,
  Configuration)
- Regenerate: `schema/`, `fixtures/` (`cargo run --quiet --package
  lsdocs-gen`; check the diff)
- Modify: `README.md`, `crates/protocol/CHANGELOG.md`,
  `crates/config/CHANGELOG.md` if they list protocol versions

**Interfaces:**
- Produces (lsdocs-protocol):
  - `PROTOCOL_VERSION = "1.0-rc.6"`
  - `Capabilities.output_prefix: Option<String>` (omitted when none)
  - `ProjectInfo.output_dir: Option<String>` (absolute site root)
  - `ProjectInfo.versioning: Option<VersionRequest>`, `pub struct
    VersionRequest { pub aliases: Option<Vec<String>>, pub default:
    Option<bool>, pub title: Option<String> }` (each omitted when none:
    only what the command line gave)
  - `InitializedParams { unread, site: Option<SiteInfo>, output_prefix:
    Option<String> }` (`SiteInfo` gains `Eq` if needed)
  - `FileEntry.base: Option<FileBase>`, `enum FileBase { Outside }`
    (`"outside"`), plus `FileEntry::new(path, content)` and
    `FileEntry::outside(path, content)`
  - `files_shape()` gains `base: {"optional": {"enum": ["outside"]}}`
  - `pub fn is_output_path(s: &str) -> bool` (the `output-path` rule:
    non-empty, `/`-separated, no empty, `.` or `..` segment, no `\`, no
    `:`), if not already public under another name: reuse it
- Produces (lsdocs-config):
  - `Config.versioning: Option<Versioning>`, `pub struct Versioning {
    pub aliases: Option<Vec<String>>, pub default: Option<bool>, pub
    title: Option<String> }` (no `lsdocs.toml` key; set by the CLI; the
    config crate does not depend on the protocol crate, hence its own
    type)
  - `Overrides::from_env` reads `READTHEDOCS_CANONICAL_URL` as
    `base_url` when `LSDOCS_BASE_URL` is not set

- [ ] **Step 1: Write the failing tests** (protocol `tests` module and
  config tests):
  - `initialized_params_round_trip_site_and_prefix`: encode/decode
    `InitializedParams { unread: vec![], site: Some(SiteInfo { title:
    None, base_url: Some("https://x.org/2.1/".into()) }), output_prefix:
    Some("2.1".into()) }` through `msgpack`; equal.
  - `version_request_round_trips_and_omits_empty`: `ProjectInfo` with
    `versioning: Some(VersionRequest { aliases: Some(vec!["latest".into()]),
    default: None, title: None })` round-trips, and its JSON has no
    `default` or `title` key.
  - `file_entry_base_defaults_to_none`: decoding `{"path": "a",
    "content": {"bytes": []}}` gives `base == None`;
    `FileEntry::outside("versions.json", c).base == Some(FileBase::Outside)`
    and it encodes `"base": "outside"`.
  - `files_shape_names_base_optional`.
  - `output_path_rule`: `is_output_path("2.1")`, `!is_output_path("")`,
    `!is_output_path("..")`, `!is_output_path("a/../b")`,
    `!is_output_path("a\\b")`, `!is_output_path("c:")`.
  - config: `readthedocs_canonical_url_is_a_base_url_fallback`:
    `Overrides::from_env([("READTHEDOCS_CANONICAL_URL", "https://p.rtfd.io/en/2.1/")]).base_url`
    is that URL; with `LSDOCS_BASE_URL` also set, `LSDOCS_BASE_URL`
    wins.
- [ ] **Step 2: Run** `cargo test --workspace`; expected: the new tests
  fail to compile or fail.
- [ ] **Step 3: Implement** the types above. Keep every new field
  optional on the wire. Bump `PROTOCOL_VERSION`. Update construction
  sites in this repository (`tools/gen` fixtures data: give the
  `initialized` and `files` fixtures the new fields so they show up).
- [ ] **Step 4: Regenerate** with `cargo run --quiet --package
  lsdocs-gen`; read the schema/fixture diff (only the new fields and the
  version).
- [ ] **Step 5: Update `spec/wire.md`:**
  - Versions: a `1.0-rc.6` paragraph listing the five additions.
  - Lifecycle 1-2: `project.output_dir`; `project.versioning` (a
    version request from the command line, for whichever plugin builds
    versions; the host fails the build when no plugin declared a prefix
    segment equal to `project.version`); `initialized` carries `site`
    and `output_prefix`.
  - A new "Output prefixes" subsection under Files and the stash: the
    capability; prefixes joined in config order, first outermost; each
    must be an `output-path`, else the host ends the session at
    `initialize`; the host writes pages, copied files and `files`
    entries under the joined prefix; `pages` paths stay relative to the
    prefixed folder; `site.base_url` in `initialized` is the
    `initialize` one with the whole prefix and `/` appended (when it is
    set), and plugins use it; `base: "outside"` puts a `files` entry in
    the folder the writer's own prefix segment sits in; from a plugin
    without a prefix it is dropped with an error diagnostic (code
    `outside-without-prefix`); clashes are checked on the final paths.
- [ ] **Step 6: Run** `cargo fmt --all -- --check`, `cargo clippy
  --workspace --all-targets -- -D warnings`, `cargo test --workspace`;
  all pass (the stale-schema test included).
- [ ] **Step 7: Commit and push**
  `feat(protocol)!: 1.0-rc.6: output prefixes, outside files, version request`

---

## Phase 2: Plugin SDK (lsdocs-plugin-sdk)

### Task 2: Output prefix, adjusted site, outside files

**Files:**
- Modify: `Cargo.toml` (protocol dep to the branch), `Cargo.lock`
- Modify: `crates/plugin-sdk/src/lib.rs` (`Plugin`, `Setup`, `Context`,
  `initialized`)
- Modify: `crates/plugin-sdk/src/shape.rs` (`Shaped for FileEntry`)
- Modify: `crates/plugin-sdk-bindings/src/lib.rs`, any `FileEntry { .. }`
  literal in the repository (use `FileEntry::new`)
- Modify: `README.md` (TODO: bindings cannot declare an output prefix
  yet)

**Interfaces:**
- Consumes: Task 1's types.
- Produces:
  - `Plugin::output_prefix(self, f: impl Fn(&Setup) -> Result<Option<String>, String> + Send + Sync + 'static) -> Self`
  - `Setup.output_prefix: Option<String>`, computed in `Plugin::setup`
    (an `Err`, or a value that is not an output path, fails
    `initialize` with the message); `capabilities_for` copies it into
    `Capabilities.output_prefix`.
  - `Context::site(&self) -> Arc<SiteInfo>`: the `initialized` site when
    one came, else the `initialize` one. (Signature change from
    `&SiteInfo`; update callers in this repository.)
  - `Context::output_prefix(&self) -> Option<String>`: the whole joined
    prefix from `initialized`.
  - `Plugin::initialized` stores `site` and `output_prefix`.

- [ ] **Step 1: Write the failing tests** in the SDK's test module:
  - `output_prefix_reaches_capabilities`: a plugin with
    `.output_prefix(|s| Ok(s.params.project.version.clone()))`, setup
    from params with version `"2.1"`: `capabilities_for(&setup).output_prefix
    == Some("2.1".into())`.
  - `bad_output_prefix_fails_setup`: prefix `".."` -> `setup` is `Err`
    containing `".."`.
  - `initialized_site_replaces_initialize_site`: ctx site base URL
    `https://x.org/`; after `initialized` with site base URL
    `https://x.org/2.1/` and prefix `"2.1"`, `ctx.site().base_url` is
    the latter and `ctx.output_prefix() == Some("2.1".into())`.
  - `file_entry_shape_matches_files_shape`: the derived shape of
    `FileEntry` equals `files_shape()`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-plugin-sdk`; expected:
  fail.
- [ ] **Step 3: Implement.** `Context`'s site and prefix live behind an
  `Arc<RwLock<..>>` shared by clones, like `unread`.
- [ ] **Step 4: Run** the workspace fmt, clippy and tests; pass. The
  bindings' tests that need an lsdocs binary are not run here.
- [ ] **Step 5: Commit and push**
  `feat!: protocol 1.0-rc.6: output prefixes, adjusted site`

---

## Phase 3: Host and CLI groundwork (lsdocs)

### Task 3: Runtime handshake

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock` (protocol, SDK to the branch)
- Modify: `crates/runtime/src/project.rs` (`initialize_params`)
- Modify: `crates/runtime/src/plugins.rs`, `crates/runtime/src/plugin.rs`
  (`initialized`)

**Interfaces:**
- Produces:
  - `initialize_params` sets `project.output_dir` (absolute) and
    `project.versioning` from `Config.versioning`.
  - `pub struct OutputPrefix { pub segments: Vec<(usize, String)> }` in
    `crates/runtime/src/prefix.rs`: each prefix-declaring plugin's index
    (config order) and its segment; `fn joined(&self) -> Option<String>`;
    `fn outside_base(&self, plugin: usize) -> Option<String>` (the
    segments of plugins before `plugin`, joined; `Some("")` for the
    outermost; `None` if `plugin` declares none).
  - `Plugins::output_prefix(&self) -> &OutputPrefix`, built after every
    `initialize` result; a declared prefix that is not an output path
    ends startup with an error naming the plugin.
  - `PluginClient::initialized(&self, unread, site: Option<SiteInfo>,
    output_prefix: Option<String>)`; the site is the init site with
    `base_url` = `<base_url without trailing />/<joined>/` (unset stays
    unset).
  - Startup fails with `no configured plugin builds versions (none
    declared the output prefix `<version>`)` when `project.versioning`
    is set and no declared segment equals `project.version`.

- [ ] **Step 1: Write the failing tests** (runtime unit tests):
  - `prefixes_join_in_config_order`: plugins 0 (`"fr"`), 1 (none), 2
    (`"2.1"`) -> `joined() == Some("fr/2.1")`, `outside_base(2) ==
    Some("fr")`, `outside_base(0) == Some("")`, `outside_base(1) ==
    None`.
  - `adjusted_base_url`: `https://x.org/docs` + `fr/2.1` ->
    `https://x.org/docs/fr/2.1/`; `None` stays `None`.
  - `plugins_are_told_the_output_dir_and_version_request` (next to
    `plugins_are_told_the_project_name_and_version`).
  - `version_request_needs_a_versioning_plugin`: versioning set, version
    `2.1`, one plugin declaring `fr` -> startup error naming `2.1`; a
    plugin declaring `2.1` -> starts.
- [ ] **Step 2: Run** `cargo test -p lsdocs-runtime`; fail.
- [ ] **Step 3: Implement**; send `initialized` with the adjusted site
  and prefix to every plugin only when some plugin declared a prefix
  (otherwise `None`, so unversioned builds send what they send today).
- [ ] **Step 4: Run** workspace fmt, clippy, tests; pass, snapshots
  unchanged.
- [ ] **Step 5: Commit and push**
  `feat(runtime)!: protocol 1.0-rc.6 handshake: output prefixes, version request`

### Task 4: Writing under the prefix and outside it

**Files:**
- Modify: `crates/host/src/lib.rs` (`run_pipeline`'s write step,
  `Session`)
- Modify: `crates/host/src/manifest.rs`
- Test: `crates/host/src/lib.rs` tests (the in-process test plugins
  there: `files(...)`, add one with a prefix)

**Interfaces:**
- Consumes: `Plugins::output_prefix`, `OutputPrefix::outside_base`.
- Produces: every page, copied file and `files` entry is written to
  `<output_dir>/<final path>`: inside entries at `<joined>/<path>`,
  outside entries at `<outside_base(writer)>/<path>`; clash detection
  and `report.written` use final paths. The manifest (format 2) records
  final paths and is keyed by the output folder **and** the joined
  prefix; a build only prunes files the previous build with the same
  key wrote.

- [ ] **Step 1: Write the failing tests:**
  - `prefix_moves_every_output`: a plugin declaring `"2.1"` and writing
    `files` `a.txt`; a page `index.txt` -> files at `out/2.1/a.txt`,
    `out/2.1/index.txt`.
  - `outside_entries_go_next_to_the_prefix`: same plugin writes
    `FileEntry::outside("versions.json", ..)` -> `out/versions.json`.
  - `outside_without_prefix_is_an_error_diagnostic`: code
    `outside-without-prefix`, nothing written for it.
  - `building_another_prefix_keeps_the_first` (Review Focus 1): build
    with prefix `2.1`, then a new `Session` with `2.0`: `out/2.1/` is
    intact; then `2.1` again without `a.txt`: `out/2.1/a.txt` is gone,
    `out/2.0/` intact.
  - `outside_clash_is_reported`: two prefixed writers of
    `versions.json` outside -> `output-path-clash`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-host`; fail.
- [ ] **Step 3: Implement.** Map entries to final paths before the clash
  check; keep the writer's plugin index with each `files` entry (the
  `Entry.from` name maps to it).
- [ ] **Step 4: Run** workspace fmt, clippy, tests; pass, snapshots
  unchanged.
- [ ] **Step 5: Commit and push**
  `feat(host): write under output prefixes, and outside them`

---

## Phase 4: The `versions` plugin (new repository lsdocs/lsdocs-versions)

Before Task 5, ask the user to create the public repository
`lsdocs/lsdocs-versions` (this session can only create private ones),
then attach it with `add_repo` and clone it.

### Task 5: Repository scaffold

**Files:**
- Create, copied from lsdocs-render-html and adapted: `Cargo.toml`
  (workspace, `members = ["crates/*"]`), `rust-toolchain.toml`,
  `rustfmt.toml`, `nurfile`, `scripts/` (org scripts), `renovate.json`,
  `.config/` (deny, mise), `.github/workflows/` (CI as render-html's),
  `LICENSE-APACHE`, `LICENSE-MIT`, `AGENTS.md`, `README.md`,
  `.gitignore`
- Create: `crates/versions/Cargo.toml` (crate `lsdocs-versions`),
  `crates/versions/src/lib.rs` (`pub fn plugin() -> Plugin` with no hooks
  yet, crate docs), `crates/versions/CHANGELOG.md`
- Modify: `scripts/org.nuon` here, and in the other repositories of
  this plan, to list the new repository and crate

- [ ] **Step 1:** Scaffold; `plugin()` returns `Plugin::new("versions",
  env!("CARGO_PKG_VERSION")).cacheable()`.
- [ ] **Step 2: Run** fmt, clippy, `cargo test --workspace`; pass.
- [ ] **Step 3: Commit and push**
  `chore: scaffold the versions plugin`

### Task 6: Settings and the prefix

**Files:**
- Create: `crates/versions/src/settings.rs`
- Modify: `crates/versions/src/lib.rs`

**Interfaces:**
- Produces:
  - `#[derive(Deserialize, Default)] #[serde(deny_unknown_fields)] pub
    struct Settings { pub aliases: Vec<String>, pub default: bool, pub
    title: Option<String> }`, read with
    `config::settings_toml_as::<Settings>`.
  - `pub fn effective(settings: Settings, request: Option<&VersionRequest>)
    -> Settings`: each value the request carries replaces the
    setting's.
  - `pub fn version(setup: &Setup) -> Result<String, String>`:
    `project.version`, checked as one output-path segment (no `/`);
    error messages name `[project] version`.
  - `pub fn check_aliases(version: &str, aliases: &[String]) ->
    Result<(), String>`: each a single segment, none equal to the
    version.
  - `plugin()` declares `.output_prefix(|s| version(s).map(Some))` after
    checking aliases.

- [ ] **Step 1: Write the failing tests** (Review Focus 4): `version`
  rejects missing, `""`, `"."`, `".."`, `"1/2"`, `"a\\b"`, `"c:"`;
  accepts `"2.1"`, `"v2.1.0-rc.1"`; `check_aliases("2.1", ["2.1"])` and
  `(["a/b"])` fail; `setup` with an unknown settings key fails naming
  the file; `effective` with settings `{aliases: ["old"], title: "T"}`
  and a request `{aliases: ["latest"]}` gives aliases `["latest"]`,
  title `"T"`; checks run on the effective aliases; capabilities carry `output_prefix == Some("2.1")`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-versions`; fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** fmt, clippy, tests; pass.
- [ ] **Step 5: Commit and push** `feat: settings and the version prefix`

### Task 7: `versions.json` and the `versions` collection

**Files:**
- Create: `crates/versions/src/list.rs`
- Modify: `crates/versions/src/lib.rs`

**Interfaces:**
- Produces:
  - `pub struct VersionEntry { pub version: String, pub title: String,
    pub aliases: Vec<String>, pub rest: serde_json::Map<String, Value> }`
    (`#[serde(flatten)] rest` keeps `properties` and anything else).
  - `pub fn read_list(path: &Path) -> Result<Vec<VersionEntry>,
    String>`: missing file -> empty; unreadable, not JSON, or not a list
    of objects with a string `version` -> error naming the file.
  - `pub fn update(list: Vec<VersionEntry>, version: &str, title: &str,
    aliases: &[String]) -> Vec<VersionEntry>`: existing entry updated in
    place (title, aliases), else inserted first; each alias removed from
    every other entry.
  - `pub fn outer_dir(ctx: &Context) -> PathBuf`:
    `project.output_dir` joined with the whole prefix minus its last
    segment (this plugin's).
  - `pub const VERSIONS: Collection<VersionsInfo>` named `"versions"`,
    `pub struct VersionsInfo { pub version: String, pub title: String,
    pub aliases: Vec<String>, pub list: String, pub versions:
    Vec<ListedVersion> }`, `ListedVersion { version, title, aliases }`;
    `list` is `"../versions.json"`.
  - Hook `versions/collect`: project scope, `Stage::Generate`, priority
    `first`, reads nothing, writes `VERSIONS`: reads the list, applies
    `update`, writes one entry.
- [ ] **Step 1: Write the failing tests** (Review Focus 3):
  `update` order cases (new first; rebuild keeps place; alias moves);
  `read_list` on missing (empty), `"{"` (error), `{"a":1}` (error),
  `[{"version":"1","title":"1","aliases":[],"properties":{"x":1}}]`
  (kept, and written back with `properties`); the hook's entry for
  version `2.1` over a list holding `2.0` lists `2.1, 2.0`.
- [ ] **Step 2: Run**; fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** fmt, clippy, tests; pass.
- [ ] **Step 5: Commit and push**
  `feat: the versions list and the versions collection`

### Task 8: Files outside the prefix: list, aliases, default

**Files:**
- Create: `crates/versions/src/outside.rs`
- Modify: `crates/versions/src/lib.rs`, `README.md` (usage, Known
  limitations: aliases only for HTML pages)

**Interfaces:**
- Consumes: `PAGES` (SDK), `read_list`, `update`, `outer_dir`.
- Produces:
  - `pub fn redirect_page(target: &str) -> String`: an HTML page with
    `<meta http-equiv="refresh" content="0; url=TARGET">`, `<link
    rel="canonical" href="TARGET">` and a link; `TARGET` HTML-escaped.
  - `pub fn alias_target(alias_path: &str, version: &str) -> String`:
    the relative URL from `<alias>/<path>` to `<version>/<path>`
    (`latest/guide/a.html` -> `../../2.1/guide/a.html`).
  - `pub fn remove_alias_dir(dir: &Path) -> std::io::Result<()>`: a
    symlink is unlinked (never followed), a folder removed, nothing
    there is fine.
  - Hook `versions/files`: project scope, `Stage::Index`, reads
    `PAGES`, writes `FILES`. Writes outside: `versions.json` (pretty
    JSON, list from `update`), for each alias and each page whose path
    ends in `.html` `<alias>/<path>` redirect pages, and with `default`
    `index.html` redirecting to `<version>/index.html`. Before returning
    it calls `remove_alias_dir(outer_dir/alias)` for each alias. Pages
    not ending in `.html` get no alias page (one info diagnostic per
    build, code `alias-html-only`). *Call made in writing this plan: the
    design said "copies" for other formats, but files are not on disk
    when `index` runs, so a copy is impossible here.*
- [ ] **Step 1: Write the failing tests** (Review Focus 2):
  `alias_target` cases (root page, nested page);
  `redirect_page` escapes `"`/`<`; `remove_alias_dir` on a symlink to a
  folder holding a file leaves the file (`#[cfg(unix)]`); the hook
  over pages `index.html`, `guide/a.html`, `x.pdf` with aliases
  `["latest"]` and `default` writes exactly `versions.json`,
  `latest/index.html`, `latest/guide/a.html`, `index.html`, all with
  `base == Some(FileBase::Outside)`.
- [ ] **Step 2: Run**; fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** fmt, clippy, tests; pass.
- [ ] **Step 5: Commit and push**
  `feat: versions.json, alias redirects and the default redirect`

---

## Phase 5: lsdocs CLI (lsdocs)

### Task 9: The builtin and `lsdocs build version`

**Files:**
- Modify: `Cargo.toml` (workspace dep `lsdocs-versions`, git, branch),
  `crates/cli/Cargo.toml` (optional dep, default feature `versions`),
  `Cargo.lock`
- Modify: `crates/cli/src/main.rs` (`builtins()`, the `Build` command)
- Modify: `README.md`, `crates/cli/CHANGELOG.md`

**Interfaces:**
- Consumes: `lsdocs_versions::plugin`, `Config.versioning`,
  `Overrides.version`; the host's startup check (Task 3).
- Produces: `Build` gets `#[command(subcommand)] target:
  Option<BuildTarget>` with `enum BuildTarget { Version { version:
  String, #[arg(long = "alias")] aliases: Vec<String>, #[arg(long)]
  default: bool, #[arg(long)] title: Option<String> } }`; `build`'s own
  options are `global = true` so they work after `version`. `version`:
  sets `Overrides.version` and `Config.versioning = Some(Versioning {
  aliases: (!aliases.is_empty()).then_some(aliases), default:
  default.then_some(true), title })`; it names no plugin. With `--graph`
  -> error.
- [ ] **Step 1: Write the failing tests** in `crates/cli/tests/`
  (`versions.rs`, gated on the `versions` feature; a site from
  `tests/site` with `versions` and `render-html` configured):
  - `build_version_writes_the_version_folder`: `lsdocs build -W version
    2.1 --alias latest --default` -> `out/2.1/index.html`,
    `out/versions.json` = `[{"version":"2.1","title":"2.1","aliases":["latest"]}]`,
    `out/latest/index.html` redirects to `../2.1/index.html`,
    `out/index.html` to `2.1/index.html`.
  - `options_work_after_the_subcommand`: `lsdocs build version 2.1 -W`.
  - `second_version_keeps_the_first` (Review Focus 1): then `version
    2.2 --alias latest` -> `versions.json` lists 2.2 (latest), 2.1 (no
    aliases); `out/2.1/` unchanged byte for byte; `latest/` redirects
    into 2.2; then `version 2.1` again keeps the order.
  - `version_without_the_plugin_fails` (stderr has `no configured
    plugin builds versions`) and `version_with_graph_fails`.
  - `a_replacement_plugin_gets_the_request`: the builtin `versions`
    configured under another name (`name = "my-versions"`) builds with
    `version 2.1 --alias latest`; `latest/` exists. (The request reaches
    every plugin, whatever its name or launch.)
  - `plain_build_unchanged`: the existing snapshot tests still pass.
- [ ] **Step 2: Run** `cargo test -p lsdocs --test versions`; fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** workspace fmt, clippy, `cargo test --workspace`
  and `cargo test -p lsdocs --no-default-features`; pass.
- [ ] **Step 5: Commit and push**
  `feat(cli): the versions builtin and lsdocs build version`

---

## Phase 6: render-html and the default theme (lsdocs-render-html)

### Task 10: Versions data, adjusted site, canonical, RTD meta

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock` (SDK, protocol to the branch)
- Modify: `crates/render-html/src/lib.rs` (renderer reads, template
  context, crate docs' tables), `FileEntry` literal -> `FileEntry::new`
- Modify: `crates/render-html/themes/default/templates/base.html`
- Test: `crates/render-html/src/lib.rs` tests, `tests/site.rs` snapshots

**Interfaces:**
- Consumes: the `versions` collection, read by its own shape
  `{version: string, title: string, aliases: list<string>, list: string,
  versions: list<{version, title, aliases}>}` (render-html declares its
  own type; no dependency on lsdocs-versions).
- Produces (template variables, documented in the crate docs' table):
  - `site.version`: the `versions` entry (`version`, `title`, `aliases`,
    `list` as a URL relative to the page: `page.root` + `list`,
    `versions`), absent in unversioned builds.
  - `page.canonical`: absolute URL of the page when `ctx.site().base_url`
    is absolute, else absent; `base.html` writes `<link
    rel="canonical">` from it.
  - `base.html` always writes `<meta name="readthedocs-addons-api-version"
    content="1">`.
  - The sitemap uses `ctx.site()` (adjusted).
- [ ] **Step 1: Write the failing tests:**
  - `canonical_from_absolute_base_url`: base `https://x.org/2.1/`, page
    `guide/a.md` -> `<link rel="canonical"
    href="https://x.org/2.1/guide/a.html">`; with base `/docs/` or none
    -> no canonical.
  - `versions_entry_reaches_templates`: a template printing
    `{{ site.version.version }} {{ site.version.list }}` for
    `guide/a.md` prints `2.1 ../../versions.json`.
  - `rtd_meta_on_every_page`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-render-html`; fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** tests; update snapshots with
  `INSTA_UPDATE=always cargo test --test site`; the only change is the
  RTD meta line (and canonical where the test site has an absolute
  base URL); show the user the snapshot diff summary in the task report.
- [ ] **Step 5: Commit and push**
  `feat!: protocol 1.0-rc.6; versions data, canonical link, RTD meta`

### Task 11: Repository link

**Files:**
- Modify: `crates/render-html/themes/default/theme.toml` (`repo_url =
  ""` with a comment), `templates/partials/header.html`,
  `templates/partials/icons.html`, `assets/theme.css`,
  `src/theme.rs` (setting check: string)
- Test: `crates/render-html/src/lib.rs` tests

**Interfaces:**
- Produces: with `repo_url` set, `<a class="lsd-repo" href="URL"
  title="{{ t.repo }}">` with an icon after `<lsd-search>`; icons
  `github`, `gitlab`, `codeberg`, `bitbucket` chosen by host
  (`github.com`, `gitlab.com`, `codeberg.org`, `bitbucket.org`), else
  `code`. Label `repo` ("Repository") in the theme's labels.
- [ ] **Step 1: Write the failing tests:** `repo_link_follows_setting`
  (none without the setting; with
  `https://github.com/lsdocs/lsdocs` the GitHub icon and the link, after
  the search element in the header); `repo_url_must_be_a_string`.
- [ ] **Step 2: Run**; fail.
- [ ] **Step 3: Implement** (icons as inline SVG in `icons.html`, as
  the theme's other icons).
- [ ] **Step 4: Run** tests and snapshots; snapshots unchanged (the test
  site sets no `repo_url`).
- [ ] **Step 5: Commit and push** `feat(theme): repository link`

### Task 12: Version picker

**Files:**
- Create: `crates/render-html/themes/default/src/versions.ts`
- Modify: `src/main.ts`, `templates/partials/header.html`,
  `templates/base.html` (labels `version`), `assets/theme.css`
- Regenerate: `assets/js/` (`npx tsc -p
  crates/render-html/themes/default/src`)
- Test: `crates/render-html/themes/default/test/versions.test.mjs`,
  `src/lib.rs` tests

**Interfaces:**
- Consumes: `site.version` (Task 10).
- Produces:
  - Header: `<lsd-versions class="lsd-versions" data-list="{{
    site.version.list }}" data-current="{{ site.version.version }}"
    data-root="{{ page.root }}" data-page="{{ page.url }}"
    data-fallback="{{ site.version.versions | tojson }}" hidden>` after
    the repository link when `site.version` is set; with no
    `site.version` the element is still written with no `data-list`, so
    the RTD source can fill it.
  - `versions.ts` exports pure functions (tested without a DOM) and
    `define()`:
    - `fromMike(list: unknown): Item[] | null` (`Item = {id, label,
      url?}`); `null` for anything not a list of `{version}`.
    - `fromRtd(data: unknown): {current: string, items: Item[]} | null`
      (`versions.current.slug`, `versions.active[].slug`,
      `urls.documentation`).
    - `targetUrl(listUrl: string, id: string, page: string): string`:
      URL of `page` in version `id`, the list's folder + `id/` + page.
    - `async pick(target: string, home: string, fetchFn): Promise<string>`:
      `target` if a `HEAD` succeeds, else `home` (Review Focus 5).
  - `define()`: with `data-list`, fetch it, `fromMike`, on failure use
    `data-fallback`; without, listen for `readthedocs-addons-data-ready`
    and use `fromRtd`; show only with two or more items; lsdocs' list
    wins (the RTD listener is not added when `data-list` is set).
- [ ] **Step 1: Write the failing tests** (`node:test`): `fromMike` on a
  mike list (with `properties`), on `{}` (null); `fromRtd` on
  `{versions: {current: {slug: "latest"}, active: [{slug: "latest", urls:
  {documentation: "https://p.rtfd.io/en/latest/"}}]}}`; `targetUrl("../versions.json",
  "2.0", "guide/a.html") == "../2.0/guide/a.html"`; `pick` with a fetch
  that rejects / returns 404 -> home, 200 -> target. Rust:
  `picker_in_versioned_header` (element present with `data-list`),
  `picker_without_versions_has_no_list`.
- [ ] **Step 2: Run** `node --test
  crates/render-html/themes/default/test/` and `cargo test -p
  lsdocs-render-html`; fail.
- [ ] **Step 3: Implement**; recompile `assets/js/`.
- [ ] **Step 4: Run** both suites, the type check (`npx tsc --noEmit -p
  ...`), and snapshots (header gains the hidden element; show the diff
  summary).
- [ ] **Step 5: Commit and push** `feat(theme): version picker`

---

## Phase 7: Hosted docs (lsdocs.github.io)

### Task 13: Documentation

**Files:**
- Create: `docs/content/guide/versions.md`
- Modify: `docs/content/guide/configuration.md` (`build version`,
  `READTHEDOCS_CANONICAL_URL`), `docs/content/guide/themes.md`
  (`repo_url`, the picker, RTD), `docs/content/reference/protocol.md`
  (rc.6 additions), `docs/content/plugins/index.md` (`versions`),
  `docs/lsdocs.toml` (nav, if pages are listed)

- [ ] **Step 1: Write** `guide/versions.md`: what the plugin does, its
  settings, `lsdocs build version`, the layout, a GitHub Actions
  workflow (checkout `gh-pages` into the output folder, build, publish),
  a `.readthedocs.yaml` with `build.commands` writing to
  `$READTHEDOCS_OUTPUT/html/` (and fetching earlier versions first for
  lsdocs' own versions), and turning off RTD's flyout in the dashboard.
- [ ] **Step 2: Update** the other pages listed above.
- [ ] **Step 3: Build** the site with the branch's lsdocs
  (`LSDOCS_BIN` = the binary built in Task 9) and `-W`; no warnings.
- [ ] **Step 4: Commit and push**
  `docs: versioned docs, the version picker and the repository link`

---

## Merge order (after review)

lsdocs-protocol -> lsdocs-plugin-sdk (repoint protocol to `main`) ->
every builtin plugin repository that constructs `FileEntry { .. }` or
calls `Context::site()` by reference (grep each; bump protocol and SDK)
-> lsdocs-versions, lsdocs-render-html -> lsdocs (repoint and bump every
pin) -> lsdocs.github.io. Release notes: protocol rc.6 and
`Context::site()` returning `Arc<SiteInfo>`.
