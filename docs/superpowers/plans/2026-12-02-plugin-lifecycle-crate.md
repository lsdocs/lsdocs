# Plugin lifecycle crate and restart policy Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move the plugin client side out of `crates/host` into a new `lsdocs-runtime` crate, and add #10's restart policy there. When a plugin dies, the build fails with a clear message, and `serve` revives the plugin on its next rebuild.

**Architecture:** `crates/runtime` owns everything about running plugins:
- `Builtins` and `PluginClient`, plus a new `Plugins` set that starts and stops them, routes `host/parse`, and revives dead ones
- `PluginError`
- `discover` and `initialize_params`

`crates/host` keeps the pipeline, the cache and the manifest. Its `Session` holds a `Plugins`, and `HostError` wraps `PluginError`.

**Tech Stack:** Rust 2024 (MSRV 1.89), tokio, `lsdocs-rpc`, `lsdocs-plugin-sdk`, `lsdocs-config`, `lsdocs-protocol`, `nur`.

**Spec:** `docs/superpowers/specs/2026-12-02-plugin-lifecycle-crate-design.md`

## Global Constraints

- Crate: package `lsdocs-runtime`, directory `crates/runtime`, `version = "0.1.0"`, workspace `edition`/`rust-version`/`license`/`repository`, `[lints] workspace = true`.
- Declare dependencies in `[workspace.dependencies]` and use them with `workspace = true`. The new entry is `lsdocs-runtime = { path = "crates/runtime", version = "0.1.0" }`.
- No `unwrap`/`expect`/`panic` outside tests (tests opt in with `#![allow(clippy::unwrap_used, ...)]`). `missing_docs` is on. ASCII-only comments. LF line endings.
- Conventional Commits. The commit that changes `HostError` is breaking: `feat(host)!:`.
- No change to rendered output or to the wire protocol. Snapshot tests must not change.
- Existing `Display` strings of errors stay byte-identical (`config: ...`, `plugin \`x\`: ...`, and so on).
- `nur ci` passes before every commit.

## Review Focus

1. **Many requests fail at once when a plugin dies mid-parse** (parallel requests). Every one of them should report `Died` with the same status, and none should hang. Test: Task 3, `parallel_requests_all_report_died`.
2. **A dead plugin is also a `host/parse` target.** After `revive`, `host/parse` must reach the new client, not a stale `Weak`. Test: Task 4, `revive_reregisters_for_host_parse`.
3. **A revived plugin fails to start again.** The rebuild should fail with the start error, and the next `revive` should try again. Test: Task 4, `revive_failure_is_retried_next_time`.
4. **The source files changed and a plugin died, both before the same rebuild.** The full restart covers both, and nothing gets started twice. Test: Task 4, `file_set_change_skips_revive`.
5. **`serve` after a death.** The error is logged, the next save logs `had exited; restarting it` and the rebuild succeeds. Test: Task 5, `serve_revives_a_dead_plugin`.

---

## File Structure

