# Plugin executables and plugin commands Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every built-in plugin ships as its own `lsdocs-<builtin>`
executable (cargo-binstall, pip, npm), plugins can offer commands that
`lsdocs <name> [args...]` relays to the project's plugin, and protocol
versions become semver 0.x with caret compatibility.

**Architecture:** lsdocs-protocol gets semver versions (`0.8.0`), loses
the `runtime` config key, and gains `Capabilities.commands` and a
`command` request. The SDKs let a plugin declare commands and generate
its command line (`run-plugin`, `<command>`, `--version`, `--help`).
lsdocs finds a command among the project's plugins and runs it over the
`pipe` transport, so the plugin keeps the terminal. Each plugin repository
adds `[[bin]]` targets and release packaging.

**Tech Stack:** Rust 2024 (tokio, serde, clap), PyO3/maturin, napi-rs,
mlua, GitHub Actions reusable workflows, nushell `nur` tasks.

**Spec:** `docs/superpowers/specs/2026-12-18-plugin-executables-design.md`
(lsdocs repository).

## Global Constraints

- Protocol version `0.8.0`; `compatible(a, b)`: same `0.minor` before
  1.0, same major after; a minor bump (before 1.0) breaks, a patch bump
  does not.
- Command names match `[a-z][a-z0-9-]*`; a summary is one line of plain
  text.
- The host sends `command` only over the `pipe` transport; a command
  session runs no build and ends with `exit` after the result.
- An SDK program: `run-plugin` serves (stdio, or `LSDOCS_PIPE`); no
  arguments also serves; `<command> [args]` runs a command standalone;
  `--version`; `--help`.
- `lsdocs <name>` works only in a project and asks only the project's
  configured plugins; outside one it exits with 2: `not in an lsdocs
  project (no lsdocs.toml); run the plugin's executable directly, e.g.
  \`lsdocs-parser-rst rst-linter\``.
- Built-in subcommands that shadow plugin commands: `build`, `lint`,
  `lsp`, `serve`, `init`, `shapes`, `commands`, `plugin-test`, `help`.
- Executables are named `lsdocs-<builtin>`; each is a `[[bin]]` of the
  plugin's existing library crate; no new crates.io crates, no renames.
- No back-compat: config keys, entry points and version numbers change
  outright. Breaking changes go in PR bodies, never in docs.
- Repository rules: Conventional Commits ending with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; no
  unwrap/expect/panic outside tests (tests allow only
  `clippy::unwrap_used`); ASCII comments and docs; LF; `nur ci` passes
  before each commit; the docs say "project" for the input, "output" for
  anything rendered, "site" only for HTML.
- One tier of independent PRs at a time; the next tier opens after its
  upstreams merge (`git fetch`, then `nur bump`). Feature PRs are never
  merged by the executor.

## Review Focus

1. Arguments after the command name that look like lsdocs' own options
   (`--help`, `--config x`, `-v`) reach the plugin untouched, and lsdocs
   does not parse them. Test: Task 10's `args_are_forwarded_untouched`.
2. Piped stdin reaches the command (`printf x | lsdocs cat-stdin`
   prints `x`). Test: Task 10's `stdin_reaches_the_command`.
3. Exit codes outside 0..=255 (or negative) still give a failing lsdocs
   exit on every platform. Test: Task 10's `exit_codes_are_clamped`.
4. A project plugin that fails to start during discovery does not block
   another plugin's command; a warning names it. Test: Task 10's
   `a_failing_plugin_does_not_block_others`.
5. In Python, `print()` inside a command handler goes to stdout (not
   stderr, as it does while serving over stdio). Test: Task 6's
   `test_command_prints_to_stdout`.

---

## Tier 1: lsdocs-protocol (one PR: `feat!: protocol 0.8.0: semver versions, commands, no runtime`)

### Task 1: Semver protocol versions

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`PROTOCOL_VERSION`, `compatible`, tests)
- Modify: `spec/wire.md` (`## Versions`)

**Interfaces:**
- Produces: `pub const PROTOCOL_VERSION: &str = "0.8.0";`
  `pub fn compatible(a: &str, b: &str) -> bool` (caret rule; unparsable
  versions are incompatible).

