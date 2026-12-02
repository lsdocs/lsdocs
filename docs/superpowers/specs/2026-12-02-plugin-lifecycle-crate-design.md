# Plugin lifecycle crate and restart policy (#15, #10)

Status: draft for review. Issues: lsdocs/lsdocs#15, lsdocs/lsdocs#10.

## Intent

Move the plugin client side out of `crates/host` into a crate of its own,
so the language server (#16) can load a project's plugins without running
a build. Do the same for a plugin test harness and the linter subcommand
later. #10's restart policy is part of a plugin's lifecycle, so it lives
in the new crate and lands with it.

## Goals

- A crate that starts a project's plugins (in-process, stdio, pipe),
  does the handshake and version check, reports what they declare
  (capabilities, merged `Syntax`), routes their requests back to the
  host (`host/parse`, logs, progress, diagnostics), and stops them.
- `crates/host` keeps the build pipeline (parse, transform, render, write),
  the cache, the output manifest and normalization, and uses the new
  crate for everything about plugins.
- A strict restart policy (below), with a clear message when a plugin
  dies.
- No change to rendered output or to the wire protocol.

## Non-goals

- The language server itself (#16), the test harness, the linter.
- A repository of its own for the crate (maybe later).
- Restarting a plugin in the middle of a build, or resending its
  requests.
- Retrying a plugin that fails to start.
- `-W` / fail-on-warning (it goes with `ext-ref`, #11).

## Anti-goals

- A restart that hides a broken build. Plugins keep state between
  phases (a transformer gets its collected data once, with
  `parse/transform/all`), so a plugin restarted mid-build would produce
  wrong output without an error. That is worse than failing.
- Pipeline concepts (documents, phases' order, cache keys, output paths)
  leaking into the new crate.

## Constraints

- AGENTS.md conventions: workspace dependencies, workspace lints
  (`missing_docs`, no `unwrap`/`expect`/`panic` outside tests), ASCII
  comments, LF, Conventional Commits, `nur ci` green.
- The crate is a path dependency inside this repository, so
  `nur check-git-deps` allows it; add it to `scripts/org.nuon` next to
  `lsdocs-host` if that list must name every crate of the organization.
- Base MSRV (1.89) unless something needs more.
- End-to-end tests in `crates/cli/tests/` (in-process, stdio, pipe builds
  compared byte for byte) and `serve.rs` must pass unchanged.

## Approaches

1. **New crate in this repository (picked).** `crates/runtime`, package
   `lsdocs-runtime`. The host depends on it. It enforces the boundary #16
   needs, and costs about as much as option 2.
2. **A public `plugins` module in `crates/host`.** Less churn, and the
   language server and linter are subcommands of the same binary. But
   nothing keeps the pipeline out of it, and a harness outside this
   repository (e.g. in `lsdocs-plugin-sdk`) would have to pull in the
   whole host.
3. **In `lsdocs-plugin-sdk`, next to `lsdocs-rpc`.** Dropped: no new home
   outside this repository for now.

## Design

### What moves

From `crates/host/src/plugin.rs`, all of it: `Builtins`, `Events`,
`HostParsers`, `InProcessSink`, `Kind`, `PluginClient`, `compile_globs`,
`command_for`, `spawn`, `router`, `config_digest`, the timeouts, and its
tests.

From `crates/host/src/lib.rs`: `start_plugins`, `stop_plugins`,
`initialize_params`, `config_dir`, and `discover` (the language server
needs the file list to initialize plugins too).

`PluginClient`'s phase methods (`parse`, `read`, `set_collected`, `apply`,
`render`, `render_all`) and `wants_file` / `wants_document` move with it:
they are "send a request to a plugin", not pipeline logic. Fields the
host reads today (`name`, `plugin_name`, `version`, `config_digest`,
`config_files`, `capabilities`) become public accessors.

### The `Plugins` type

One type owns a project's running plugins:

```rust
pub struct Plugins { /* clients, events, init, root, builtins, config */ }

impl Plugins {
    /// Starts every configured plugin; if one fails, stops those started.
    pub async fn start(config: &Config, root: &Path, files: Vec<String>,
                       builtins: &Builtins) -> Result<Self, PluginError>;
    pub fn iter(&self) -> impl Iterator<Item = &Arc<PluginClient>>;
    pub fn syntax(&self) -> Syntax;          // merged, for #16's completion
    pub fn init(&self) -> &InitializeParams;
    pub fn config_files(&self) -> BTreeSet<PathBuf>;
    pub fn take_diagnostics(&self) -> Vec<Diagnostic>;
    /// Restarts plugins whose process died (see Restart policy).
    pub async fn revive(&mut self) -> Result<Vec<String>, PluginError>;
    pub async fn stop(self);
}
```

The exact signatures are the builder's call. The shape is: `Session` holds
a `Plugins` instead of `Vec<Arc<PluginClient>>` + `Events` +
`InitializeParams`, and restarting when the file set changes becomes
`Plugins::stop` + `Plugins::start`.

### Errors

A new `PluginError` in the new crate takes the plugin variants of
`HostError`: `UnknownBuiltin`, `Launch`, `Handshake`, `ProtocolMismatch`,
`Plugin` (a failed request), the `files` glob errors (now `Config`), plus
a new `Died`:

```
Died { plugin, phase, source_file, status: Option<ExitStatus> }
```

Display: `plugin \`x\` exited (exit status: 3) during render of guide/a.md`.
`HostError` gets `HostError::Plugin(PluginError)` with `From`, and keeps
`Config`, `Io`, `NoRenderer`. Callers that match on `HostError` (the CLI
prints them) need updating. This is a breaking change to `lsdocs-host`'s
API; mark the commit `!`.

### Restart policy (#10)

Decided:

- **Starting:** no retry. A plugin that fails to start fails the build or
  `serve`'s (re)start, as now.
- **Dying during a build (`build` and `serve`):** the build fails. No
  restart, no resend. When a request to a remote plugin fails, the client
  checks whether the process is gone (connection task finished,
  `Peer::is_closed`, or `Child::try_wait` returns a status). If so, the
  error is `Died` with the exit status, not a generic request error.
- **`serve`, the next rebuild after a death:** a rebuild triggered by a
  file change first calls `Plugins::revive()`. It finds remote plugins
  whose process is gone, logs a warning per plugin
  (`plugin \`x\` had exited; restarting it`), starts each again with the
  same `InitializeParams`, and re-registers them for `host/parse`. If a
  restart fails, that rebuild fails with the start error and `serve`
  waits for the next change. No loop: rebuilds only happen on a change or
  a key.
- **`r`:** unchanged; it already restarts every plugin.
- `revive()` runs at the top of `Session::build`, so `build` gets it too,
  where it is a no-op (plugins just started).
- In-process (builtin) plugins have no process and are never revived.

### Docs

- README.md, Known limitations: replace "No restart policy" with the
  policy above in a line or two.
- ROADMAP.md: tick the restart-policy TODO, and record the extraction.
- AGENTS.md, "This repository" table: add `crates/runtime`, and narrow
  `crates/host`'s line to the pipeline.
- `crates/host/Cargo.toml` description: drop "Plugin registry,
  supervision".

### Release

`lsdocs-host` is published, so `lsdocs-runtime` must be too, and before
the host's next release. The name was free on crates.io on 2026-12-02.
Trusted publishing only works for a crate published once
(`.github/workflows/release.yml`). Decided: as for every other first
release in the organization, the maintainer puts a crates.io token in the
`release` environment's `CARGO_REGISTRY_TOKEN` secret for the release PR
that first contains `lsdocs-runtime`. release-plz publishes in dependency
order, so `lsdocs-runtime` goes out before `lsdocs-host`. Afterwards the
maintainer adds the crate's trusted publisher on crates.io and removes
the secret, which turns trusted publishing back on. Nothing in the
workflows changes. Add `version = "0.1.0"` to its
`[workspace.dependencies]` entry like `lsdocs-host`'s.

### In-process plugins

No cargo feature for the in-process path: the crate depends on
`lsdocs-plugin-sdk` for `Builtins` and `InProcessSink` as the host does
today. A plugin test harness lives in this repository (a crate or a
subcommand), not in `lsdocs-plugin-sdk`, so the two repositories never
depend on each other both ways.

### Tests

- The `host/parse` tests move with `plugin.rs`.
- New: a plugin that exits mid-build gives `Died` with its status (the
  sample plugins under `examples/plugins/` or a tiny test plugin that
  exits on its N-th request).
- New: `revive()` restarts a dead remote plugin and leaves live and
  in-process ones alone.
- New, in `crates/cli/tests/serve.rs` if practical: kill a plugin, touch a
  source file, see the warning and a successful rebuild.

## Left to the builder

- Exact public API names and signatures, as long as `Session` stays a
  thin user of `Plugins`.
- Whether `discover` lives in the new crate's root or a `project` module.
- How the "died mid-build" test plugin is written.
- Splitting the work into commits (extraction first, then `Died`, then
  `revive`, is the obvious order).

## Calls I made (check these)

- Crate name `lsdocs-runtime` at `crates/runtime` (chosen by you).
- `discover` and `initialize_params` move to the new crate.
- `PluginError` split out of `HostError`, wrapped by it (breaking).
- `revive()` at the top of every `Session::build`, rather than a separate
  call from `serve`.
- No feature gate for in-process plugins; a future test harness lives in
  this repository.
