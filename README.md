# lsdocs

A documentation processor whose parsers, transformers and renderers are
**plugins** talking to a **host** over an LSP-style protocol: msgpack-rpc
messages, length-prefixed, over stdio or a named pipe / unix socket.
First-party plugins also run in-process, with no serialization. Plugins
can be written in Rust, Python or Node.js.

Its most common use is building a static website (with the `render-html`
plugin). `render-latex` makes the same project a book, for XeLaTeX and
LuaLaTeX (`lsdocs build --format latex`), and a render plugin can produce
other formats.

This repository holds the host and the `lsdocs` command line tool
(`build`, `lint`, `serve`, `lsp`, `init`, `shapes`, `commands`); the protocol, the SDKs, the parsers and the
other plugins are the organization's other repositories
(https://github.com/lsdocs; the map is in ARCHITECTURE.md, "The split").
Documentation: https://lsdocs.github.io.

Progress is logged to stderr, one line per pipeline phase; `-q` shows
only warnings and errors, `-v` adds debug output and timings, `-vv`
traces each document, and `LSDOCS_LOG` (an `EnvFilter` directive) replaces
all three. In a terminal, `lsdocs serve` takes single-key commands: `r`
restarts the plugins and rebuilds, `d` switches debug output on and off,
`h` lists the keys, and `q` quits.

`lsdocs lint [PATHS]...` lists the project's lint findings and parser
problems, those in doc comments included, at their own severity (not
broken links or other build problems); it runs the build up to rendering
and writes no output. `--fix` applies the safe fixes, `--format json`
prints JSON, and it exits with 1 when something at `--level` (default
`warning`) or above is listed, 2 when the build fails.

`lsdocs lsp` is a language server (LSP 3.17 over stdio) for editors: for
the project (the nearest `lsdocs.toml`) of each open document, it shows
parser problems and lint findings as you type and the build's problems
(broken links) on save, offers lint fixes as code actions (one by one,
or all safe ones), completes directive, role and option names, shows
what a directive or role does on hover, and goes to the target of a
cross-reference. It logs to stderr, and warnings and errors also to the
editor.

`lsdocs build` makes a website; `--format NAMES` names the formats to
make instead, such as `--format html,pdf`, each rendered by the first
plugin in the config that renders it. Several are made at the same time.
One that fails does not stop the others, but the command then exits
with 1.

`lsdocs build --graph` prints the order the plugins' hooks run in, and
`lsdocs shapes` each collection's writers and readers with the shape each
declared (`--rust` prints a `#[derive(Shape)]` type for each shape). Both
are about the build of one format (`--format`).

`lsdocs build version VERSION [--alias NAME]... [--default] [--title
TEXT]` builds one version of the docs into its own folder of the output
folder (`site/2.1/`), next to versions built before: it sets `[project]
version` and asks every plugin to build that version, which the
`versions` builtin (https://github.com/lsdocs/lsdocs-versions) does,
keeping `versions.json` and alias redirects next to the version folders.
`build`'s options go on either side of `version`.

A plugin may offer commands: command-line tools of its own, such as
parser-rst's `rst-linter`. In a project, `lsdocs <name> [args...]` runs
one of its plugins' commands, with the arguments untouched, the user's
working directory, stdin, stdout and stderr, and exits with the command's
exit code (1 for one outside 0 to 255); `lsdocs commands` lists them,
with their plugins. lsdocs' own subcommands come first: a plugin's
command named like one is reached only through the plugin's executable.
Outside a project, run the plugin's executable directly
(`lsdocs-parser-rst rst-linter`).

The built-in plugins are default features of the `lsdocs` crate, one per
builtin (`parser-myst`, `render-html`, `apidoc-python`, ...); without
them (`--no-default-features`) lsdocs builds with none.

## Known limitations

- A plugin that fails to start, or exits during a build, fails that
  build (with its exit status). `lsdocs serve` starts it again before the
  next rebuild; a running build is never resumed with a restarted plugin.
- Hooks on one document run one at a time, in order (stage, then
  priority). A document's hook waits for a project hook only if it reads
  what that hook writes (or it generates pages); different documents
  advance independently.
- `lsdocs serve` reads keys only when stdin and stderr are both a
  terminal; otherwise Ctrl+C stops it, as before. Progress is logged one
  line per phase (`start`, `parse`, `transform`, `render`, `write`), not
  per document (`-vv` logs each document).
- `lsdocs lsp` gives the editor's unsaved text to the host only: a plugin
  that reads files itself (parser-rst's `include`) sees the saved file.
- In `lsdocs lsp`, a new file joins its project when it is first saved,
  and go to definition is as fresh as the last save (positions are not
  mapped through edits since).
- In `lsdocs lsp`, a document opened before its `lsdocs.toml` exists
  stays outside any project until it is opened again.
- `lsdocs lsp` answers requests in order and ignores `$/cancelRequest`.
  Without the editor watching files for it, it checks the config files
  itself every second; when the editor watches them, paths are sent as
  glob patterns unescaped (a `[`, `{` or `*` in a path is read as one).

- `lsdocs <name>` and `lsdocs commands` start every plugin of the project
  to learn the commands they offer (all at once), each time; nothing is
  cached.

## TODO

The open items of the host and the CLI, and the organization's, are
issues, gathered in the organization's roadmap project
(https://github.com/orgs/lsdocs/projects/1).