- [ ] **Step 1: Write the failing test** `compatible_follows_the_caret_rule`
  in `lib.rs`'s tests:

```rust
assert!(compatible("0.8.0", "0.8.3"));
assert!(compatible("0.8.3", "0.8.0"));
assert!(!compatible("0.8.0", "0.9.0"));
assert!(!compatible("0.8.0", "1.0.0"));
assert!(compatible("1.2.0", "1.0.5"));
assert!(!compatible("1.0.0", "2.0.0"));
assert!(!compatible("1.0-rc.7", "0.8.0"));
assert!(!compatible("", "0.8.0"));
assert!(!compatible("0.8", "0.8.0"));
assert_eq!(PROTOCOL_VERSION, "0.8.0");
```

- [ ] **Step 2:** `cargo test -p lsdocs-protocol compatible`. Expected:
  FAIL (the rc rule).
- [ ] **Step 3:** Implement: parse `MAJOR.MINOR.PATCH` (three `u64`s, no
  pre-release); major 0 compares minors, otherwise majors. Set
  `PROTOCOL_VERSION = "0.8.0"`. Replace the old rc test.
- [ ] **Step 4:** Rewrite `spec/wire.md` `## Versions`: versions are
  semver `MAJOR.MINOR.PATCH`; the caret rule; additive changes (the
  existing list: optional fields, optional capabilities and methods sent
  only to a peer that announced them, new diagnostic codes, new generic
  types) are patch bumps; the "need a new major" list becomes "need a
  new minor before 1.0, a new major after"; each side learns the other's
  version at `initialize` and may end the session with an error naming
  both. Add `0.8.0` at the top of the version history: semver versions,
  commands (Task 3), no `runtime` (Task 2).
- [ ] **Step 5:** `nur ci`. Expected: pass.
- [ ] **Step 6: Commit** `feat!: semver protocol versions (0.8.0)`.

### Task 2: Remove the `runtime` config key

**Files:**
- Modify: `crates/config/src/lib.rs` (`PluginEntry`, `Runtime`, `Command`, `validate_plugin`, tests)
- Modify: `spec/wire.md` (`## Running a plugin`)
- Regenerate: `schema/config/` (`nur gen`)

**Interfaces:**
- Produces: `PluginEntry` without `runtime`, `module`, `entry`;
  `enum Runtime` removed; `pub struct Command { pub program: String,
  pub args: Vec<String> }` replacing `enum Command` (lsdocs' runtime
  crate consumes it in Task 9).

- [ ] **Step 1: Failing tests** in the config crate:
  `runtime_is_an_unknown_key` (`runtime = "python"` with `module = "x"`
  fails to parse, the error naming `runtime`) and
  `entry_needs_builtin_or_command` (an entry with neither gives the
  problem text ``set exactly one of `builtin` or `command` ``).
- [ ] **Step 2:** `cargo test -p lsdocs-config`. Expected: FAIL.
- [ ] **Step 3:** Remove the fields, `Runtime`, the `module`/`entry`
  checks and the `LSDOCS_PYTHON`/`LSDOCS_NODE` mentions; `Command`
  becomes the struct above; update the existing tests that built
  `Command::Program`.
- [ ] **Step 4:** In `spec/wire.md`, delete the paragraph on `runtime`
  and add: a Python or Node.js plugin is a `command` like any other,
  e.g. `["uv", "run", "my-plugin"]`, `["uvx", "lsdocs-parser-rst",
  "run-plugin"]`, `["npx", "my-plugin"]`. `nur gen`.
- [ ] **Step 5:** `nur ci`. Expected: pass.
- [ ] **Step 6: Commit** `feat!(config): plugins are a builtin or a command; no runtime`.

### Task 3: Commands in the protocol

