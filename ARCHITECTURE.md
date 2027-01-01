# lsdocs architecture

lsdocs is a documentation processor written in Rust. Its extension model
borrows the Language Server Protocol's design: parsers, transformers and
renderers are **plugins** that talk to a central **host** over an RPC
protocol. A plugin can be written in any language. First-party plugins
can run in-process at no IPC cost, and Python and Node.js plugin authors
get bindings that hide the protocol plumbing.

This file holds the principles the code follows, the map of the
organization's repositories, and the standing design decisions. The plan
is the organization's GitHub project
(https://github.com/orgs/lsdocs/projects/1); how lsdocs got here is in
[HISTORY.md](HISTORY.md).

## Guiding principles

- **One contract, many transports.** In-process and out-of-process plugins
  implement the same traits and go through the same `Peer` interface.
- **The wire format is the public API.** JSON Schema is the source of truth for
  every type that crosses a process boundary. Bindings and non-Rust clients are
  generated from it.
- **Own the protocol stack.** `lsp-types`, `tower-lsp` and similar crates are
  references only. They're editor-specific and pin outdated transitive
  dependencies.
- **Dependencies only point downward.** Data crates know nothing about RPC, and
  plugins never depend on the host.
- **Libraries stand alone.** `lsdocs-rst` and the API documentation framework
  are useful outside lsdocs: they depend on nothing from it, and lsdocs plugins
  are thin adapters over them.
- **Conformance over resemblance.** Where lsdocs implements something with a
  reference implementation (docutils, Sphinx, the zensical theme), it is
  tested against that implementation's output, not against a reading of its
  docs.
- **Errors, not panics.** A bad document, plugin or file is a diagnostic or
  an error, never a crash. Clippy denies `unwrap`, `expect` and `panic!`
  outside tests (decided after Phase 9; see AGENTS.md).


## The split (2026-11-19)

The monorepo (gitlab.com/2bndy5/lsdocs, kept as an archive) was split into
the repositories of the GitHub organization
[lsdocs](https://github.com/lsdocs), for faster CI and smaller working
sets (design: `docs/superpowers/specs/2026-11-19-repo-split-design.md`
there). Each repository depends only on those above it, through Cargo git
dependencies (nothing is published); its README has its Known limitations
and TODO.

| Repository | Holds |
|---|---|
| lsdocs-doctree | the document tree |
| lsdocs-protocol | `config`, `protocol`, the spec, schemas and fixtures |
| lsdocs-plugin-sdk | `rpc`, the Rust SDK, `plugin-sdk-bindings`, the Python and Node.js SDKs |
| lsdocs-rst | `lsdocs-rst`, `parser-rst`, its Python and Node.js bindings |
| lsdocs-markdown | `parser-myst`, `parser-pulldown-cmark` (one per Markdown dialect) |
| lsdocs-apidoc | the API documentation framework |
| lsdocs-apidoc-python, -typescript, -rust, -clang, -lua | the language packages |
| lsdocs-ext-ref | `ext-ref` (inventories: references out, `objects.inv` export) and `ext-links` |
| lsdocs-sphinx-addons, lsdocs-extras, lsdocs-render-html, lsdocs-render-latex, lsdocs-transform-toc, -links, -nav, -highlight | one plugin each |
| lsdocs (this one) | the host, the CLI and its end-to-end tests, this map |
| lsdocs-bench | the benchmarks |
| lsdocs.github.io | the documentation site |


## Decision: the plugin graph

Plugins declare their hooks (stage, scope, priority, reads, writes) and
the host builds one graph from them at startup. It orders the hooks by
stage, then priority (0–999, lower first, default 500), then config
order, and schedules a build from that order instead of running the
transformers one after another. Since protocol 1.0-rc.5 priorities
replace the data-flow ordering and `before` / `after` of the original
proposal
([`spec/proposals/plugin-graph.md`](https://github.com/lsdocs/lsdocs-protocol/blob/main/spec/proposals/plugin-graph.md));
the rules are in lsdocs-protocol's `spec/wire.md` ("Ordering").
`lsdocs build --graph` prints the order.