- Create `crates/runtime/Cargo.toml`: the new package.
- Create `crates/runtime/src/lib.rs`: crate docs, `pub use`, `discover`, `initialize_params`, `config_dir`.
- Create `crates/runtime/src/error.rs`: `PluginError`.
- Create `crates/runtime/src/plugin.rs`: moved from `crates/host/src/plugin.rs` (`Builtins`, `Events`, `PluginClient`, ...).
- Create `crates/runtime/src/plugins.rs`: the `Plugins` set (start, stop, revive).
- Create `crates/runtime/tests/lifecycle.rs`: tests against real child processes (a self-exec test plugin).
- Modify `crates/host/src/lib.rs`: `HostError` wraps `PluginError`, and `Session` uses `Plugins`.
- Modify `crates/host/src/cache.rs`: use `PluginClient` accessors.
- Delete `crates/host/src/plugin.rs`.
- Modify `crates/host/Cargo.toml`: depend on `lsdocs-runtime`, drop the dependencies that moved, update the description.
- Modify `Cargo.toml` (workspace dependency), `scripts/org.nuon` (add `lsdocs-runtime` to the `lsdocs` repository's list), and `.github/workflows/ci.yml:38-39` (add `-p lsdocs-runtime`).
- Create `crates/cli/tests/plugins/exits_on_marker.py`: a Python plugin for the end-to-end death tests.
- Modify `crates/cli/tests/build.rs` and `crates/cli/tests/serve.rs`: add the end-to-end tests.
- Modify `README.md`, `ROADMAP.md` and `AGENTS.md`: docs.

---

### Task 1: Create `lsdocs-runtime` with `PluginClient` and `PluginError`

This is a mechanical move plus the error split. It adds no new behavior.

**Files:**
- Create: `crates/runtime/Cargo.toml`, `crates/runtime/src/lib.rs`, `crates/runtime/src/error.rs`, `crates/runtime/src/plugin.rs` (from `crates/host/src/plugin.rs`, with its tests)
- Modify: `Cargo.toml`, `scripts/org.nuon`, `.github/workflows/ci.yml`, `crates/host/Cargo.toml`, `crates/host/src/lib.rs`, `crates/host/src/cache.rs`
- Delete: `crates/host/src/plugin.rs`

**Interfaces:**
- Produces:
  - `lsdocs_runtime::Builtins` (unchanged API). `lsdocs_host` keeps `pub use lsdocs_runtime::Builtins;`, so the CLI doesn't change.
  - `lsdocs_runtime::PluginClient` (now `pub`):
    - `start(entry: &lsdocs_config::Plugin, init: &InitializeParams, root: &Path, builtins: &Builtins, events: &Events) -> Result<Self, PluginError>` stays `pub(crate)`.
    - Accessors: `name(&self) -> &str`, `plugin_name(&self) -> &str`, `version(&self) -> &str`, `config_digest(&self) -> &[u8]`, `config_files(&self) -> &[PathBuf]`, `capabilities(&self) -> &Capabilities`.
    - `wants_file`, `wants_document`, and the phase methods `parse`, `read`, `set_collected`, `apply`, `render`, `render_all` are `pub`, keep their parameter types, and return `Result<_, PluginError>`.
  - `Events` stays `pub(crate)` in the runtime crate. The host doesn't touch it after Task 2. In this task the host still needs it, so expose it as `#[doc(hidden)] pub` and note that Task 2 makes it private again.
  - `lsdocs_runtime::PluginError`, `#[derive(Debug)]`, implementing `Display` and `Error` (`source()` as `HostError` does today):
    - `Config(String)`, `Io { path: PathBuf, error: std::io::Error }`, `UnknownBuiltin { plugin, builtin, known }`, `Launch { plugin, error }`, `Handshake { plugin, message }`, `ProtocolMismatch { plugin, theirs, ours }`
    - `Request { plugin: String, phase: String, source_file: String, message: String }`: today's `HostError::Plugin`, with the same `Display`.
    - The `Display` strings are copied from today's `HostError` arms.
  - `lsdocs_host::HostError`:
    - `Config(String)`, `Io { path, error }`, `Plugin(PluginError)`, `NoRenderer`.
    - `impl From<PluginError> for HostError`.
    - `Display` for `Plugin(e)` delegates to `e`, and `source()` delegates to `e.source()`.

- [ ] **Step 1: Create the branch and commit the spec and plan**

```bash
git switch -c feat/runtime-crate
git add docs/superpowers
git commit -m "docs: plugin lifecycle crate and restart policy design and plan"
```

- [ ] **Step 2: Add the crate, move `plugin.rs`, split the error**

`crates/runtime/Cargo.toml`:
- `description = "Starts, supervises and talks to lsdocs plugins."`
- Dependencies: `blake3`, `globset`, `lsdocs-config`, `lsdocs-plugin-sdk`, `lsdocs-protocol`, `lsdocs-rpc`, `tracing`, and `tokio` with features `["rt", "process", "time", "sync", "macros"]`.
- Dev-dependency: `tokio` with `["rt-multi-thread", "macros"]`.

Then:
- Move the file with `git mv` so history follows it.
- Replace `crate::HostError` with `crate::PluginError`, and move `HostError::launch`/`handshake` to `PluginError`.
- In `crates/host`, replace field accesses with the accessors (`lib.rs` around lines 601, 695, 760; `cache.rs:77-84, 225`), and remove the host's own `mod plugin`.
- In the host's `Cargo.toml`, drop the dependencies that are no longer used (likely `globset` and `lsdocs-rpc`; let the compiler decide).
- In the host, set `description = "The lsdocs build pipeline and cache."`.
- Update the crate docs at the top of `crates/host/src/lib.rs`: step 2 ("Start") now refers to `lsdocs_runtime`.

- [ ] **Step 3: Verify that nothing changed**

Run: `nur ci`
Expected: PASS, with the moved `host_parse_*` tests running under `lsdocs-runtime` and no snapshot changes.

- [ ] **Step 4: Commit**

```bash
git add -A crates Cargo.toml Cargo.lock scripts/org.nuon .github/workflows/ci.yml
git commit -m "feat(host)!: move plugin clients into lsdocs-runtime"
```

---

### Task 2: The `Plugins` set, and `Session` on top of it

**Files:**
- Create: `crates/runtime/src/plugins.rs`
- Modify: `crates/runtime/src/lib.rs`, `crates/host/src/lib.rs`

**Interfaces:**
- Consumes: Task 1's `PluginClient`, `PluginError`, `Builtins`.
- Produces:
  - `lsdocs_runtime::discover(dir: &Path) -> Result<Vec<String>, PluginError>`, moved from the host (an I/O failure gives `PluginError::Io`).
  - `lsdocs_runtime::initialize_params(config: &Config, root: &Path, files: Vec<String>, host: ProgramInfo) -> InitializeParams`, moved. The host passes `ProgramInfo { name: "lsdocs", version: env!("CARGO_PKG_VERSION") }` from `lsdocs-host`, so cache keys are unchanged.
  - `lsdocs_runtime::config_dir(root: &Path) -> PathBuf`, moved. The host keeps `pub use lsdocs_runtime::config_dir;`.
  - `pub struct Plugins`. It holds the clients `Vec<Arc<PluginClient>>`, the `Events`, the `InitializeParams`, the root, a clone of `Builtins`, and the config's `Vec<lsdocs_config::Plugin>`.
    - `pub async fn start(config: &Config, init: InitializeParams, root: &Path, builtins: &Builtins) -> Result<Self, PluginError>`: today's `start_plugins`. If one plugin fails, it stops the ones already started.
    - `pub fn clients(&self) -> &[Arc<PluginClient>]`
    - `pub fn syntax(&self) -> Syntax`: every client's `capabilities().syntax`, merged in config order.
    - `pub fn init(&self) -> &InitializeParams`
    - `pub fn config_files(&self) -> BTreeSet<PathBuf>`
    - `pub fn take_diagnostics(&self) -> Vec<Diagnostic>`
    - `pub async fn stop(self)`: today's `stop_plugins`.
  - `Session`'s fields `events`, `init` and `plugins` become one `plugins: Plugins`. `run_pipeline` takes `plugins.clients()` and uses `plugins.syntax()` instead of merging the syntax itself. `Events` goes back to `pub(crate)`.

- [ ] **Step 1: Write the failing tests** in `crates/runtime/src/plugins.rs` (`#[cfg(test)]`, with in-process builtins like the `Echo` parsers in `plugin.rs`'s tests)

```rust
#[tokio::test]
async fn start_merges_syntax_in_config_order() {
    // Builtins "a" and "b" each declare one directive ("one", "two").
    let plugins = Plugins::start(&config(["a", "b"]), init(), Path::new("."), &builtins()).await.unwrap();
    let names: Vec<_> = plugins.syntax().directives.iter().map(|d| d.name.clone()).collect();
    assert_eq!(names, ["one", "two"]);
    assert_eq!(plugins.clients().len(), 2);
}

#[tokio::test]
async fn start_fails_on_an_unknown_builtin() {
    let err = Plugins::start(&config(["a", "nope"]), init(), Path::new("."), &builtins()).await.unwrap_err();
    assert!(matches!(err, PluginError::UnknownBuiltin { ref builtin, .. } if builtin == "nope"), "{err}");
}
```

(`Syntax`'s field and type names are whatever `lsdocs_protocol` defines; adjust the directive access to match.)

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p lsdocs-runtime plugins::`
Expected: FAIL to compile (`Plugins` is not defined).

- [ ] **Step 3: Implement `Plugins` and the moved functions, and switch `Session` over**

`Session::build`'s check for added or removed files becomes: `self.plugins` = `stop` the old set, then `Plugins::start` with a new `initialize_params(...)`. `Cache::new` takes `plugins.init()`.

- [ ] **Step 4: Verify**

Run: `nur ci`
Expected: PASS, with no snapshot changes.

- [ ] **Step 5: Commit**

```bash
git add -A crates
git commit -m "feat(runtime): a Plugins set the host's Session builds on"
```

---

### Task 3: `PluginError::Died`

**Files:**
- Modify: `crates/runtime/src/error.rs`, `crates/runtime/src/plugin.rs`
- Create: `crates/runtime/tests/lifecycle.rs`

**Interfaces:**
- Consumes: Task 2's `Plugins`.
- Produces:
  - `PluginError::Died { plugin: String, phase: String, source_file: String, status: Option<std::process::ExitStatus> }`. Its `Display`:
    - with a status: `` plugin `{plugin}` exited ({status}) during {phase} of {source_file} ``
    - without one: `` plugin `{plugin}` exited during {phase} of {source_file} ``
  - `PluginClient::is_alive(&self) -> bool`. For in-process plugins it's always `true`. For remote ones it's `!connection.is_finished() && !peer.is_closed()`.
  - `Kind::Remote`'s `child` becomes `tokio::sync::Mutex<Box<Child>>`.

How it works: every remote phase request goes through one private helper. When the request fails and `peer.is_closed()` is true, the helper waits up to 500 ms for the child's exit status (`timeout(Duration::from_millis(500), child.lock().await.wait())`) and returns `Died`. Otherwise it returns `Request`, as today. `shutdown` takes the child out of the mutex (`into_inner`).

The test plugin: `tests/lifecycle.rs` runs its own test binary as a plugin.
- The test `plugin_process` returns at once unless `LSDOCS_PIPE` (`lsdocs_rpc::transport::pipe::ENV_VAR`) is set. The host sets it on the child for the pipe transport, so no test calls `std::env::set_var`, which is `unsafe` in edition 2024 and denied here.
- When it is set, it calls `lsdocs_plugin_sdk::serve(Plugin::new("exits", "0").parser(ExitsOnParse))`.
- `ExitsOnParse::parse` calls `std::process::exit(3)` if the text contains `EXIT`, and otherwise returns an empty document.
- The config entry for it:

```rust
Launch::External {
    command: Command::Program {
        program: current_exe().to_string_lossy().into_owned(),
        args: vec!["--exact".into(), "plugin_process".into(), "--nocapture".into()],
    },
    transport: Transport::Pipe,
}
```

  It uses the pipe transport because libtest writes to stdout.
- Each test uses its own temporary directory as the plugins' root. The host makes the root the child's working directory, which is how Task 4's start marker reaches the child.

- [ ] **Step 1: Write the failing tests** in `crates/runtime/tests/lifecycle.rs`

```rust
#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_that_exits_mid_request_is_died_with_its_status() {
    let plugins = start_exits_plugin().await;
    let err = plugins.clients()[0].parse(params("a.txt", "EXIT")).await.unwrap_err();
    match &err {
        PluginError::Died { plugin, phase, source_file, status } => {
            assert_eq!((plugin.as_str(), phase.as_str(), source_file.as_str()), ("exits", "parse", "a.txt"));
            assert_eq!(status.and_then(|s| s.code()), Some(3));
        }
        other => panic!("not Died: {other}"),
    }
    assert!(err.to_string().starts_with("plugin `exits` exited ("), "{err}");
    assert!(!plugins.clients()[0].is_alive());
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_requests_all_report_died() {
    let plugins = start_exits_plugin().await;
    let client = &plugins.clients()[0];
    let results = futures_util::future::join_all(
        (0..8).map(|i| client.parse(params(&format!("{i}.txt"), "EXIT"))),
    ).await;
    assert!(results.iter().all(|r| matches!(r, Err(PluginError::Died { .. }))), "{results:?}");
}
```

(This adds `futures-util` as a dev-dependency through the workspace.)

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p lsdocs-runtime --test lifecycle`
Expected: FAIL (`Died` is not defined).

- [ ] **Step 3: Implement `Died`, `is_alive` and the request helper**

- [ ] **Step 4: Verify**

Run: `nur ci`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A crates Cargo.toml Cargo.lock
git commit -m "feat(runtime): report a plugin that exits mid-request, with its status"
```

---

### Task 4: `Plugins::revive`, called by `Session::build`

**Files:**
- Modify: `crates/runtime/src/plugins.rs`, `crates/runtime/tests/lifecycle.rs`, `crates/host/src/lib.rs`

**Interfaces:**
- Consumes: Task 3's `is_alive`, `Died`, and the `exits` test plugin.
- Produces: `pub async fn revive(&mut self) -> Result<Vec<String>, PluginError>`. It returns the config names of the plugins it restarted, in config order, and works like this:
  - For each client where `!is_alive()`:
    - log `tracing::warn!("plugin `{name}` had exited; restarting it")`
    - drop the old client without a polite shutdown (`kill_on_drop` reaps the process, and a dead peer can't answer anyway)
    - `PluginClient::start` it again with the same `InitializeParams` and its config entry
    - put the new client at the same index
  - It calls `events.set_plugins` once at the end, and also before it returns an error.
  - If a start fails, it returns that error. Clients restarted before the failure stay running, and clients still dead are tried again by the next call.
  - With nothing dead, it returns `Ok(vec![])` and starts nothing.
- `Session::build`: when the file set changed, do the full restart as today. Otherwise call `self.plugins.revive().await?` before running the pipeline.

- [ ] **Step 1: Write the failing tests** in `crates/runtime/tests/lifecycle.rs`

```rust
#[tokio::test(flavor = "multi_thread")]
async fn revive_restarts_only_dead_remote_plugins() {
    let mut plugins = start_with_builtin_and_exits().await; // ["echo" in-process, "exits" remote]
    assert_eq!(plugins.revive().await.unwrap(), Vec::<String>::new());
    let _ = plugins.clients()[1].parse(params("a.txt", "EXIT")).await;
    assert_eq!(plugins.revive().await.unwrap(), ["exits"]);
    assert!(plugins.clients().iter().all(|c| c.is_alive()));
    plugins.clients()[1].parse(params("a.txt", "fine")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn revive_reregisters_for_host_parse() {
    // "exits" is the only parser taking `.txt`. A second, in-process plugin
    // "asks" (extension `ask`) calls `host/parse` for `.txt` through its
    // SDK `Context`, from its own parse, and fails if that fails.
    let mut plugins = start_exits_and_asker().await;
    let _ = plugins.clients()[0].parse(params("a.txt", "EXIT")).await;
    plugins.revive().await.unwrap();
    plugins.clients()[1].parse(params("b.ask", "fine")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn revive_failure_is_retried_next_time() {
    // While `fail-start` exists in the child's working directory (the test's
    // root), `plugin_process` exits before connecting to the pipe.
    let (mut plugins, marker) = start_exits_with_start_marker().await;
    std::fs::write(&marker, "").unwrap();
    let _ = plugins.clients()[0].parse(params("a.txt", "EXIT")).await;
    assert!(matches!(plugins.revive().await, Err(PluginError::Handshake { .. })));
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(plugins.revive().await.unwrap(), ["exits"]);
}
```

In `crates/host/src/lib.rs` tests (in-process builtins only, a temp source dir):

```rust
#[tokio::test]
async fn file_set_change_skips_revive() {
    // After adding a source file, `Session::build` restarts every plugin once,
    // with the new file list, and `revive` finds nothing dead afterwards.
    // Assert via `session.plugins.init().project.files` and that `revive()`
    // returns an empty list right after the build.
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p lsdocs-runtime --test lifecycle revive && cargo test -p lsdocs-host file_set_change`
Expected: FAIL (`revive` is not defined).

- [ ] **Step 3: Implement `revive`, the test plugin's start marker, and the `Session::build` call**

- [ ] **Step 4: Verify**

Run: `nur ci`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A crates
git commit -m "feat(runtime): revive plugins that exited, before each rebuild"
```

---

### Task 5: End-to-end tests through the `lsdocs` binary, and docs

**Files:**
- Create: `crates/cli/tests/plugins/exits_on_marker.py`
- Modify: `crates/cli/tests/build.rs`, `crates/cli/tests/serve.rs`, `README.md`, `ROADMAP.md`, `AGENTS.md`

**Interfaces:**
- Consumes: the CLI as it is, and `examples/plugins/txt-parser/txt_parser.py`.
- `exits_on_marker.py`:
  - puts `examples/plugins/txt-parser` on `sys.path` and imports `txt_parser`
  - wraps `txt_parser.parse` so that if the text contains `EXIT 3`, it calls `os._exit(3)`
  - then calls `txt_parser.main()`
- Both tests skip without Python, using the same `python()` helper as `no_sdk_plugin.rs` (copy it), and are gated on the same features.

- [ ] **Step 1: Write the failing tests**

`build.rs`, `a_plugin_that_exits_fails_the_build_with_its_status`: a site with `txt` (the script above) and `render-html`, and `docs/index.txt` = `"EXIT 3\n"`. `lsdocs build --no-cache` exits with a failure, and its stderr contains `` plugin `txt` exited (`` and `during parse of index.txt`.

`serve.rs`, `serve_revives_a_dead_plugin`:
- Start `serve` with the same site. Read stderr until the `` plugin `txt` exited `` error appears.
- Rewrite `docs/index.txt` to `"Fine now.\n"`.
- Read stderr until `` plugin `txt` had exited; restarting it `` and then a `rebuilt in` line appear.
- Fetch `/` and see `<p>Fine now.</p>`.

Keep reading stderr until the child exits (AGENTS.md's testing gotcha).

- [ ] **Step 2: Run them to verify they pass**

These tests pass only because of Tasks 3 and 4, so there is no failing step here.

Run: `cargo test -p lsdocs --test build a_plugin_that_exits && cargo test -p lsdocs --test serve serve_revives`
Expected: PASS (or "skipped: no Python found" where there is no Python; CI has Python).

- [ ] **Step 3: Update the docs**

- `README.md`, Known limitations: remove the "No restart policy" item. Add one line saying how `serve` behaves: a plugin that exits fails the build in progress, and `serve` restarts it before the next rebuild.
- `ROADMAP.md`, the "Protocol and host" TODO: tick the restart-policy item and describe the policy in one line. Add a ticked line saying the plugin client side moved to `crates/runtime` (#15).
- `AGENTS.md`, "This repository" table:
  - add `crates/runtime`: "Starting, supervising and talking to plugins (`Plugins`, `PluginClient`, `PluginError`); the project's file discovery and `initialize` params."
  - change `crates/host` to: "The build pipeline, the cache (`.lsdocs-cache/`, `src/cache.rs`), id and link normalization (`src/normalize.rs`); runs plugins through `lsdocs-runtime`."

- [ ] **Step 4: Verify**

Run: `nur ci`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -A crates/cli/tests README.md ROADMAP.md AGENTS.md
git commit -m "test(cli): a plugin that exits fails the build; serve revives it"
```

---

## After merge (maintainer, not part of the tasks)

For the release PR that first contains `lsdocs-runtime`, set the `release` environment's `CARGO_REGISTRY_TOKEN`. Once the crate is published, add its trusted publisher on crates.io and remove the secret (see the spec's Release section).