**Files:**
- Modify: `crates/protocol/src/lib.rs` (`CommandSpec`, `Capabilities.commands`, `CommandParams`, `CommandResult`, request `Command`)
- Modify: `spec/wire.md` (Methods table, Capabilities table, new `## Commands` section after `## Requests`'s section group)
- Regenerate: `schema/protocol/`, `fixtures/protocol/` (`nur gen`)

**Interfaces:**
- Produces:
  - `pub struct CommandSpec { pub name: String, pub summary: String }`
  - `Capabilities { ..., #[serde(default, skip_serializing_if = "Vec::is_empty")] pub commands: Vec<CommandSpec> }`
  - `pub struct CommandParams { pub name: String, pub args: Vec<String>, pub cwd: String }`
  - `pub struct CommandResult { pub exit_code: i32 }`
  - `request::Command = "command", CommandParams => CommandResult` (host -> plugin)
  - `pub fn valid_command_name(name: &str) -> bool` (`[a-z][a-z0-9-]*`)

- [ ] **Step 1: Failing tests:** `command_round_trips` (msgpack and
  JSON round trip of `CommandParams` and `CommandResult`; a
  `Capabilities` without commands serializes no `commands` key; one with
  `[CommandSpec { name: "rst-linter", summary: "Lint reStructuredText
  files" }]` round-trips) and `command_names`:
  `valid_command_name("rst-linter")`, `!valid_command_name("Rst")`,
  `!valid_command_name("-x")`, `!valid_command_name("")`,
  `!valid_command_name("a b")`.
- [ ] **Step 2:** `cargo test -p lsdocs-protocol command`. Expected: FAIL.
- [ ] **Step 3:** Add the types (schemars derive like their neighbors)
  and the request. Add `CommandSpec` and the method to the generator's
  lists in `tools/gen` so schemas and fixtures cover them.
- [ ] **Step 4:** Spec: Methods row `command` (request, host -> plugin,
  `command.params`, `command.result`); Capabilities row `commands`
  (`name`, `summary`: the command-line tools the plugin offers); a
  `## Commands` section: names (`[a-z][a-z0-9-]*`), the host runs a
  command in a session of its own over `pipe` only, sends `command`
  after `initialized` and nothing else, the plugin may use its stdin and
  stdout while it runs, `cwd` is the user's directory (the plugin's own
  working directory is still the project directory), an unknown name is
  error -32602, and a plugin that declares commands must support
  `pipe`. `nur gen`.
- [ ] **Step 5:** `nur ci`. Expected: pass.
- [ ] **Step 6: Commit** `feat: plugin commands: the commands capability and the command request`.
  Push `feat/commands`, open the Tier 1 PR (body: the three breaking
  changes, the new version rule).

## Tier 2: lsdocs-plugin-sdk (one PR: `feat!: plugin commands and a generated command line`)

Start with `nur bump lsdocs-protocol` after Tier 1 merges.

### Task 4: Commands in the Rust SDK

**Files:**
- Modify: `crates/plugin-sdk/src/lib.rs` (`Plugin::command`, dispatch of `command`, capabilities)
- Create: `crates/plugin-sdk/src/command.rs` (`CommandHandler`, `CommandContext`)
- Test: `crates/plugin-sdk/tests/commands.rs`

**Interfaces:**
- Consumes: Task 3's types.
- Produces:
  - `pub trait CommandHandler: Send + Sync + 'static { fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32; }`, implemented for `Fn(Vec<String>, PathBuf, &Context) -> i32 + Send + Sync + 'static`.
  - `impl Plugin { pub fn command(self, name: impl Into<String>, summary: impl Into<String>, handler: impl CommandHandler) -> Self; pub fn commands(&self) -> Vec<CommandSpec>; pub fn run_command(&self, params: CommandParams, ctx: &Context) -> Result<CommandResult, String>; }`
  - `Plugin::setup` fails on an invalid or duplicate command name.
  - `capabilities_for` includes `commands`.

- [ ] **Step 1: Failing tests** in `tests/commands.rs`:
  `commands_are_declared` (capabilities list both commands in order),
  `a_command_runs_with_its_args` (over the SDK's in-memory test
  transport: initialize, initialized, `command {name: "echo", args:
  ["--help", "x"], cwd}` returns the handler's exit code `3` and the
  handler saw exactly `["--help", "x"]`), `unknown_command_is_invalid_params`
  (code -32602), `bad_command_names_fail_setup` (`"Bad"`, and two
  `"x"`).
