# Plugin executables and plugin commands

## Intent

lsdocs compiles every built-in plugin in. That keeps one install
enough, but a plugin's version is then lsdocs' version: you cannot pin
one plugin, upgrade one, or try one plugin's nightly build without a
new lsdocs. Two changes fix that:

- **Plugin executables.** Every built-in plugin also ships as its own
  executable, `lsdocs-<builtin>`, from cargo-binstall, pip and npm, so a
  package manager (or mise) manages its version. A project switches to
  it by replacing the built-in in `lsdocs.toml` with a `command`
  entry.
- **Plugin commands.** A plugin can offer command-line tools of its
  own, as cargo's third-party subcommands do: `lsdocs <name> [args...]`
  hands every argument after `<name>` to the plugin that offers it,
  untouched. rst-linter is the first one; render-html's Sass compiler or
  minifier could follow. The set is open: lsdocs serves whatever
  commands plugins declare and lists none itself.

## Goals

- `lsdocs-<builtin>` for each of the 18 built-ins, installable by
  `cargo binstall`, `pip install` and `npm install`, released by the
  plugin's own repository with its library crate.
- `lsdocs <name> [args...]` runs a command of the project's plugins,
  with the real terminal (colors, stdin, prompts, pipes) and the
  plugin's settings; lsdocs exits with the command's exit code.
- A project's choice of plugin covers its commands: a nightly
  `command` plugin replacing a built-in replaces its commands too.
- Plugin authors declare a command once, in any SDK (Rust, Python,
  Node.js, Lua); it is served both as `lsdocs <name>` and as
  `<plugin executable> <name>`.

## Non-goals

- Changing protocol version rules: release candidates still match
  exactly (`compatible`), so a plugin built for rc.8 is refused by an
  rc.9 lsdocs, with the error naming both. Pinned plugins meet that at
  every protocol bump until 1.0.
- Removing built-ins from lsdocs: `lsdocs` still compiles every one in
  (default features), so one install still covers everything.
- Plugin-defined subcommands of `lsdocs build` or other built-in
  subcommands; installing or upgrading plugins from lsdocs.
- A fixed list of commands, or commands lsdocs ships itself.

## Anti-goals

- Commands that see a different plugin than builds do. If a project
  overrides parser-rst, `lsdocs rst-linter` must not quietly run the
  compiled-in one.
- Output squeezed through protocol messages (no terminal, chunked).
- A second config entry per plugin just to make its commands work.

## Approaches

Which plugin answers `lsdocs <name>`:

- **A. The project's plugins. Chosen.** lsdocs reads `lsdocs.toml`;
  the plugin that answers is the one builds use, so overrides apply, and
  the command gets the project and the plugin's settings.
- B. By name on PATH (`lsdocs foo` runs `lsdocs-foo`), as cargo does.
  No protocol change, but a project's override does not apply.

How a command runs:

- **1. The plugin over a pipe, then a `command` request. Chosen.**
  lsdocs starts the plugin as for a build but on the `pipe` transport
  (`LSDOCS_PIPE`, which every SDK supports), so the plugin's stdin,
  stdout and stderr stay the terminal's; a `command` request carries the
  name, arguments and working directory; its result is the exit code.
- 2. Run the plugin's executable with the arguments appended. lsdocs
  cannot derive that command line from `["lsdocs-parser-rst",
  "run-plugin"]`, so each plugin would need a second config entry, and
  the command would not see the project.
- 3. Over stdio, output relayed as messages: no terminal, chunked
  output; a poor fit for linters and compilers.

## Design

### Protocol (lsdocs-protocol, 1.0-rc.8)

- `Capabilities.commands`: a list of `CommandSpec { name, summary }`
  (`summary`: one line, plain text, for `lsdocs commands` and help).
  Omitted when empty. A command name is a valid CLI word:
  `[a-z][a-z0-9-]*`.
- Request `command` (host to plugin), after `initialized`. Params:
  `{ name, args: [string], cwd }` (`cwd`: the user's working directory,
  absolute; the plugin's own working directory is still the project
  directory). Result: `{ exit_code: i32 }`. An unknown name is an
  `InvalidParams` error.
- While a `command` request runs, the plugin may use its stdin and
  stdout: the host sends `command` only over the `pipe` transport, so
  stdio is free. The spec says so, and that a plugin declaring commands
  must support `pipe`.
