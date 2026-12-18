# lsdocs

A documentation processor whose parsers, transformers and renderers are
**plugins** talking to a **host** over an LSP-style protocol: msgpack-rpc
messages, length-prefixed, over stdio or a named pipe / unix socket.
First-party plugins also run in-process, with no serialization. Plugins
can be written in Rust, Python or Node.js.

Its most common use is building a static website (with the `render-html`
plugin), but what it outputs is up to the renderer: a render plugin can
produce other formats, such as LaTeX or PDF.

This repository holds the host and the `lsdocs` command line tool
(`build`, `lint`, `serve`, `init`, `shapes`); the protocol, the SDKs, the parsers and the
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
problems at their own severity (not broken links or other build
problems); it runs the build up to rendering and writes no output.
`--fix` applies the safe fixes, `--format json` prints JSON, and it
exits with 1 when something at `--level` (default `warning`) or above
is listed, 2 when the build fails.

`lsdocs build --graph` prints the order the plugins' hooks run in, and
`lsdocs shapes` each collection's writers and readers with the shape each
declared (`--rust` prints a `#[derive(Shape)]` type for each shape).

`lsdocs build version VERSION [--alias NAME]... [--default] [--title
TEXT]` builds one version of the docs into its own folder of the output
folder (`site/2.1/`), next to versions built before: it sets `[project]
version` and asks every plugin to build that version, which the
`versions` builtin (https://github.com/lsdocs/lsdocs-versions) does,
keeping `versions.json` and alias redirects next to the version folders.
`build`'s options go on either side of `version`.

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
- `lsdocs serve` reloads a theme directory or its overrides only after a
  restart: the `r` key, a change under `.config/`, or a new run.
- `lsdocs serve` reads keys only when stdin and stderr are both a
  terminal; otherwise Ctrl+C stops it, as before. Progress is logged one
  line per phase (`start`, `parse`, `transform`, `render`, `write`), not
  per document (`-vv` logs each document).

## TODO

The open items of the host and the CLI, and the organization's, are
issues, gathered in the organization's roadmap project
(https://github.com/orgs/lsdocs/projects/1).