- [ ] **Step 2:** `cargo test -p lsdocs-plugin-sdk --test commands`. Expected: FAIL.
- [ ] **Step 3:** Implement; the handler runs on a blocking thread
  (`spawn_blocking`) so it may read stdin and write stdout synchronously.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat: plugins declare commands`.

### Task 5: The generated command line (Rust)

**Files:**
- Modify: `crates/plugin-sdk/src/lib.rs` (`main`)
- Create: `crates/plugin-sdk/src/cli.rs`
- Test: `crates/plugin-sdk/tests/cli.rs`, with `crates/plugin-sdk/examples/commands.rs` (a plugin `example-commands` with commands `echo` (prints each arg on its own line) and `exit-with` (exits with its first arg parsed as i32))

**Interfaces:**
- Produces:
  - `pub fn main(plugin: Plugin) -> ExitCode` reads `std::env::args_os()` and calls `pub fn main_with(plugin: Plugin, args: Vec<OsString>) -> ExitCode`.
  - `main_with`: `[]` or `["run-plugin"]` serves; `["--version"]` prints `<name> <version> (protocol <PROTOCOL_VERSION>)`; `["--help"]`/`["-h"]` prints usage and each command with its summary; `[<command>, args...]` runs the handler standalone with a `Context` built from `InitializeParams::default()` with `project.root` = the current directory and a sink logging to stderr; anything else prints the help to stderr and exits 2.

- [ ] **Step 1: Failing tests** (`cargo test` builds examples; the
  tests find the example at `std::env::current_exe()`'s parent's parent
  joined with `examples/commands` plus the platform's exe suffix):
  `version_names_the_protocol` (stdout contains `example-commands` and
  `protocol 0.8.0`), `help_lists_commands` (contains `echo` and its
  summary, `run-plugin`), `standalone_command_runs` (`echo a --b` prints
  `a\n--b\n`, exit 0; `exit-with 7` exits 7), `unknown_is_usage_error`
  (exit 2).
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement without clap (the SDK takes no new
  dependency): match the first argument by hand.
- [ ] **Step 4:** Run. Expected: PASS.
- [ ] **Step 5: Commit** `feat: SDK programs: run-plugin, commands, --version, --help`.

### Task 6: Python binding

**Files:**
- Modify: `bindings/python/src/lib.rs`, `bindings/python/python/lsdocs_plugin/__init__.py`, `_native.pyi`, `README.md`
- Test: `bindings/python/tests/test_commands.py`

**Interfaces:**
- Consumes: Tasks 4-5.
- Produces: `Plugin.command(name: str, summary: str)` decorator for
  `def handler(args: list[str], cwd: str, ctx) -> int`;
  `Plugin.main() -> NoReturn` (the generated command line over
  `sys.argv[1:]`, exiting with its code). `serve()` redirects stdout to
  stderr only on the stdio transport (not when `LSDOCS_PIPE` is set).

- [ ] **Step 1: Failing tests:** `test_command_declared`
  (capabilities `commands`), `test_command_runs_standalone` (a script
  file run with `sys.executable script.py echo a b` prints `a\nb`),
  `test_command_prints_to_stdout` (Review Focus 5: a plugin served over
  a pipe (the test listens on a pipe or socket and starts the script with
  `LSDOCS_PIPE` set, using the testing module's host helper if it has
  one), sent `command`, its handler's `print("hi")` lands in the
  child's stdout, not stderr),
  `test_main_version` (`--version` names `0.8.0`).
- [ ] **Step 2:** `uv run pytest bindings/python/tests/test_commands.py`. Expected: FAIL.
- [ ] **Step 3:** Implement in the binding (the native side calls the
  Python handler holding the GIL); README: the `command` decorator,
  `main()`, and `command = ["uv", "run", "my-plugin"]` in place of the
  `runtime` example.
- [ ] **Step 4:** Run. Expected: PASS.
- [ ] **Step 5: Commit** `feat(python): commands and main()`.

### Task 7: Node.js binding

**Files:**
- Modify: `bindings/node/src/lib.rs`, `index.js`, `index.d.ts`, `native.d.ts`, `README.md`
- Test: `bindings/node/test/commands.test.js` (and `types.test-d.ts`)

**Interfaces:**
- Produces: `plugin.command(name: string, summary: string, handler: (args: string[], cwd: string, ctx) => number): Plugin`; `plugin.main(): never` over `process.argv.slice(2)`; `serve()` redirects stdout only on stdio.

- [ ] **Step 1: Failing tests** mirroring Task 6 (declared, standalone
  run of an example script, stdout over pipe, `--version`).
- [ ] **Step 2:** `npm test` in `bindings/node`. Expected: FAIL.
- [ ] **Step 3:** Implement; README: `command = ["node", "plugin.js"]`
  or `["npx", "my-plugin"]` in place of `runtime`.
- [ ] **Step 4:** Run. Expected: PASS.
- [ ] **Step 5: Commit** `feat(node): commands and main()`.

### Task 8: Lua binding

**Files:**
- Modify: `bindings/lua/src/lib.rs`, `bindings/lua/README.md`
- Test: `bindings/lua/spec/` (the existing busted-style specs) or `bindings/lua/tests/`

**Interfaces:**
- Produces: `plugin:command(name, summary, function(args, cwd, ctx) return code end)`; `plugin:main()` over the global `arg` (as `lsdocs-lua` sets it).

- [ ] **Step 1: Failing tests:** declared; `lsdocs-lua plugin.lua echo a b` prints `a\nb`; `--version`.
- [ ] **Step 2:** Run the Lua tests as `nur ci` runs them. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run. Expected: PASS. Then `nur ci` for the whole repository.
- [ ] **Step 5: Commit** `feat(lua): commands and main()`. Push, open the Tier 2 PR.

## Tier 3: lsdocs (one PR: `feat!: plugin commands: lsdocs <name> and lsdocs commands`)

Start with `nur bump` (every org crate) after Tier 2 merges.

### Task 9: Runtime: command launches and the protocol bump

**Files:**
- Modify: `crates/runtime/src/plugin.rs` (`command_for`, `PluginClient::start`, new `PluginClient::command`)
- Create: `crates/runtime/src/command.rs` (discovery and running)
- Modify: `crates/runtime/src/lib.rs` (exports), `crates/runtime/tests/lifecycle.rs`, `crates/cli/tests/serve.rs`, `crates/cli/tests/no_sdk_plugin.rs`, `crates/host/src/lib.rs` (uses of `Command::Python`/`Node`)
- Modify: `examples/plugins/txt-parser/txt_parser.py` (`PROTOCOL_VERSION = "0.8.0"`)
- Test: `crates/runtime/tests/commands.rs`

**Interfaces:**
- Consumes: Task 2's `Command` struct, Task 3's types, Task 4's SDK.
- Produces (in `lsdocs_runtime::command`):
  - `pub struct Offered { pub plugin: String, pub spec: CommandSpec }`
  - `pub async fn find(config: &Config, init: &InitializeParams, root: &Path, builtins: &Builtins) -> (Vec<Offered>, Vec<PluginError>)`: starts each configured plugin (its own transport), reads `capabilities.commands`, shuts it down; plugins that fail to start go in the second list.
  - `pub async fn run(entry: &lsdocs_config::Plugin, init: &InitializeParams, root: &Path, builtins: &Builtins, params: CommandParams) -> Result<i32, PluginError>`: a built-in runs in-process; a `command` plugin is started on `pipe` whatever its configured transport, with stdin, stdout and stderr inherited, sent `initialized`, then `command`, then `shutdown`/`exit`.
  - `PluginClient::start` takes a `Stdin` choice (`Null` for builds, `Inherit` for commands) for the pipe transport.

- [ ] **Step 1: Failing tests** in `tests/commands.rs`, with an
  in-process test plugin (`Builtins::new().with("cmds", ...)`, an SDK
  plugin with `echo` recording its args into a static `Mutex`):
  `in_process_command_runs` (`run` returns the handler's code, args
  untouched), `find_lists_commands` (one `Offered { plugin: "cmds",
  spec.name: "echo" }`), `failing_plugin_is_reported` (a second entry
  `command = ["no-such-program-xyz"]` lands in the error list while the
  first is still offered).
- [ ] **Step 2:** `cargo test -p lsdocs-runtime --test commands`. Expected: FAIL.
- [ ] **Step 3:** Implement; drop the `LSDOCS_PYTHON`/`LSDOCS_NODE`
  arms of `command_for`; tests that used `runtime` switch to
  `command = [<python>, <script>]`.
- [ ] **Step 4:** Run, then `nur ci`. Expected: pass.
- [ ] **Step 5: Commit** `feat!(runtime): command sessions over a pipe; no runtime launches`.

### Task 10: CLI: `lsdocs <name>`, `lsdocs commands`, `plugin-test`

**Files:**
- Modify: `crates/cli/src/main.rs` (`Commands::External(Vec<OsString>)` via `#[command(external_subcommand)]`, `Commands::Commands`, `Plugin` renamed `PluginTest` as `plugin-test`, help text)
- Create: `crates/cli/src/commands.rs`
- Create: `crates/cli/examples/command_plugin.rs` (SDK plugin `test-commands` with `echo-args`, `exit-with`, `cat-stdin`, `show-cwd` (prints the `cwd` it got and `ctx.project()`'s root)); tests find it as in Task 5
- Modify: `crates/cli/tests/build.rs` (`'plugin'` -> `'plugin-test'`), `README.md`, `AGENTS.md` (the `plugin <name>` mention)
- Test: `crates/cli/tests/commands.rs`

**Interfaces:**
- Consumes: Task 9's `find` and `run`.
- Produces: exit codes: the command's (clamped: `0..=255` as is,
  anything else `1`); 2 for not in a project, unknown name, clash, or
  every candidate failing; 1 for a plugin that crashes during a command.

- [ ] **Step 1: Failing tests** in `tests/commands.rs` (a temp project
  whose `lsdocs.toml` has `command = [<examples/command_plugin>]`):
  - `a_command_runs` (`lsdocs echo-args a b` prints `a\nb\n`, exit 0)
  - `args_are_forwarded_untouched` (`lsdocs echo-args --help --config x -v`
    prints those four words)
  - `stdin_reaches_the_command` (stdin `x` to `lsdocs cat-stdin`, stdout `x`)
  - `exit_codes_are_clamped` (`exit-with 7` -> 7; `exit-with 300` and
    `exit-with -1` -> 1)
  - `cwd_is_the_users` (run from `docs/`: `show-cwd` prints that
    directory and the project root)
  - `commands_lists_them` (`lsdocs commands` lists `echo-args` with its
    summary and plugin name)
  - `unknown_name` (`lsdocs nope`: exit 2, stderr contains
    ``no plugin of this project offers `nope` `` and `lsdocs commands`)
  - `outside_a_project` (temp dir with no `lsdocs.toml`: exit 2, stderr
    is the Global Constraints message)
  - `two_plugins_clash` (the example twice under two names: exit 2,
    stderr names both)
  - `a_failing_plugin_does_not_block_others` (plus an entry
    `command = ["no-such-program-xyz"]`: `echo-args a` still prints `a`,
    stderr warns naming that entry)
  - `a_shadowed_command_is_warned` (a plugin command named `build`:
    `lsdocs commands` warns it cannot be reached)
  - `plugin_test_serves_a_builtin` (the renamed subcommand still builds,
    covered by `build.rs`'s transport tests after the rename)
- [ ] **Step 2:** `cargo test -p lsdocs --test commands`. Expected: FAIL.
- [ ] **Step 3:** Implement: the project is the nearest `lsdocs.toml`
  above the current directory (as `lint` finds it) or `--config` given
  before the name; init params from the host's existing builder;
  `--help` mentions `lsdocs commands`.
- [ ] **Step 4:** Run; then `nur ci` with Python on PATH (`export
  PATH="$(dirname "$(cygpath -u "$(uv python find 3.13)")"):$PATH"`) so
  the Python-gated tests run. Expected: pass.
- [ ] **Step 5:** README: a paragraph on `lsdocs <name>` and `lsdocs
  commands`; Known limitations: discovery starts every plugin of the
  project (no cache).
- [ ] **Step 6: Commit** `feat: lsdocs <name> runs a plugin's command; lsdocs commands lists them`.
  Push, open the Tier 3 PR (body: `plugin` -> `plugin-test`, no
  `runtime`, protocol `0.8.0`).

## Tier 4: lsdocs-org/.github (one PR: `feat: binaries input for build-bin; build-npm-bin`)

Independent of Tiers 1-3; may open with Tier 1.

### Task 11: `build-bin.yml` packs several binaries

**Files:** Modify `.github/workflows/build-bin.yml`.

- [ ] **Step 1:** Add input `binaries` (string, space-separated,
  default empty = the package's name). Build with `-p "$PACKAGE"` as
  now; the smoke test runs `<bin> --version` for each; the archive keeps
  its name `$PACKAGE-$TARGET` and holds every listed binary plus the
  licenses.
- [ ] **Step 2:** Verify with `actionlint` (as `nur ci` runs it there)
  and a run in a scratch repository branch or `act` if available; the
  `lsdocs` repository's tag job is unchanged (default input). Expected:
  lint clean.
- [ ] **Step 3: Commit** `feat(build-bin): pack several binaries of one package`.

### Task 12: `build-npm-bin.yml`

**Files:** Create `.github/workflows/build-npm-bin.yml` and its script under `scripts/` if the repository keeps scripts there.

**Interfaces:**
- Produces: `workflow_call` inputs `binary` (e.g. `lsdocs-parser-rst`),
  `npm-name` (e.g. `@lsdocs/parser-rst`), `version`, `bin-artifacts`
  (the pattern of `build-bin.yml`'s artifacts, default `bin-*`).
  Uploads `npm-packages` (.tgz): `<npm-name>` (a small JS launcher in
  `bin/` that resolves the platform package and execs the binary with
  inherited stdio and exit code) and `<npm-name>-<platform>` (`os`,
  `cpu`, the binary) as `optionalDependencies` of the main one.
  Publishes nothing.

- [ ] **Step 1:** Write it; the launcher's platform map covers
  `build-bin.yml`'s default targets.
- [ ] **Step 2:** `actionlint`; pack locally from one downloaded
  `lsdocs` release archive (with the user's OK for that download) and
  `npm exec` the result with `--version`. Expected: the version prints.
- [ ] **Step 3: Commit** `feat: build-npm-bin: npm packages for an executable`.
  Push, open the Tier 4 PR.

## Tier 5: plugin repositories (one PR each), then docs

Start after Tiers 2 and 4 merge (`nur bump` the SDK). Task 13 first, as
the pattern; Task 14's repositories then go in parallel.

### Task 13: lsdocs-rst: `lsdocs-parser-rst` and the `rst-linter` command

**Files:**
- Create: `crates/parser-rst/src/bin/lsdocs-parser-rst.rs` (`fn main() -> ExitCode { lsdocs_plugin_sdk::main(lsdocs_parser_rst::plugin()) }`)
- Move: `crates/rst-linter/src/main.rs`'s body into `crates/rst-linter/src/cli.rs` as `pub fn run(args: Vec<OsString>, cwd: &Path, out: &mut dyn Write) -> i32` (clap's `try_parse_from`, `args` without the program name; findings written to `out`; help and usage errors as clap prints them, exit 0 and 2); `main.rs` calls it with stdout, and the command handler too
- Modify: `crates/parser-rst/src/lib.rs` (`.command("rst-linter", "Lint reStructuredText files", ...)` calling `rst_linter::cli::run`)
- Modify: `crates/parser-rst/Cargo.toml` (`[package.metadata.binstall]` for `lsdocs-parser-rst/v{version}` tags, as lsdocs' crate has)
- Modify: `.github/workflows/tag.yml` (a `bin` job for `lsdocs-parser-rst/v*` with `build-bin.yml`, the upload job, the pip job, the npm job)
- Create: the pip packaging for the executable (maturin `bindings = "bin"`) and the npm job calling `build-npm-bin.yml` (`@lsdocs/parser-rst`)
- Test: `crates/parser-rst/tests/command.rs`

- [ ] **Step 1: Failing test** `rst_linter_command_matches_the_binary`:
  on a temp directory with one `.rst` file holding one finding, the
  `rst_linter::cli::run(["--format", "json", "."], dir, &mut buf)`
  returns 1 with one finding in `buf`'s JSON, and the plugin's
  `rst-linter` command (`Plugin::run_command`, same args and `cwd`)
  returns the same exit code.
- [ ] **Step 2:** Run. Expected: FAIL.
- [ ] **Step 3:** Implement. If maturin cannot build one named binary of
  a multi-binary crate, use a `publish = false` packaging crate under
  `packaging/` for the wheel and ledger it (Task 14 follows the same).
- [ ] **Step 4:** `mise exec -- nur ci`; `cargo run --bin
  lsdocs-parser-rst -- --version` prints `parser-rst`, its version and
  `protocol 0.8.0`; `cargo run --bin lsdocs-parser-rst -- rst-linter
  --help` prints rst-linter's help. Expected: all three.
- [ ] **Step 5: Commit** `feat: the lsdocs-parser-rst executable; parser-rst offers rst-linter`. Push, open its PR.

### Task 14: The other plugin repositories (parallel, one subagent each)

Each repository follows Task 13's packaging (no command): a `[[bin]]`
per executable whose `main` is the SDK's, binstall metadata on the
crate, the tag job with `build-bin.yml` (`binaries` where the crate
has several), pip and npm packaging, and a test that the binary's
`--version` names `protocol 0.8.0`.

| Repository | Crate | Executables (pip/npm package) |
|---|---|---|
| lsdocs-markdown | `lsdocs-parser-markdown` | `lsdocs-parser-myst`, `lsdocs-parser-pulldown-cmark` (both in `lsdocs-parser-markdown`, `@lsdocs/parser-markdown`) |
| lsdocs-apidoc-clang | `lsdocs-apidoc-clang` | `lsdocs-apidoc-c`, `lsdocs-apidoc-cpp` (both in `lsdocs-apidoc-clang`, `@lsdocs/apidoc-clang`) |
| lsdocs-ext-ref | `lsdocs-ext-ref`, `lsdocs-ext-links` | `lsdocs-ext-ref`, `lsdocs-ext-links` |
| lsdocs-extras | `lsdocs-extras-plugin` | `lsdocs-extras` |
| lsdocs-render-html | `lsdocs-render-html` | `lsdocs-render-html` |
| lsdocs-sphinx-addons | `lsdocs-sphinx-addons` | `lsdocs-sphinx-addons` |
| lsdocs-transform-toc / -links / -nav / -highlight | `lsdocs-transform-*` | `lsdocs-transform-*` |
| lsdocs-versions | `lsdocs-versions` | `lsdocs-versions` |
| lsdocs-apidoc-python / -rust / -typescript | `lsdocs-apidoc-*` | `lsdocs-apidoc-*` |

Serving through the executable is the same `plugin()` and SDK serve path
that lsdocs' `plugin-test` transport tests already compare byte for byte
with in-process builds, so these tests check the binary itself only.

- [ ] **Step 1 (each):** Failing test `executable_reports_its_protocol`
  (run the built binary with `--version`; stdout has its builtin name
  and `protocol 0.8.0`). Run: FAIL.
- [ ] **Step 2 (each):** Implement; the binary's `main` calls the SDK
  with the same `plugin()` lsdocs registers for that builtin (for
  markdown, `myst::plugin` and the pulldown-cmark one; for clang,
  `plugin_c` and `plugin_cpp`).
- [ ] **Step 3 (each):** `nur ci` (or `mise exec -- nur ci` where the
  repository needs it). Expected: pass. Commit `feat: the
  lsdocs-<builtin> executable`, push, open the PR. Never run a bare
  `nur unlink`.

### Task 15: lsdocs-bench and the docs

**Files:**
- Modify: lsdocs-bench `scripts/tests/bench.nu` and any other call of `lsdocs plugin` (`plugin-test`)
- Modify: lsdocs.github.io `docs/content/guide/configuration.md` (no `runtime`; using a plugin executable in place of a built-in, with `command = ["lsdocs-parser-rst", "run-plugin"]`; where to install them), a "Plugin commands" section (`lsdocs <name>`, `lsdocs commands`, outside a project), `docs/content/authoring/{python,node,rust}.md` (declaring commands; `main()`; `command` forms in place of `runtime`), `docs/content/authoring/other-languages.md` if it mentions `runtime`

- [ ] **Step 1:** Edit; `nur ci` in each repository (the docs site
  builds with no warnings). Expected: pass.
- [ ] **Step 2: Commit** `docs: plugin executables and plugin commands`
  (lsdocs.github.io) and `chore: lsdocs plugin-test` (lsdocs-bench);
  push, open the PRs.