- The host sends no other request in a command session (no build); it
  sends `exit` after the result.
- Schemas and generated types regenerate as usual; `PROTOCOL_VERSION`
  becomes `1.0-rc.8` (the example Python plugin's too).

### SDKs (lsdocs-plugin-sdk: Rust, Python, Node.js, Lua)

- A plugin declares commands with a name, summary and handler. Rust:
  `Plugin::command(name, summary, handler)`, the handler taking the
  arguments, the `cwd` and a context (project, settings, logging, as a
  hook's) and returning an exit code. Python, Node.js and Lua take the
  same three things in their own idiom (a decorator in Python). The
  exact API per language is the builder's.
- The SDK answers `command` by running the handler with the process's
  real stdin, stdout and stderr. With the pipe transport the bindings
  no longer redirect stdout to stderr (they do for stdio).
- The SDK generates the plugin's command line, so every SDK plugin's
  program takes the same form (`main(plugin)` in Rust):

  ```text
  <program> run-plugin          serve as a plugin (stdio, or LSDOCS_PIPE)
  <program> <command> [args]    run a command standalone
  <program> --version           its version and the protocol version
  <program> --help              these, and its commands with summaries
  ```

  Run standalone, a command gets its arguments, the working directory
  and a context with no project and default settings (our call: the
  standalone form is for running the tool outside lsdocs, as
  `rst-linter` is run today). With no arguments the program serves as a
  plugin, as SDK programs do today (our call: lsdocs starts `runtime =
  "python"` and `runtime = "node"` plugins with no arguments, and
  existing `command` entries pass none; the existing `serve` entry
  points keep serving unconditionally). `run-plugin` is the explicit
  form, which the vendored executables' configs use for clarity; for a
  plugin written without an SDK it is only a convention.

### Host and CLI (lsdocs)

- `lsdocs <name> [args...]`, for a `<name>` that is not a built-in
  subcommand: every argument after `<name>` is passed on untouched
  (`--help` and `-c` included; clap's external subcommand).
- Which plugin: with an `lsdocs.toml` (the nearest, as `lint` and `lsp`
  find it, or `--config` before `<name>`), the project's plugins first;
  only if none of them offers `<name>`, the compiled-in built-ins the
  project does not configure as `builtin`. A project plugin always beats
  a built-in, so a `command` plugin replacing parser-rst answers
  `rst-linter` without naming what it replaces (our call: a `command`
  entry does not say which built-in it stands in for). Without
  one, the compiled-in built-ins, with the working directory as the
  project directory and default settings (our call: `lsdocs
  rst-linter` should work in any directory, as `rst-linter` does).
- Finding the command: lsdocs starts the candidate plugins (in-process
  built-ins directly; `command` plugins on their configured transport),
  reads each one's `commands` from `initialize`, and ends them. The
  plugin offering `<name>` is then started again over `pipe` if it is a
  `command` plugin, or called in-process if it is a built-in, and sent
  `command`. A `command` plugin already on `pipe` is kept, not
  restarted. Caching the declarations is left for later.
- Clashes: two of the project's plugins offering one name is an error
  naming both (nothing runs); likewise two compiled-in built-ins
  (none do today).
- A candidate that fails to start during discovery is reported on
  stderr and skipped; if no other plugin offers `<name>`, lsdocs exits
  with 2 (our call). A plugin command named like a built-in subcommand
  (`build`, `lint`, `lsp`, `serve`, `init`, `shapes`, `commands`,
  `plugin-test`, `help`) can never be reached; `lsdocs commands` warns
  about it.
- An unknown name: "no plugin of this project offers `<name>`" and a
  pointer to `lsdocs commands`; exit 2.
- `lsdocs commands` lists the available commands, each with its
  summary and the plugin offering it. `lsdocs --help` stays static (it
  starts no plugins) and mentions `lsdocs commands`.
- lsdocs exits with the command's exit code (clamped to 0..=255 where
  the platform needs it); a plugin that crashes during a command exits
  lsdocs with 1 and its error on stderr.
- The hidden `lsdocs plugin <name>` (serves a built-in, for tests)
  becomes `lsdocs plugin-test <name>` (lsdocs-bench's call of it too).
- Over `pipe`, the host gives a plugin started for a command the
  terminal's stdin (builds keep a null stdin).

### Plugin executables (each plugin repository)

- One executable per built-in, `lsdocs-<builtin>`: `lsdocs-parser-rst`,
  `lsdocs-parser-myst` and `lsdocs-parser-pulldown-cmark` (both from
  lsdocs-markdown), `lsdocs-apidoc-c` and `lsdocs-apidoc-cpp` (both
  from lsdocs-apidoc-clang), `lsdocs-ext-ref` and `lsdocs-ext-links`
  (lsdocs-ext-ref), and one each for the other eleven. Its `main` is
  the SDK's `main(plugin)`.
- Each executable is a `[[bin]]` target of the plugin's existing
  library crate, so `cargo binstall <crate>` (and mise's
  `cargo:<crate>`) installs every executable the crate lists that has a
  release asset: `lsdocs-parser-markdown` installs `lsdocs-parser-myst`
  and `lsdocs-parser-pulldown-cmark`, `lsdocs-apidoc-clang` installs
  `lsdocs-apidoc-c` and `lsdocs-apidoc-cpp`, and `lsdocs-extras-plugin`
  installs `lsdocs-extras`. No new crates, no renames.
- Releases: built by each repository's tag workflow with the org's
  `build-bin.yml` (archives named as cargo-binstall expects) and
  released with the library crate under its existing prefixed tag
  (`lsdocs-parser-rst/v<version>`). The crate carries
  `[package.metadata.binstall]` for those tags, as the `lsdocs` crate
  does. `build-bin.yml` archives only the binary named like the
  package today; it gains an input listing the binaries to pack (default:
  the package's name), for the three crates above.
- pip: one package per executable (`lsdocs-parser-rst`), wheels with
  the binary (maturin `bindings = "bin"`, through `build-wheels.yml`).
- npm: one package per executable (`@lsdocs/parser-rst`) with the
  binary per platform (a main package plus platform packages as
  optional dependencies). The org's `build-npm.yml` builds napi addons,
  not executables, so this needs a new reusable workflow,
  `build-npm-bin.yml`. pip and npm packages are named after each
  executable, not the crate.
- lsdocs' dependency on the library crates must not grow: the
  executable's own dependencies (clap, if any) stay out of what lsdocs
  builds (a separate bin crate, or a default-off feature; the
  builder's call).
- A project uses one with:

  ```toml
  [[plugins]]
  name = "rst"
  command = ["lsdocs-parser-rst", "run-plugin"]
  ```

### First command: rst-linter (lsdocs-rst)

- parser-rst offers `rst-linter`, summary "Lint reStructuredText
  files", running what the `rst-linter` binary runs today (its clap
  arguments parsed from the command's args). The standalone
  `rst-linter` binary stays.
- `lsdocs rst-linter docs/ --fix` and `lsdocs-parser-rst rst-linter
  docs/ --fix` give the same result as `rst-linter docs/ --fix`.

### Docs (lsdocs.github.io)

- Configuration: using a plugin executable in place of a built-in, and
  where to install them.
- A "Plugin commands" section (`lsdocs <name>`, `lsdocs commands`).
- Authoring: declaring commands in each SDK; the program's
  `run-plugin` form.

## Order

As before, one tier of independent PRs at a time:

1. lsdocs-protocol (rc.8).
2. lsdocs-plugin-sdk (commands, the generated command line).
3. lsdocs (relay, `lsdocs commands`, `plugin-test`), with
   `nur bump` of every org crate to rc.8.
4. lsdocs-org (`build-bin.yml`'s binaries input, `build-npm-bin.yml`).
5. The plugin repositories (executables, packaging, rst-linter's
   command), then the docs.

## Testing

- Protocol: round-trip of `Capabilities.commands` and `command`.
- SDKs: a test plugin with a command, run as `run-plugin` over a pipe
  with a `command` request, and standalone; the exit code and the
  arguments arrive untouched.
- Host: `lsdocs <name>` with a `command` plugin and with a built-in;
  overrides win; clashes, unknown names, a crash during a command;
  exit codes; `lsdocs commands`; outside a project.
- rst-linter: `lsdocs rst-linter` matches the binary's output and exit
  code on the same files.
- Packaging: each executable's `--version` and `run-plugin` against an
  lsdocs build in CI (a project with the executable in place of the
  built-in builds the same output).

## Left to the builder

- Each SDK's command API in its language's idiom.
- The bin crate or feature layout per repository.
- Timeouts for the discovery start (the 30 s `initialize` limit applies).
- How `lsdocs commands` formats its list.
