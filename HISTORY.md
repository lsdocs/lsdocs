# lsdocs history

The detailed record of the build-out phases, moved here from `ROADMAP.md`:
phases 0-9 when the roadmap was rewritten for the next stage, phases
10-14 when the roadmap moved to the organization's GitHub project
(https://github.com/orgs/lsdocs/projects/1). What each phase did, the
decisions made along the way and why, and measurements. Kept as it was
written, so some "planned" notes have been done or changed since, and
open items are tracked in the project.

## Phase 0: Skeleton

**Goal:** an empty workspace that builds, tests and enforces the dependency
graph.

- [x] Cargo workspace with all crates stubbed, shared `[workspace.package]` and
      `[workspace.dependencies]`.
- [x] `rust-toolchain.toml`, `rustfmt.toml`, clippy config (workspace lints).
      MSRV is 1.89 (raised from 1.85, the edition 2024 minimum, in Phase 4
      for `serde-saphyr` 2.x).
- [x] Dev tasks are nushell scripts run through `nur` (`nurfile`, `scripts/`).
      `nur ci` runs the local subset of CI.
- [x] CI on Windows, macOS and Linux: fmt, clippy, test, script tests, MSRV
      check, `cargo deny` (licenses and advisories), all via `nur` tasks.
      Written but not yet run on GitHub.
- [x] Dependency-direction check: `nur check-deps` checks each crate's direct
      workspace dependencies against an allowlist in `scripts/check-deps.nu`.
- [x] License: `Apache-2.0 OR MIT` (`LICENSE-APACHE`, `LICENSE-MIT`). Crates
      stay `publish = false` until package names are checked.

**Exit:** `cargo test --workspace` passes in CI on all three operating systems.

## Phase 1: Core types

**Goal:** stable, serializable data types and a published schema.

### `doctree`
- [x] Core node kinds: Section, Heading, Paragraph, List/ListItem,
      BlockQuote, CodeBlock, Table/TableRow/TableCell, ThematicBreak, Raw,
      Text, Emphasis, Strong, InlineCode, Link, Image, LineBreak.
- [x] `Custom { kind, attrs, children }` extension node, selected as
      `custom:<kind>`.
- [x] `Span { start, end }` (byte offsets) on every node. The file lives once
      on `Document::source` rather than on every span.
- [x] Document metadata (front matter) as a map of JSON-like values.
- [x] Decision: owned nested tree. Revisit arena + `NodeId` only if patching
      (Phase 6) needs it.

### `config`
- [x] `lsdocs.toml`: `[site]` (title, base URL, theme), `[build]` (source and
      output dirs), `[[plugins]]`. Unknown keys are rejected.
- [x] Plugin entry: exactly one of `builtin`, `command`, or `runtime` +
      `module`/`entry`; `transport`, `files` globs, free-form `options`.
      Phases and node kinds come from the plugin's capabilities instead.
- [x] Validation reports every problem at once, with its location. Overrides
      layer env (`LSDOCS_*`) then CLI on top. The crate does no I/O.

### `protocol`
- [x] Lifecycle: `initialize`, `initialized`, `shutdown`, `exit`.
- [x] Phases: `parse`, `transform/collect`, `transform/apply`, `render`.
- [x] Notifications: `diagnostics`, `progress`, `log`, `$/cancel`.
- [x] Capabilities: per-phase (parse extensions, transform node selectors and
      `collect`, render formats), `max_concurrency`; `protocol_version` in the
      handshake (0 = unstable until v1).
- [x] `Diagnostic` modeled on LSP (severity, message, source, span, code).
- [x] `Request`/`Notification` traits tie each method name to its types.

### Serialization rules (msgpack)
- [x] Structs always encode as **maps**: `protocol::msgpack::encode` wraps
      `rmp_serde::to_vec_named`. Never positional arrays.
- [x] Node kinds are **internally tagged** (`{"type": "heading", ...}`), a
      deliberate change from the original plan: it is the most natural shape
      for Python dicts and TS discriminated unions. Decoding buffers each
      node; revisit with a custom deserializer if Phase 7 benchmarks show it
      matters.
- [x] `snake_case` field names everywhere; optional fields omitted when
      empty; unknown fields ignored (except in `lsdocs.toml`).
- [x] `serde_bytes` for binary payloads (render output).
- [x] No msgpack `ext` types.

### Schema and compatibility
- [x] `tools/gen` (`nur gen`) writes JSON Schemas to `schema/` for the
      document, `lsdocs.toml` and every message. A test fails if the
      checked-in files are stale.
- [x] Golden fixtures in `fixtures/`: each example value as `.msgpack` plus a
      `.json` twin. `nur test fixtures` decodes the msgpack with nushell's own
      decoder and compares, catching struct-as-array regressions. A Python
      decoder check moves to Phase 5, alongside the bindings.

**Exit:** every protocol type round-trips through msgpack, and the fixtures
decode correctly outside Rust (nushell now, Python in Phase 5). Done.

## Phase 2: RPC layer

**Goal:** a symmetric, transport-agnostic RPC peer.

- [x] Decision: plain **msgpack-rpc** envelopes (`[0,id,method,params]`,
      `[1,id,err,result]`, `[2,method,params]`). Params are the msgpack-rpc
      argument array: `[]` or `[params]`.
- [x] Framing: u32 big-endian length prefix, 64 MiB default limit. Oversized
      outgoing messages are rejected before sending; an oversized incoming
      frame ends the connection. Bare (unframed) msgpack is not implemented;
      add it only if a real msgpack-rpc client needs it.
- [x] `Peer` + `Router` + `Connection`: bidirectional requests and
      notifications, typed handlers, out-of-order responses, `$/cancel` both
      ways (dropping or timing out a request cancels it), graceful shutdown
      that lets in-flight handlers answer.
- [x] Tracing, concurrency limit and request timeouts as connection
      `Options` rather than tower layers, which avoids the `tower` dependency.
- [x] Transports: stdio, named pipe / unix socket (`LSDOCS_PIPE`), and an
      in-memory pair. Typed in-process plugins with no serialization move to
      Phase 3, where the SDK traits they call exist.
- [x] Stdout protection (`transport::protect_stdout`): duplicate the real
      stdout and point stdout at stderr (`DuplicateHandle` + `SetStdHandle` +
      CRT `_dup2` on Windows, `fcntl`/`dup2` elsewhere).
- [x] Wire tracing: every frame is logged as JSON on the `lsdocs_rpc::wire`
      tracing target. The CLI's `--trace-rpc` flag will enable it (Phase 3).
- [x] `spec/wire.md`: first draft of the wire protocol.

- [x] stdio reads stdin on a detached thread, so a plugin that ends its
      connection exits even while the host still holds its stdin open
      (tokio's own stdin cannot be cancelled and hung shutdown).

**Exit:** an echo peer passes the same integration test suite over stdio, a
pipe/socket and in-memory. Done on Windows and Linux (WSL Ubuntu); macOS not
yet run.

## Phase 3: Plugin SDK and minimal host

**Goal:** an end-to-end build with stub plugins.

### `plugin-sdk`
- [x] `Parser`, `Transformer`, `Renderer` traits (implementable with plain
      `async fn`); a `Plugin` bundles any of them, and capabilities follow
      from what it has.
- [x] `main(plugin)` / `serve(plugin)` handle the handshake, dispatch and
      shutdown over stdio or `LSDOCS_PIPE`. Phases a plugin lacks answer
      "method not found"; requests before `initialize` are refused.
- [x] `Context`: `site()`, `options()`, `log`/`info`/`warn`/`debug`,
      `progress`, `diagnostic`. Host callbacks (plugin -> host requests) are
      not needed yet, since `transform/apply` already carries the collected
      data; add them when a plugin needs one.
- [x] Typed in-process path: the host calls a builtin `Plugin` directly, with
      no serialization (moved from Phase 2).

### `host`
- [x] Plugin startup from config: builtins in-process; `command`, Python
      (`python -m`) and Node runtimes as child processes over stdio or a
      pipe; handshake with timeouts and protocol version check. Shutdown is
      `shutdown` -> `exit` -> wait, killing a plugin that does not exit. A
      plugin that fails to start fails the build (no restart policy yet).
- [x] Sequential pipeline: discover -> parse -> collect -> apply -> render ->
      write. Files no parser claims are copied as assets; hidden files are
      skipped; `files` globs limit what a plugin sees.
- [x] Routing: a transformer only receives documents containing a node kind
      it selects. Sending just the matching subtrees moved to Phase 7,
      alongside patch-based responses.
- [x] Collected data is merged per document (`{source: data}`) between the
      `collect` and `apply` passes.
- [x] Diagnostics are reported as `severity[code]: file:line:col: message`;
      any error diagnostic makes `lsdocs build` exit non-zero.

### `cli`
- [x] `lsdocs build` (`--config`, `--source-dir`, `--output-dir`,
      `--base-url`), `lsdocs init`, global `-v`/`-vv` and `--trace-rpc`.
      `LSDOCS_LOG` overrides log filtering.
- [x] Hidden `lsdocs plugin <name>` serves a builtin out-of-process, so every
      first-party plugin has an out-of-process form without its own binary.

### First-party plugins (minimal versions)
- [x] `parser-markdown`: front matter, headings, fenced code, paragraphs.
      Inline markup is plain text until Phase 4.
- [x] `transform-toc`: collects headings, inserts a `custom:toc` list of
      links; `depth` option.
- [x] `render-html`: standalone escaped HTML pages covering every node kind.

**Exit:** `lsdocs build` runs a parser, a transformer and a renderer
in-process, over stdio and over a pipe, with byte-identical output. Done on
Windows and Linux (WSL).

## Phase 4: First real site

**Goal:** Markdown in, HTML out.

- [x] `parser-markdown` on `pulldown-cmark`: CommonMark plus tables and task
      lists, every node with its byte span. YAML (`---`) or TOML (`+++`) front
      matter, with invalid front matter reported as a warning. Heading ids
      from `{#id}` or a unique slug. Raw HTML becomes `raw` nodes.
- [x] `render-html`: a `minijinja` page template with a built-in default theme
      (light/dark, no external assets), or a custom one via the `template`
      option, resolved against the site root. (Asset copying is done by the
      host since Phase 3.)
- [x] `SiteInfo.root` added to the protocol, so plugins can resolve paths
      from their options even when running in-process.
- [x] Each plugin ships as a lib (in-process) and runs out-of-process via
      `lsdocs plugin <name>` (done in Phase 3, instead of one bin each).
- [x] Links between documents are rewritten (`guide.md#x` -> `guide.html#x`).
      Checking that targets exist is Phase 6 link validation.
- [x] `examples/sample-site` (`nur sample`) with `insta` snapshots of every
      page (`nur snapshots` to re-record).
- [x] MSRV raised from 1.85 to 1.89 for `serde-saphyr` 2.x; `if let` chains
      are now available.

**Exit:** a multi-page sample docs site builds and renders correctly. Done.
Snapshots match on Windows and Linux (WSL). The 1.89 MSRV build itself has
not been checked locally (toolchain not installed).

## Phase 5: Python and Node.js bindings

**Goal:** plugin authors in Python and Node never deal with framing, the
handshake or dispatch. The two APIs follow each language's idioms rather than
matching exactly.

### `sdk-dynamic` (done)
- [x] `DynamicPlugin`: value-based handlers (`Fn(Value, Context) -> Future<Result<Value>>`)
      turned into an SDK `Plugin`, so capabilities, dispatch, cancellation
      and shutdown all stay in Rust.
- [x] Shorthand results for handlers: a bare document, any collect value,
      or a render string; `source` and `extension` filled in.
- [x] All protocol behavior lives here or below, never in a binding.

### 5a: Python (`bindings/python`) (done)
- [x] pyo3 0.30 + maturin, one `abi3` wheel for Python >= 3.10.
- [x] Decorator API: `@plugin.parse(extensions=...)`, `@plugin.collect`,
      `@plugin.transform(nodes=...)`, `@plugin.render(formats=...)`,
      `plugin.serve()`.
- [x] Sync handlers, run on a blocking thread holding the GIL while the
      protocol runs with the GIL released. Exceptions reach the host with
      their traceback.
- [x] `async def` handlers: coroutines run on one persistent asyncio loop
      (a daemon thread), awaited from the handler thread with the GIL
      released. Loop-bound objects survive across calls, and with
      `max_concurrency > 1` async handlers overlap. Pure Python; no
      `pyo3-async-runtimes` needed.
- [x] Params passed as dicts (`pythonize`); results converted back,
      including `bytes` for render output.
- [x] `max_concurrency = 1` by default (GIL); revisit for free-threaded
      builds.
- [x] `serve()` redirects `sys.stdout` to stderr (on top of the fd-level
      protection in `rpc`).
- [x] `Context`: `site`, `options`, `log`/`info`/`warn`/`debug`, `progress`,
      `diagnostic`.
- [x] `lsdocs_plugin.testing`: an in-process fake host for pytest.
- [x] Hand-written `_native.pyi` stubs and `py.typed`. pyo3's own stub
      generation is not mature enough yet; revisit later.
- [ ] `TypedDict`s for params, results and nodes generated from `schema/`.
- [x] `examples/transform_toc.py`: a Python port of `transform-toc`. Over
      stdio, over a pipe and via `runtime = "python"`, it renders the sample
      site byte-identically to the Rust plugin.
- [x] Every file in `fixtures/` decodes with Python's `msgpack` to its JSON
      twin.
- [x] `nur test python` (in `nur ci`): builds the extension with maturin and
      runs pytest, with a venv per platform.
- [x] Decision: a private uv workspace at the repo root (`pyproject.toml`,
      `package = false`) with `bindings/python` as a member, so there is one
      lockfile and one venv for all Python in the repo.

### 5b: Node (`bindings/node`) (done)
- [x] napi-rs 3, `definePlugin({ name, parse, collect, transform, render }).serve()`.
- [x] Handlers are weak threadsafe functions (they don't keep the event loop
      alive); sync or `async` handlers both work, and returned Promises are
      awaited in Rust. Values cross as JSON strings.
- [x] `serve()` returns a Promise that resolves on shutdown.
- [x] `serve()` redirects `process.stdout.write` to stderr.
- [x] `Context` (`site`, `options`, logging, progress, diagnostics). Events
      reach the host when the handler finishes, not as they happen.
- [x] `@lsdocs/plugin/testing`: an in-process fake host, used with the
      built-in `node:test` runner (no vitest dependency).
- [x] Hand-written `index.d.ts` (nodes, params, results, context); the example
      is type-checked against it with `tsc --checkJs`.
- [ ] `.d.ts` types generated from `schema/`.
- [x] `examples/transform-toc.js`: a JS port of `transform-toc`, byte-identical
      to the Rust plugin over stdio, a pipe and `runtime = "node"`.
- [x] Every file in `fixtures/` decodes with `@msgpack/msgpack`.
- [x] `nur test node` (in `nur ci`) builds the addon with plain cargo, since
      napi's CLI can't write atomically on WSL's `/mnt/c`. `nur gen node`
      regenerates the committed loader (`native.js` / `native.d.ts`).
      Node.js comes from `PATH`, or from fnm.

### 5c: Packaging
- [ ] Release CI: wheels and per-platform npm packages for win/mac/linux on
      x64 and arm64, plus linux-musl.
- [ ] Binding packages declare their protocol version; the host rejects a
      mismatch with a clear error. (The host check exists since Phase 3; the
      packages report `PROTOCOL_VERSION`.)
- [ ] Type-check generated `.pyi` / `.d.ts` types against the fixtures.
- [ ] Free-threaded Python wheels. The `abi3` wheel cannot load on
      free-threaded builds (3.13t/3.14t), so these need one version-specific
      wheel each (`cp313t`, `cp314t`); pyo3 0.30 falls back to that
      automatically when built against a free-threaded interpreter. From
      Python 3.15, a single `abi3t` wheel (pyo3's `abi3t-py3*` features) can
      cover them. The code is already free-threading-ready: pyo3 modules
      default to `gil_used = false`, and nothing relies on the GIL for
      correctness. Not yet run on a free-threaded build. Consider raising the
      default `max_concurrency` there (`sys._is_gil_enabled()`), keeping 1
      since parallel sync handlers need thread-safe plugin code.

**Exit:** the Python and TS `transform-toc` plugins pass the shared test suite
and install from built wheels and npm tarballs. Done for both, built and
installed locally; release wheels and npm packages are 5c.

## Phase 6: Transformers and cross-document features

Split into three branches: 6a links, 6b navigation and sitemap, 6c syntax
highlighting.

### 6a: Links (done)
- [x] `SiteInfo.files`: the host discovers files before starting plugins
      and sends every source file (documents and assets) in `initialize`,
      so transformers can check links to images and other assets.
- [x] `transform-toc` nests deeper headings under the one before them (the
      Python and JS ports too).
- [x] `transform-links` (new builtin), using `transform/collect` ->
      `transform/apply`:
  - link and image checking: `broken-link` and `broken-anchor` warnings
    with spans; external URLs are not checked;
  - cross-references: a link with no text (`[](guide.md#setup)`) takes the
    title of the heading or page it points to;
  - backlinks (`backlinks = true`): a `custom:backlinks` list of the pages
    linking here.
- [x] `render-html`: `#` anchor links on headings (`heading_anchors`,
      default on). Link rewriting was done in Phase 4.
- [x] `plugin_sdk::testing`: a context that drops events, and
      `run_transform`, which runs collect then apply like the host.

### 6b: Navigation and sitemap (done)
- [x] `transform-nav` (new builtin): collects titles and `nav_title` /
      `nav_order` / `nav_exclude` front matter, then gives every document a
      `nav` metadata entry: a tree following the source directories (a
      directory's `index` page titles its section), with the current page
      marked and `prev`/`next` links. Each page carries the whole tree, so
      metadata grows with the site; revisit in Phase 7 if it matters.
- [x] `render/site` (new request): sent once after rendering to a renderer
      whose capability says `site: true`, with every rendered page (source,
      output path, metadata). It returns extra files; the host rejects paths
      that leave the output directory or replace a rendered page.
- [x] `render-html`: writes `sitemap.xml` through `render/site` when
      `base_url` is absolute (decided: part of the HTML renderer, not a
      separate phase or host feature); front matter `sitemap: false` leaves
      a page out. The default theme shows `page.nav` as a sidebar with
      previous/next links, and templates get a `link` filter that maps
      source links to outputs.
- [x] Shared helpers: `doctree::plain_text`, `Document::title` and
      `plugin_sdk::relative_path` replace copies in the plugins.
- `render/site` support in `sdk-dynamic` and the bindings moved to
  Phase 7.

### 6c: Syntax highlighting (done)
- [x] `transform-highlight` (new builtin; decided: a transformer plugin, so
      highlighting can be swapped out). It uses `syntect` (pure-Rust
      `fancy-regex` backend) with `bat`'s syntaxes from `two-face`, since
      `syntect`'s own set lacks TOML and TypeScript. Each highlighted block
      becomes a `custom:highlight` node whose `attrs.html` holds the HTML
      and whose child is the original `code_block`, so other renderers can
      fall back to it. Tokens carry `hl-`-prefixed scope classes; the
      default theme colors them for light and dark. Options: `languages`,
      `aliases`.
- [x] `render-html` writes `custom:highlight` nodes' HTML as is.
- Note: `syntect` 5 depends on `bincode` 1.3, which has an "unmaintained"
  RustSec advisory; `nur deny` may need an exception until `syntect`
  moves off it.

Patch-based `transform` responses moved to Phase 7 (decided): they are a
performance feature, to be decided with the benchmarks there.

### 6d: Parser/transformer contract

**Goal:** what a parser hands to transformers is the same shape whatever the
source format, so a reStructuredText parser (Phase 8) or a third-party
parser works with every first-party transformer and renderer unchanged.
Today the contract is implicit and Markdown-shaped: flat headings, ids
slugged by the Markdown parser, cross-document links as `.md` URLs, and no
nodes for admonitions, footnotes and the like.

Decided:

- **Nested sections are canonical.** Parsers wrap content in `section`
  nodes: the section's title heading first, its subsections nested inside.
  The anchor id lives on the `section`; `heading.id` remains only for
  headings outside the section tree (e.g. inside a block quote).
- **The host assigns generated ids.** Parsers set only explicit ids
  (`{#id}`, RST labels). After parsing, the host gives every section (and
  stray heading) without an id a slug of its title, unique within the
  document, the same way for every format and plugin language. The slug
  rules move from `parser-markdown` to the host and into `spec/`.
- **Common constructs become core node kinds:** `admonition` (`kind`,
  optional title), definition lists, footnote references and definitions,
  `math` (inline or display), `figure` (content plus caption), and
  `anchor` (a zero-width link target, e.g. an RST label before a
  paragraph). Format-specific extras stay `custom:*`.
- **Links carry structured targets.** `Link` gains an optional `target`:
  a document (source path) and/or an anchor, or an unresolved label. The
  host fills `target.document` for any relative `url` that resolves to a
  parsed document, so parsers need no path logic; RST's `:doc:`/`:ref:`
  set it directly. `transform-links` resolves labels site-wide; renderers
  map a target's document to its output path instead of guessing from the
  `.md` extension. `url` stays for external links.

Steps (one branch each, in order):

- [x] 6d-1 Doctree and protocol: `section` as described, the new node
      kinds, `Link.target`; schemas, fixtures, `spec/` and the bindings'
      type declarations (`index.d.ts`) updated.
- [x] 6d-2 Host normalization after parse: slug ids (moved from the
      parser), `Link.target` for relative links to documents, a warning for
      duplicate explicit ids.
- [x] 6d-3 `parser-markdown`: build sections from heading levels; GitHub
      alerts (`> [!NOTE]`) as admonitions; footnotes, definition lists and
      math via `pulldown-cmark` options; no more slugging.
- [x] 6d-4 Transformers: `transform-toc` walks sections (and its Python
      and JS ports), `transform-links` uses targets, section ids and
      `anchor` nodes and resolves labels, `transform-nav` takes titles from
      sections.
- [x] 6d-5 `render-html`: `<section id>`, anchor links on section titles,
      the new node kinds, output URLs from link targets; snapshots
      re-recorded and reviewed.
- 6d-3 to 6d-5 landed as one commit: once the parser emits sections, the
  transformers and the renderer must follow for the build to stay correct.
  Also in it: `transform-links` resolves `label` targets (`broken-label`,
  `ambiguous-label`); `transform-nav` items carry their `source`, and
  `render-html` templates get a `page_url` filter that maps a source path
  to its output; display math renders as a `<span>`, since it can sit
  inside a paragraph.
- Later: render footnote definitions together at the end of the page
  rather than where they appear in the source.

## Phase 7: Developer experience and performance

Split into branches, in order:

### 7a: Parallel pipeline and benchmarks (done)
- [x] Parse, collect, apply and render run across documents in parallel
      (on the runtime's worker threads, so in-process plugins use every
      core), each plugin limited to its `max_concurrency` (default: the
      number of CPUs). Output and diagnostic order stay deterministic.
- [x] Benchmarks (`nur bench`, `scripts/bench.nu`): a generated site of N
      pages built in-process, over stdio and over a pipe, and with growing
      page sizes, to measure out-of-process cost and tree size vs. latency.
- [x] Decided: no patch-based `transform` responses for now. The numbers
      (below) showed the cost was decoding and repeated data, not tree
      size on the wire:
  - Decoding a document was about 8x slower than encoding it, because
    serde's derived decoder for internally tagged enums buffers every
    node. `Node` now has a hand-written `Deserialize` that reads `type`
    first (our encoder always writes it first) and falls back to buffering
    otherwise: 2.6 ms -> 0.96 ms for a 160 KB page.
  - Every `transform/apply` carried the whole collected map, so
    out-of-process cost grew with the square of the page count. A new
    `transform/collected` request sends it once per pass; the SDK fills
    it back into each apply, so handlers and the bindings see no change.

Results (Windows, release build, median of 3; pages with 5 sections
unless noted):

| Case | Before | After |
|---|---|---|
| 201 pages, in-process | 713 ms | 500 ms |
| 201 pages, stdio | 1064 ms | 854 ms |
| 21 pages x 200 sections, stdio | 1432 ms | 566 ms |
| 1001 pages, in-process | 4.3 s | 4.3 s |
| 1001 pages, stdio | 12.2 s | 9.8 s |

Still growing faster than the page count: `transform-nav` puts the whole
site's navigation into every page's metadata, which then goes to every
later plugin and the renderer. Sharing site-wide data once (rather than
per page) is an open question, below.

### 7b: Cache (done)
- [x] `Capabilities.cache` (new, optional): a plugin opts in to caching by
      declaring a key that covers every input besides the request, the
      site settings and its name, version and options (decided: opt-in, so
      a third-party plugin that reads other files is never cached wrongly).
      The SDK has `Plugin::cacheable()` and `Plugin::cache_key(..)`; all
      builtins opt in, `render-html` with a digest of its custom template.
- [x] The host caches parse, collect, apply and render results in
      `.lsdocs-cache/` at the site root (blake3 keys, one MessagePack file
      per entry, entries the last build did not use are deleted). Apply
      results are keyed on the page plus a digest of everything collected
      in that pass, so an edit that changes no collected data leaves the
      other pages' results valid. `lsdocs build --no-cache` bypasses it;
      `lsdocs init` writes a `.gitignore` for `site/` and the cache.
- [x] Cached results replay the diagnostics they carry; logs, progress and
      notified diagnostics are not replayed.

Results (201 pages, release build, median of 3): in-process 519 ms ->
490 ms fully cached; stdio 860 ms -> 606 ms. In-process, the plugin work
the cache saves is small next to file I/O on Windows (about 1600 cache
files read and 201 outputs written) and encoding pages for their keys.
Possible next steps, if it matters: one cache file instead of one per
entry, not rewriting unchanged outputs, and keeping everything in memory
in `lsdocs serve` (7c).

### 7c: Incremental rebuilds and `lsdocs serve` (done)
- [x] `lsdocs_host::Session`: plugins kept running between builds, the
      cache kept in memory, outputs only written when their content
      changed, and (from the second build on) files the build no longer
      produces deleted. A change to the set of source files restarts the
      plugins, since they get the file list at startup.
- [x] Decided: the content-hash cache is the dependency graph. Every
      result is keyed on all of its inputs, and apply results on a digest
      of the pass's collected data, so a change re-runs exactly the work
      whose inputs changed, including on other pages when shared data
      (titles, anchors, links) changes. Finer tracking (which pages read
      which collected entries) would need plugins to declare what they
      read; not needed so far.
- [x] `lsdocs serve` (`--host`, `--port`, plus the `build` flags): builds,
      serves the output over HTTP, and rebuilds on changes; open pages
      reload through a small script (server-sent events on
      `/__lsdocs/reload`) added to HTML responses only, not to the files.
      Editing `lsdocs.toml` starts a new session.
  - Decided: watching polls modification times and sizes every 250 ms
    instead of using OS file events (`notify`). No dependency (`notify` is
    CC0-1.0, not in our license allowlist), and polling also works on
    network and WSL `/mnt/c` mounts, where events often do not arrive.
  - Decided: a minimal HTTP/1.1 server on tokio (GET/HEAD of files only,
    `Connection: close`) instead of an HTTP framework. It is for local
    development, never production.

### 7d: Bindings (done)
- [x] `render/site` in `sdk-dynamic` and the Python/Node bindings, so
      renderers in those languages can write site-wide files (moved from
      Phase 6b): `@plugin.render_site` in Python, `renderSite` in
      `definePlugin` in Node, and `testing.render_site` /
      `testing.renderSite`. A handler may return just the list of files;
      each file's `output` may be text or bytes.

Phase 7 is complete.

## Phase 8: reStructuredText

**Goal:** a reStructuredText parser written in Rust that is useful on its
own, outside lsdocs, plus the `parser-rst` plugin built on it. Moved ahead
of the 1.0 work (decided): freezing the protocol now would slow early
development, and an open-source Rust RST parser fills a gap the wider
community has. Existing crates (`rst`/`rst_parser`, `oak-rst`, `parserst`,
`docutils-core`) are early or incomplete.

Decided:

- **A standalone library crate** (`crates/rst`, working name `lsdocs-rst`,
  `publish = false` until a neutral name is chosen and checked on
  crates.io). It depends on nothing from lsdocs, and as little else as
  possible. The lsdocs plugin converts its tree to the lsdocs doctree.
- **The tree mirrors docutils' doctree**: the same node kinds and
  attributes (`section`, `title`, `paragraph`, `bullet_list`,
  `field_list`, `target`, `reference`, `system_message`, ...), plus a
  byte span on every node. Familiar to RST and Sphinx users, and directly
  comparable with docutils.
- **Conformance is tested against docutils.** A dev-only harness (uv +
  docutils) parses test inputs with docutils and writes its pseudo-XML
  next to them (`nur gen rst`, committed like `fixtures/`); the Rust tests
  print our tree the same way and compare, so `cargo test` needs no
  Python. First against docutils' parser output before transforms, later
  after them. Docutils is never a runtime dependency.
- **Directives and roles: built-ins plus a registry.** The standard
  docutils directives and roles are built in (admonitions, `code`,
  `image`, `figure`, `math`, `contents`, ...), and callers can register
  more. Unknown ones become a generic node keeping the name, arguments,
  options and raw content, so callers (the lsdocs plugin, Sphinx-style
  tools) can handle them.
- Problems are reported the docutils way, as `system_message` nodes (with
  spans), never as a failed parse.

### 8a: Foundation (done)
- [x] The crate (`crates/rst`, `lsdocs-rst`, no dependencies), the
      docutils-style node model (`Element` with a `Kind`, sorted
      `Attributes` and children; `Text`; a byte `Span` on every node), and
      a pseudo-XML printer that matches docutils' byte for byte.
- [x] Input handling as docutils does it (`string2lines`): Python's line
      boundaries, tabs to 8-column stops, vertical tab and form feed as
      spaces, trailing whitespace removed, while spans keep pointing into
      the original text.
- [x] The conformance harness: `nur gen rst` runs docutils 0.23 (pinned,
      via `uv run --no-project`) on `crates/rst/tests/cases/*.rst` and
      writes `.pxml` files; `tests/conformance.rs` compares, with
      `cases/PENDING` listing cases expected to fail (a pending case that
      starts passing fails the test). It runs in `cargo test`, no Python.
- [x] A minimal parser (paragraphs only) to prove the loop: 6 of 12 cases
      match docutils; the 6 pending ones are 8b and 8c work.

### 8b: Block structure (done)
- [x] Sections (underline and overline adornments, the title hierarchy
      learned from the document), paragraphs, block quotes with
      attributions, bullet, enumerated, definition, field and option
      lists, literal blocks (`::`, indented and quoted), line blocks,
      doctest blocks, transitions, comments.
- [x] Explicit markup: footnotes, citations, hyperlink targets (named,
      anonymous, indirect), substitution definitions, and directives,
      which are reported as unknown (with docutils' own messages) until
      the registry in 8d.
- [x] Names and ids as docutils assigns them while parsing (implicit and
      explicit targets, duplicates as `dupnames` with their messages,
      `footnote-1`-style generated ids), and docutils' system messages
      with the same text, levels and line numbers.
- How: a port of docutils' state machine (`states.py`,
  `statemachine.py`) rather than a new design: the same states,
  transitions, nested machines and corrections, so edge cases (unindent
  warnings, short underlines, title style errors) come out the same. The
  line patterns are hand-written matchers (`src/patterns.rs`) instead of
  regular expressions: no regex dependency, and Python's lookarounds and
  backtracking order are spelled out. The one dependency is
  `unicode-normalization`, for docutils' NFKD-based ids and its
  combining-character column widths.
- Results: 52 conformance cases, 50 matching docutils byte for byte (the
  2 pending are inline markup and real directives). `nur fuzz rst`
  compares random block-level documents with docutils; about 8,000 of
  them, over seven seeds, all match (documents with inline markup are
  skipped until 8c).
- Deviations: tables are not recognized yet (8d), so their lines parse as
  text; spans inside tab-indented lines can be off by the tab's width.

### 8c: Inline markup (done)
- [x] Docutils' inline markup recognition rules (start and end strings,
      whitespace and punctuation), escapes, emphasis, strong, literal,
      interpreted text and roles, hyperlink references (named, anonymous,
      embedded URIs and aliases), inline targets, footnote, citation and
      substitution references, standalone URIs and email addresses.
- [x] The standard roles under their English names (`emphasis`, `code`,
      `math`, `sub`, `pep`, `rfc`, ...), with docutils' messages for
      unknown, unimplemented and option-less (`raw`) roles. Roles with
      options come with the `role` directive in 8d.
- How: a port of docutils' `Inliner`, again with hand-written matchers in
  docutils' backtracking order. The character classes the recognition
  rules use (openers, closers, delimiters, Python's `\w` and `\s`) and
  the URI schemes are generated from docutils and Python by
  `scripts/rst-tables.py` into `src/tables.rs` (part of `nur gen rst`),
  so they match exactly. Text nodes keep escapes as nulls while parsing,
  as docutils does, and lose them when the parse ends. Inline nodes have
  spans into the source.
- Found on the way, and matched: docutils adds a duplicate-name message
  to its parent only if that element may contain body elements (so not
  to a line block); a line block's first line is parsed in the block's
  parent.
- Results: 57 conformance cases, 56 matching (the pending one is real
  directives). `nur fuzz rst` now mixes sentences of inline markup into
  the block fragments and no longer skips anything: 16,000 documents
  over nine seeds, all matching.
- PEP and RFC references in plain text (`PEP 8`) stay off, as in
  docutils' defaults; settings to turn them on can come with the
  parser options later.

### 8d: Tables, directives and transforms
- [x] Grid and simple tables (8d-1): docutils' `tableparser` and table
      isolation ported, including its malformed-table messages and its
      East Asian width padding. Widths and combining characters now come
      from Python's `unicodedata` (generated tables) instead of a
      hand-written approximation. 62 conformance cases, 61 matching; the
      fuzzer has table fragments, and 18,000 documents match. A new test
      feeds the parser random character soup to check it never panics
      (docutils' table code backs up past a table's start in one case,
      and its line arithmetic then goes negative; we follow it there).
- [x] The standard directives (8d-2a): admonitions, topic, sidebar,
      rubric, the block quote variants, compound, container,
      parsed-literal, code, math, line-block, image, figure, raw,
      include, replace, unicode, class, role, default-role, title, meta,
      date, contents, sectnum, header, footer, target-notes and the test
      directive, with docutils' argument and option parsing and its
      option conversion messages; the `role` directive makes custom roles
      (per document, where docutils keeps them process-wide). Directives
      that leave work to a transform (`class`, `contents`, `sectnum`,
      `target-notes`) produce `pending` elements that print as docutils
      prints them. 69 conformance cases, all matching; the fuzzer has
      directive fragments, and 12,500 documents match.
- Decided: an unknown directive is reported the docutils way by default;
  a parser setting will keep a generic node instead (8d-2b, used by the
  lsdocs plugin).
- Deviations, matched in the conformance harness by docutils settings:
  no syntax highlighting (`syntax_highlight = none`; highlighting is
  `transform-highlight`'s job in lsdocs) and no file access
  (`file_insertion_enabled = false`, so `include` and `raw :file:` are
  disabled) unless the caller allows it later. `date` uses UTC.
- [x] 8d-2b: the table directives (`table`, `csv-table` with a port of
      CPython's `csv` reader and its error messages, `list-table`), the
      public extension API (`Directive` and `Role` traits with
      `DirectiveSpec`, `DirectiveContext` for nested and inline parsing,
      registered with `Parser::directive` and `Parser::role`, taking
      precedence over standard ones; custom roles from the `role`
      directive can be based on registered roles), and
      `Parser::keep_unknown_directives`, which turns an unknown directive
      into a `directive` element (name and argument attributes, options
      as a field list, content as a literal block) instead of docutils'
      messages. 71 conformance cases, all matching; 10,000 more fuzzed
      documents with table directives match.
- [x] Transforms, part one (8d-3a): `Parser::transforms(true)` runs
      docutils' transforms after parsing, in docutils' priority order:
      substitutions, target propagation, anonymous and indirect
      hyperlinks, footnote numbering and symbols, external and internal
      targets, transitions, dangling references, and the `class`
      directive's pending element. Off by default, like docutils' parser
      alone. As in `publish_doctree`, the transforms' own messages stay
      out of the tree; the `problematic` elements replacing bad references
      point to them by id, and the ids are numbered as docutils numbers
      them. `nur gen rst` also writes each case's transformed tree
      (`.tpxml`), compared by a second conformance test with its own
      `cases/PENDING-TRANSFORMS`; `nur fuzz rst --transforms` compares
      transformed trees. 65 of 71 cases match after transforms; every
      fuzz mismatch left needs the transforms of 8d-3b.
- Found and matched: docutils keeps the nodes it noted while parsing even
  when they never reach the tree (a directive's title parsed and then
  discarded with the directive), and its transforms still report them.
- [x] Transforms, part two (8d-3b): the document title and subtitle
      (a lone top-level section, and a lone subsection, are promoted;
      the document gets their ids and names and a `title` attribute),
      docinfo (a leading field list's bibliographic fields, authors
      split on `;` or `,`, RCS keywords cleaned, the dedication and
      abstract topics, docutils' warnings for fields it cannot convert),
      and the `contents`, `sectnum` and `target-notes` pending elements.
      74 conformance cases, all matching after transforms too
      (`cases/PENDING-TRANSFORMS` is empty).
- Found and matched: docutils' footnote transform also numbers and links
  references noted in text it parsed and then discarded (a paragraph
  first tried as a list item), which uses up labels and ids; the
  transforms now act on the copies of such nodes too (kept up to date,
  including the duplicate names given to them while parsing). The `class`
  directive's "No suitable element" error has a line only when its
  parent was already in the document; otherwise docutils' reporter
  takes the line where the top-level parser stopped, or prints
  `line="True"` (a `None` attribute) when that lookup fails.
- docutils bug: with `target-notes`, a paragraph holding both a
  reference with an embedded URI and its target makes `TargetNotes` loop
  forever (it inserts the footnote reference before the target it is
  iterating over). lsdocs-rst finishes; `nur fuzz rst` now gives docutils
  10 s per document and reports such documents as skipped.

### 8d-4: File access
- [x] `Parser::file_loader` takes a `FileLoader` (`read_file`, and
      `read_url`, which refuses by default; any `Fn(&str) ->
      io::Result<Vec<u8>>` is one; `DirectoryLoader` reads from a
      directory). With it: `include` (clipping options, `:literal:`,
      `:code:`, `:number-lines:`, `:tab-width:`, `:encoding:`, nested
      includes relative to the including file, circular inclusion),
      `raw` and `csv-table` with `:file:` or `:url:`, and `figure
      :figwidth: image` (PNG, GIF, JPEG, BMP and WebP widths read from
      the header, as Pillow gives them). Without one, these behave as
      docutils does with `file_insertion_enabled` off, as before.
      Conformance cases named `file_*` run with file access (files in
      `tests/cases/files/`); `nur gen rst` installs Pillow, pinned
      (`PILLOW` in the `nurfile`), so docutils reads image sizes too.
- Decision: nodes from an included file get an empty span at the start of
  the `include` directive (the outermost one, for nested includes), so
  spans always point into the text given to `parse`; messages about
  included text name the included file and its line, as docutils' do.
- How: input lines now carry their origin (file and line), like the items
  of docutils' `StringList`, and machines share their line lists; lines
  an `include` inserts go into every list they were taken from, as
  docutils' `ViewList` propagates them, and `nested_parse` skips them in
  the parent. Messages look their line up in the top-level list, as
  docutils' reporter does.
- Not done: `include :parser:` (an error says so), docutils' standard
  include files (`<isonum.txt>` and the like: the path goes to the loader
  as written), and the `image` directive's `:scale:` size (only docutils'
  HTML writer reads it).

### 8e: The lsdocs plugin
- [x] `parser-rst` (`plugins/parser-rst`): parses with `lsdocs-rst`
      (docutils' transforms on, `doctitle` off as in Sphinx, unknown
      directives kept) and converts the tree to the shared shape:
      sections, admonitions, footnotes and citations, math, figures
      (a table title becomes a caption), definition, field and option
      lists as definition lists, line blocks as paragraphs with breaks;
      topics, sidebars, rubrics, containers and unknown directives as
      `custom` nodes (a directive's `argument`, `options` and `content`
      as attributes). Leading bibliographic fields become metadata (a
      `title` field names the page). docutils' messages become
      diagnostics, including those its transforms keep out of the tree.
      `include` and the `:file:` options read from the source directory
      (option `file_access`, default on; caching is off while it is).
      A sample-site page (`reference/rst.rst`), in the snapshots.
- Decision: ids. Labels and `:name:` become ids as docutils makes them
  (`My Label` is `my-label`); a section without a label keeps docutils'
  id only if a reference in the document points to it, else the host
  gives it one, as for Markdown.
- Decision: `:ref:` and `:doc:` come from Sphinx. `:ref:` makes a link
  with an unresolved `label` (made into an id the same way), resolved by
  `transform-links`; `:doc:` links to `<path>.rst`, relative to the
  document or, with a leading `/`, to the source directory. Without
  link text, `transform-links` fills in the target's title.
- Protocol: `SiteInfo` gained `source_dir` (the source directory's
  absolute path), which `parser-rst` reads included files from.
  `lsdocs-rst` gained `Parser::doctitle`, `Parser::parse_with_messages`
  and `make_id` for the plugin.
- Fixed: `transform-links` backlinks count label links (`:ref:`) too:
  the collect pass records the labels a page links to, and a page links
  to the document that defines the label first, as resolution picks.

## Phase 9: Toward 1.0

- [x] Protocol version `1.0-rc.0` (a release candidate, not yet frozen as
      1.0) and the compatibility policy ("Versions" in `spec/wire.md`):
      release versions are compatible within a major version, release
      candidates only with themselves; within a major version changes are
      additive (new optional fields, new opt-in methods), while removing or
      changing fields and adding node kinds need a new major version.
      `protocol_version` is now a string on the wire, and
      `lsdocs_protocol::compatible` checks it in the handshake.
- [x] `spec/wire.md` finalized for other languages: how plugins are run
      (commands, runtimes, working directory, stderr, timeouts), a method
      reference, capabilities, the build lifecycle, diagnostics and an
      example session. `examples/plugins/txt-parser` proves it: a parser
      in standard-library Python with its own MessagePack codec and no
      SDK, which an end-to-end test builds a site with.
- [x] Docs site in `docs/`, built with lsdocs (`nur docs`): getting
      started, configuration, writing pages (Markdown and a
      reStructuredText page in reStructuredText), the built-in plugins and
      their options, the authoring guide (concepts, Rust, Python,
      JavaScript, other languages) and references (document tree,
      protocol). A test builds it and fails on any warning, such as a
      broken link.
- Decision: `parser-rst` types field values (`true`, `false`, numbers) as
  YAML front matter does, so `:nav_order: 2` works.
- [ ] Freeze protocol 1.0 (after the release candidate has been used).
- [ ] Publish crates, wheels and npm packages. Deferred: not ready to
      publish; CI is still low priority.

---

## Open decisions

| Decision | Leaning | Decide by |
|---|---|---|
| ~~Envelope~~ | **Decided:** msgpack-rpc | Phase 2 |
| ~~Framing~~ | **Decided:** u32 length prefix; bare msgpack only if needed | Phase 2 |
| ~~Tree representation~~ | **Decided:** nested; revisit for patches | Phase 1 |
| ~~Markdown backend~~ | **Decided:** `pulldown-cmark` (byte-offset spans map directly to `Span`) | Phase 4 |
| ~~Templating engine~~ | **Decided:** `minijinja` | Phase 4 |
| Transformers: whole tree vs. patches | whole tree; patches decided with benchmarks | Phase 7 |
| ~~License~~ | **Decided:** `Apache-2.0 OR MIT` | Phase 0 |
| ~~Parser-neutral cross-references~~ | **Decided:** structured link targets; see Phase 6d | Phase 6d |
| Site-wide data shared once (e.g. navigation) instead of per page | open | when nav cost matters |
| ~~Canonical document shape~~ | **Decided:** nested sections, host-generated ids, more core node kinds; see Phase 6d | Phase 6d |

### Parser-neutral cross-references (background for 6d)

Today a link between documents is a plain `url` such as `guide.md#setup`.
`transform-links` resolves those paths generically (any extension), but:

- `render-html` turns a link into a page link only if it ends in `.md` or
  `.markdown`, so `guide.rst` would not be rewritten.
- reStructuredText references are not paths: `:doc:` names a document
  without its extension, and `:ref:` names a label (`.. _label:`) defined
  anywhere in the site. No URL captures those.

Decided (Phase 6d): give `Link` an optional structured `target` (document
source path, anchor, or an unresolved label), filled by the host for
relative links to documents and by parsers for format-specific references. `transform-links` resolves labels and checks
targets using what it collects; renderers turn a resolved target into an
output URL from the source path, instead of guessing by file extension.
Plain `url`s stay for external links and as the fallback.

## Where things stood after phase 11

Phases 0-11 are done (0-9 are recorded in [HISTORY.md](HISTORY.md)):

| Phase | Result |
|---|---|
| 0-3 | Workspace, data crates (`doctree`, `config`, `protocol`), msgpack-rpc layer, plugin SDK and host. |
| 4 | A real site: `parser-markdown`, `transform-toc`, `render-html`. |
| 5 | Python and Node.js plugin bindings (packaging deferred, 5c). |
| 6 | Links, navigation, sitemap, syntax highlighting; the shared document shape. |
| 7 | Parallel pipeline, build cache, `lsdocs serve`, binding performance. |
| 8 | `lsdocs-rst`, a docutils port checked against docutils (parser, directives, transforms, file access), and `parser-rst`. |
| 9 | Protocol `1.0-rc.0` and its compatibility policy, the finished spec, a plugin written from the spec alone, and the docs site. |
| 10 | `lsdocs-rst` from Python and Node.js: docutils' settings, a serde form of the tree and the XML writer, and the `lsdocs-rst` / `@lsdocs/rst` packages (below). |
| 11 | Syntax extensions in the protocol and both parsers, generated documents, and the `sphinx-addons` plugin: Sphinx's directives and roles in reStructuredText and Markdown, toctree navigation and numbering, the index page. |

Not done from those phases: packaging and publishing (5c, 9), freezing the
protocol as 1.0 (9), and the items of the TODO list (now in the GitHub project).


## Phase 10: The reStructuredText library, from other languages (done)

**Goal:** `lsdocs-rst` usable from Python and JavaScript, as packages of its
own, not only inside lsdocs. A docutils-compatible parser that is much faster
than docutils is worth having on its own, and the bindings are also how
Python and Node.js plugins (or Sphinx-like tools) can reuse it.

### 10a: Bindings layout
- [x] Move the plugin SDK bindings to `bindings/plugin/python` and
      `bindings/plugin/node`; the rst bindings go to `bindings/rst/python`
      and `bindings/rst/node`. Each is its own package with its own tests.
- [x] Shared tooling: the uv workspace gains the new Python member; an npm
      workspace (or per-package installs) for the Node packages; `nur test
      python` / `nur test node` run every package (or take a package name);
      `nur gen node` handles each addon. Update AGENTS.md and
      `check-deps.nu` (a rule per bindings group).
- [x] Decide the library's public name (it is `lsdocs-rst` until then) for
      the crate and both packages.

Decisions:
- The name stays **`lsdocs-rst`**: the crate `lsdocs-rst`, the PyPI
  package `lsdocs-rst` (module `lsdocs_rst`) and the npm package
  `@lsdocs/rst`, in the same namespace as `lsdocs-plugin` and
  `@lsdocs/plugin`.
- Binding crates are named after their package: `lsdocs-plugin-python`,
  `lsdocs-plugin-node` (renamed from `lsdocs-python`, `lsdocs-node`),
  `lsdocs-rst-python`, `lsdocs-rst-node`.
- Node packages are installed one by one, each with its own lockfile, not
  as an npm workspace: they share no JS dependencies worth hoisting, and
  per-package installs keep each package publishable as it is. The `nur`
  tasks list the packages (`PYTHON_PACKAGES`, `NODE_PACKAGES`).

### 10b: A public API worth binding
- [x] Settings: one `Settings` type for the docutils settings the parser
      honors (`doctitle`, `report_level`, `pep_references`,
      `rfc_references`, `tab_width`, `line_length_limit`, `smart_quotes`,
      `sectsubtitle_xform`, `toc_backlinks`, `auto_id_prefix`, ...), with
      docutils' defaults; the builder methods stay as shorthands.
- [x] Stable tree accessors (kinds, attributes, children, spans) and a
      serde representation of the tree, so bindings and tools can exchange
      it as JSON or MessagePack.
- [x] Writers: pseudo-XML (exists), and docutils' XML writer, checked
      against docutils. HTML is lsdocs' job, not the library's.
- [x] rustdoc for every public item, with examples; the crate's README.

Decisions:
- `Settings` covers the settings that change the tree `publish_doctree`
  builds: `doctitle_xform`, `docinfo_xform`, `sectsubtitle_xform`,
  `sectnum_xform`, `title`, `tab_width`, `line_length_limit`,
  `raw_enabled`, `pep_references` (with `pep_base_url`,
  `pep_file_url_template`), `rfc_references` (with `rfc_base_url`),
  `trim_footnote_reference_space`, `toc_backlinks`, `id_prefix`,
  `auto_id_prefix` and `strip_comments`. Fields have docutils' names and
  defaults, so with `serde` a docutils configuration maps onto them
  directly (unknown names are an error). `report_level`, `halt_level` and
  the writer-side settings (`strip_classes`, `strip_elements_with_classes`)
  don't change that tree, so they are left out; `file_insertion_enabled`
  stays the presence of a `FileLoader`. The rest is on the TODO list.
- A conformance case may have a `<name>.settings.json`, read by docutils
  and lsdocs-rst alike; ten `settings_*` cases cover the settings.
- serde is an optional feature (`serde`), so the library keeps one
  dependency by default. The JSON form: elements are
  `{kind, attributes?, children?, span?}`, text is `{text, span?}`,
  attribute values are plain JSON values.
- The XML writer is checked on every case (`<name>.xml`, written by
  docutils' `XMLTranslator` with `indents` on, from the transformed tree).
  Its generator comment names lsdocs-rst instead of docutils; raw XML is
  not checked for well-formedness.

### 10c: Python package (`bindings/rst/python`)
- [x] pyo3 + maturin, abi3. `parse(text, **settings)` returns a tree of
      Python objects (kind, attributes, children, span), with `pformat()`
      and `to_dict()`.
- [x] Directives and roles written in Python, registered on a parser (the
      `Directive` and `Role` traits over Python callables), and a file
      loader callback.
- [x] Optional: conversion to a real `docutils.nodes.document`, for use
      with docutils writers and Sphinx, if docutils is installed.
- [x] Tests: the conformance cases run through the package too.

Decisions:
- The Python tree is plain Python objects (`Element`, `Text`), built from
  the crate's serde form, so it is mutable and needs no Rust to read.
  Writers (`pformat`, `to_xml`) take it back the same way.
- A Python directive's context methods (`parse_content`, `parse_inline`,
  `message`) need the parser's `DirectiveContext`, which borrows the
  parse. Instead of `unsafe` lifetime erasure, the Python callable runs on
  a scoped worker thread and the parsing thread answers its requests over
  a channel until it returns; the context releases the GIL while waiting,
  so Python directives nest. A context used after its directive returned
  raises `RuntimeError`.
- `DirectiveError` (and, for loaders, `OSError`) are reported in the
  document as docutils would; any other exception from a directive, role
  or loader is raised from `parse()` once the parse is done.
- Option kinds are given by docutils' conversion function names (or the
  functions themselves), so docutils directive classes port with few
  changes.
- `to_docutils()` converts kinds by docutils node class name; `pending`
  elements lose their transform, so convert transformed trees.

### 10d: Node.js package (`bindings/rst/node`)
- [x] napi-rs: `parse(text, settings)` returning plain objects, with types
      (`.d.ts`) for the tree and settings; directives, roles and the file
      loader as JS functions.
- [x] Tests: the conformance cases run through the package too.

Decisions:
- The tree is plain JSON-shaped data (`{kind, attributes?, children?,
  span?}`, `{text, span?}`), typed in `index.d.ts`, with helper functions
  (`findAll`, `traverse`, `astext`, `pformat`, `toXml`) instead of
  classes. Values cross the addon as JSON strings, as in the plugin
  binding.
- Parsing is synchronous. JS runs on one thread, so the GIL trick of the
  Python package doesn't apply: `parse()` runs the parser on a scoped
  worker thread and the JS thread serves it, running JS directives, roles
  and loaders when the worker asks; a directive's context sends its parse
  requests to the worker and keeps serving JS calls (nested directives)
  until the answer comes. The threads take turns like one call stack.
- Exceptions stay on the JS side: the wrapper turns a `DirectiveError`
  into a message, a Node.js system error (`code` `E...`) from a loader into
  a failed read, and keeps any other exception to throw from `parse()`.
- Directive specs use the same option kind names as the Python package
  (docutils' conversion function names).

**Exit:** both packages parse the conformance cases to docutils' trees, and
a directive written in each language works. Met: the pytest and
`node --test` suites run every case (parser, transforms and XML), and each
has directives that parse their content, nest, report errors and take
options.

## Phase 11: Sphinx add-ons

**Goal:** a `sphinx-addons` plugin implementing the directives and roles
Sphinx adds on top of docutils, so Sphinx projects build with lsdocs with
few changes. It is an lsdocs plugin working on the shared document shape,
not a port of Sphinx's extensions to `lsdocs-rst`: the same directives and
roles work in reStructuredText and in Markdown (MyST-style syntax).
Domains (object descriptions such as `py:function` and their roles) belong
to the API documentation framework (Phase 12).

### 11a: Syntax extensions
- [x] Decide how the add-ons hook in. Directives and roles are syntax,
      seen while parsing, but their meaning is the plugin's.
- [x] Protocol: a plugin declares the directives and roles it handles; the
      host passes them to parsers, which turn that syntax into neutral
      nodes for the plugin to transform.
- [x] `parser-rst` registers declared directives and roles with
      `lsdocs-rst`; `parser-markdown` reads MyST-style directives
      (```` ```{name} ```` fences with `:option:` lines) and roles
      (`` {name}`text` ``).
- [x] The plugin SDK declares syntax (`Plugin::syntax`).
- [x] The `sphinx-addons` plugin, with its options in `lsdocs.toml`.
      `:ref:` and `:doc:` move there from `parser-rst`.

Decisions:
- **Declared syntax.** A plugin lists the directives and roles it handles
  in a new capability, `syntax` (each directive with its arguments,
  options and whether its content is markup, text or nothing; each role
  by name). The host merges every plugin's list (the first plugin in
  config order wins a name) and sends it in every `parse` request
  (`ParseParams.syntax`), so it is part of the parse cache key. Not in
  `initialize`: plugins start in config order, so a parser could start
  before the plugins it should hear about; and not in a message of its
  own, so parsers stay stateless. Both fields are optional, so the
  change is additive within `1.0-rc.0`.
- **Neutral nodes.** A declared directive becomes a `custom` node of its
  name: `argument`, `options` (flags `true`, values as text) and text
  `content` as attributes, markup content parsed into its children, and
  a markup argument parsed into a first `directive_argument` child. A
  declared role becomes a `custom` node of kind `role` with `name` and
  `text`, and the text as a child so plain-text views (titles, ids) are
  right. Written down in "Syntax extensions" in `spec/wire.md`.
- **Markdown syntax is MyST's**: fences (backticks or tildes) whose
  language is `{name}`, options as `:name: value` lines or a `---` YAML
  block, roles as `{name}` right before inline code. Directive content is
  parsed as Markdown on its own, with its spans moved to the file. An
  undeclared `{name}` fence becomes a `custom` node as an unknown
  reStructuredText directive does; an undeclared role stays text and
  code.
- **One transformer.** `sphinx-addons` expands directives in both passes
  (expansion depends only on the page, the options and included files),
  collects labels, terms, figure and equation numbers, todos, section
  trees and toctree entries, and resolves roles, toctrees and todo lists
  in the apply pass. It lists before the other transformers, which then
  see links and code blocks. (Its results were not cached while
  `file_access` was on; 12a's dependencies fixed that.)
- **Checked against Sphinx's behavior, not its doctrees.** The output is
  lsdocs' document shape, so the tests check what Sphinx does (titles,
  numbering, line selection, the same tree from reStructuredText and from
  Markdown), not doctree equality.
- Labels: a `ref` target is used as written if a page has that anchor,
  else as docutils makes ids (`My Label` is `my-label`). `doc` finds a
  page in any format (`.rst`, `.rest`, `.md`, `.markdown`).
- Inline semantics without new node kinds: inline roles become core
  inlines where one fits (`command` strong, `dfn` emphasis, `regexp` code)
  and otherwise `custom` nodes with `inline: true` (and `html_tag`,
  `title`), which `render-html` draws as inline elements.

### 11b: Directives
- [x] Code: `code-block` / `sourcecode` (`:linenos:`, `:emphasize-lines:`,
      `:caption:`, `:name:`, `:dedent:`, `:force:`), `literalinclude`
      (`:lines:`, `:start-after:`, `:end-before:`, ...), `highlight`.
      `:pyobject:` and `:diff:` are reported as unsupported.
- [x] Notes: `versionadded`, `versionchanged`, `deprecated`,
      `versionremoved`, `seealso`, `todo` / `todolist` (sphinx.ext.todo).
- [x] Content: `only` (by tags), `centered`, `hlist`, `glossary`,
      `tabularcolumns` (accepted, ignored), `sectionauthor` /
      `codeauthor`, `acks`.
- [x] `rubric` with Sphinx's options (`:heading-level:`).
- [x] `toctree` (`:maxdepth:`, `:caption:`, `:hidden:`, `:glob:`,
      `:titlesonly:`, `:reversed:`) as a list of links to the pages it
      names and their sections.
- [x] `toctree` feeding `transform-nav`: a site whose pages have toctrees
      gets its navigation from them instead of from its directories; and
      `:numbered:` (section numbers, `numref` to sections).
- [x] `index` directive and role, and a generated index page (with the
      generated documents of 12a, done here).
- [x] Math: `math` with `:label:` and equation numbering, `:eq:`.

Decisions:
- Version notes are admonitions titled as Sphinx 7.3+ words them ("Added
  in version 2.0"), with the explanation as their first paragraph.
- `literalinclude` takes the language from the file's extension when
  `:language:` is not given (Sphinx uses `highlight_language`);
  `transform-highlight` knows languages by extension.
- `:linenos:`, `:lineno-start:` and `:emphasize-lines:` go into the code
  block's `info` (`linenos lineno-start=3 emphasize-lines=1,2`); nothing
  draws them yet (13b).
- `numfig` numbers figures, tables and code blocks with a caption per
  page (no section numbers), and prefixes their captions ("Fig. 1 ").
  Numbered equations get `\tag{n}`, which KaTeX and MathJax draw.
- **Generated documents** (from 12a, needed for the index page; breaking
  the release-candidate protocol is fine): `parse/transform/all` now
  returns documents the plugin generates from what it collected
  (`Transformer::generate` in the Rust SDK). The host checks their paths
  are free, normalizes them, and they go through the plugin's apply
  pass, later transformers and rendering. A plugin that does not collect
  cannot generate; 12a can add a step of its own if a generator needs
  none.
- **Toctrees drive the navigation through a convention, not a coupling:**
  `transform-nav` follows `nav_children` (a page's ordered child pages)
  when the root `index` page has it, and `sphinx-addons` sets it from
  toctrees (hidden ones too). Front matter can set it as well.
- `:numbered:` numbers the pages a toctree names (1, 2, ...), their
  sections below that, and the pages their own toctrees name after
  their sections (Sphinx places those where the toctree is). The number
  goes into the heading's text (`1.2. Title`), so references that take
  the title show it.
- The index page is `genindex.md` (`genindex.html`), generated only if a
  page has index entries, and out of the navigation (`nav_exclude`);
  entries are grouped by first letter, symbols last. `rubric` overrides
  docutils' (a `custom:rubric` with `html_tag` `p` or `h1`-`h6`;
  `render-html` honors `html_tag` on block custom nodes too).

### 11c: Roles
- [x] Cross-references: `ref`, `doc`, `numref` (with `numfig` numbering),
      `term`, `eq`, `any`, `download` (a link; the file is copied as any
      asset is).
- [x] Inline semantics: `abbr`, `command`, `dfn`, `file`, `guilabel`, `kbd`,
      `mailheader`, `makevar`, `manpage`, `menuselection`, `mimetype`,
      `newsgroup`, `program`, `regexp`, `samp`.
- [x] `extlinks`-style link shortcuts: the `ext-links` plugin (in
      lsdocs-ext-ref), its roles declared from its settings.

**Exit:** every directive and role above works from reStructuredText and
from Markdown in a test site, and a mid-sized Sphinx project (to be
picked) builds without errors. Met: the plugin's tests build the same
pages from both formats, and the sample site, which uses both, stands in
for a Sphinx project until the HTML themes (Phase 13) make a real one
worth comparing.

## Phase 12: API documentation framework

**Goal:** documentation generated from source code for Python, TypeScript,
C/C++ and Rust. A language-neutral framework does the common work; each
language is its own package that depends on it and only extracts.

### 12a: Platform additions
- [x] **Generated documents:** done in Phase 11 (`parse/transform/all`
      returns them; see 11b's decisions). Revisit if a generator needs no
      collect pass.
- [ ] Generated documents from the Python and Node.js plugin SDKs (only
      the Rust SDK has `Transformer::generate`).
- [x] **Dependencies:** parsers and generators report the files a result
      depends on (source files read, included files), so the cache and
      `lsdocs serve` invalidate exactly; this replaces turning caching off.
- [x] **Parsing through the host:** a plugin asks the host to parse a piece
      of text with the parser of a file extension (`host/parse`), so doc
      comments in Markdown or reStructuredText become document nodes
      without the framework depending on any parser.

Decisions:
- `dependencies` (on parse, collect, apply and collected results) are
  absolute paths or paths relative to the project directory. A cache entry
  records a digest of each (or that it is missing) and is reused only
  while they match; the cache format is now `lsdocs-cache-2`. A build
  reports them (`BuildReport::dependencies`) and `lsdocs serve` watches
  them besides the project directory. `parser-rst` (`include`, `:file:`)
  and `sphinx-addons` (`literalinclude`) report the files they read and
  are cached again with `file_access` on.
- `host/parse` is the first plugin -> host request. The host answers it
  with the first parser taking the extension, with the project's syntax
  extensions, without normalizing. In the Rust SDK it is
  `Context::parse`; in-process plugins reach the host through their
  event sink (`EventSink::parse`), remote ones through the connection.
  A parser asking for its own extension at its `max_concurrency` would
  deadlock; noted in the spec, not guarded.

### 12b: The framework (`crates/apidoc`)
- [x] The model: modules, namespaces and packages; classes, structs,
      interfaces, traits, enums and variants; functions, methods and
      overloads; fields and properties; constants, type aliases, macros.
      Signatures with parameters, defaults, types and generics; visibility,
      inheritance, re-exports; source locations; the doc comment, raw.
- [x] Doc comment formats: Google and NumPy docstring sections, Sphinx
      field lists, Doxygen / Javadoc / TSDoc tags, split out by the
      framework; their text (Markdown, reStructuredText) parsed into the
      document tree by the project's parsers (`host/parse`).
- [x] rustdoc's intra-doc links (in `apidoc-rust`, from rustdoc's
      resolved `links`).
- [x] Cross-references: qualified names to anchors, across pages, in the
      scope a reference is written in.
- [x] Inventory export and import: the `ext-ref` plugin (in
      lsdocs-ext-ref).
- [x] Domains: object description directives (`.. py:function::`, with
      their signatures read), `module` / `currentmodule`, and roles
      (`:py:func:`, `:cpp:class:`), declared as syntax extensions so they
      work in reStructuredText and Markdown; hand-written and generated
      items share one index.
- [ ] The domains with no extractor: `rst` (`rst:directive`, `rst:role`)
      and `std`'s `option` / `program`, `envvar` and `productionlist` /
      `token`. (`py`, `c`, `cpp`, `js` come with their language packages.)
- [x] Output: a page per module, plus an index page; `<domain>:auto`
      places an item (with its members) in a hand-written page.
- [ ] A page per item, for large APIs (the user's choice).
- [x] The plugin glue every language package uses: options (output,
      private items, doc markup and style), generated documents,
      dependencies for the cache.
- [x] Tests with a small fake language, so the framework is tested without
      any real extractor.

Decisions:
- **Two crates.** `lsdocs-apidoc` is standalone (serde only): the model,
  docstring sections, the index and name resolution, anchors. Rendering
  is lsdocs' job, in `lsdocs-apidoc-plugin`, which language packages
  build on: they implement `Language` (domain, extraction, signature
  format and reading, the domain's object directives and roles) and get
  a plugin from `apidoc_plugin::plugin`.
- **Doc comment markup goes through the project's parsers** (`host/parse`,
  12a): the framework splits the docstring sections, and each piece is
  parsed by the parser of the language's doc format (`md` or `rst`),
  with the project's syntax extensions, so roles in docstrings work.
- **Anchors are `<domain>.<qualified name>`** (`py.pkg.mod.Class`), case
  kept. References resolve in their scope (the item, then each scope
  around it), then as the end of exactly one qualified name; an
  ambiguous one is a warning and takes the first; a missing one is
  shown as code without a warning (as Sphinx without `nitpicky`).
- **Generated pages** are `<output>/<qualified name>.md` (default output
  `api/<domain>`), one per module, each item a section (its heading the
  kind and name, then the signature as a code block in the language,
  then its documentation, then its members); `<output>/index.md` lists
  the modules. Hand-placed items (`auto`, object directives) are
  `custom:api-item` blocks without headings, so they don't change the
  page's sections.
- The pages come from `parse/transform/all` (11b), so extraction runs
  once per build; its files are the result's dependencies. Apply results
  depend on the generated pages too (the host's apply cache key now
  covers generated documents), since references resolve against them.
- Signatures in a generic notation (`name(a: int = 1) -> str`) by
  default; languages override both writing and reading them.

### 12c: Language packages
Each is a crate and plugin of its own (`plugins/apidoc-<language>`),
depending on the framework. Static extraction first: no project code runs.
- [x] **Rust:** from rustdoc's JSON output (`apidoc-rust`).
- [ ] Rust: types in signatures are text, not links to their items
      (rustdoc's JSON has the ids to link them). Links to unpublished
      crates (`lsdocs_rpc`) go to docs.rs pages that do not exist yet.

Decisions (Rust):
- **rustdoc's JSON** (the user's call, over `syn`): exact types, paths
  and re-exports, at the cost of a nightly toolchain. The format is
  unstable, so `rustdoc-types` is pinned exactly (`=0.61.0`, format 61)
  and the plugin runs a nightly that writes that format by default
  (`NIGHTLY`, `nightly-2026-11-14`); a file in another format is an
  error that says so. Bumping one means bumping the other. The plugin
  needs only the workspace's MSRV; the tests and the docs site need that
  nightly installed (CI installs it).
- It runs `cargo +<toolchain> rustdoc --lib -- -Z unstable-options
  --output-format json` per crate (a JSON file written beforehand is
  read as it is). That builds dependencies and runs build scripts and
  procedural macros: not static, unlike the other packages, but it is
  what rustdoc needs.
- As rustdoc's pages: items of private modules are documented where
  re-exported (under that name); other re-exports are items of their
  own (`re-export`) linking to what they re-export. Inherent methods
  are members of their type; trait implementations (without the
  synthetic auto-trait and blanket ones) and implementors are listed in
  the docs. Signatures are written from rustdoc's types, paths by their
  last segment, `where` clauses on lines of their own, long parameter
  lists one per line.
- **Doc comments:** rustdoc's `# Examples` / `# Panics` headings would
  be sections of the generated page, so the framework got a docstring
  style for them (`headings`): headings split the comment into titled
  parts (`# Arguments` lists are parameters). Intra-doc links become
  `rs:obj` references (via rustdoc's resolved `links`) to items any of
  the plugin's crates document, so a re-export of another documented
  crate links to its page; other crates' items link to their rustdoc
  pages (`html_root_url`, the standard library's stable docs, or
  docs.rs). Rust code blocks lose rustdoc's hidden `# ` lines.
- The docs site documents `lsdocs-plugin-sdk` with `lsdocs-protocol` and
  `lsdocs-doctree` (re-exported by it), under `api/rust`, with its own
  target directory.
- [x] **Python:** a Rust Python parser (ruff's) for modules and stub
      files, with type annotations and docstrings (`apidoc-python`).
- [ ] Python: re-exports (`from ._native import Context` in a package's
      `__init__` documents nothing; Sphinx's autodoc imports and would
      show it).
- [ ] Python: **native extension modules are not supported.** ruff's
      parser reads source; a compiled module (`.so`, `.pyd`) has none, so
      only a `.pyi` stub beside it is documented, with the stub's
      docstrings. Its own docstrings (`__doc__`, `__text_signature__`)
      need a Python runtime importing it: an optional runtime mode (or a
      plugin in Python) if stubs prove not enough.

Decisions (Python):
- **ruff's parser, and MSRV 1.97.** `ruff_python_parser` /
  `ruff_python_ast` / `ruff_text_size` are on crates.io as Astral's
  internal crates: current with Python's syntax, but every release needs
  Rust 1.95+, so the plugin's MSRV is 1.97 (the user's call), and they
  are pinned exactly (`=0.0.22`) since their API may change in any
  release. The MSRV is the plugin's alone (at first the workspace's went
  up; then MSRVs became per crate): the workspace stays at 1.89, and
  lsdocs' `apidoc-python` feature (default) needs 1.97.
- Statically, like the rest: packages from directories (`__init__`,
  modules, subpackages; `_`-names skipped), a `.pyi` stub instead of the
  module beside it, the first `@overload`. A class's signature is its
  `__init__`'s; `self.x` assignments in `__init__` with an annotation or
  a docstring are fields; attribute docstrings (a string after an
  assignment) document variables. `__all__`, `_`-names and undocumented
  special methods decide what is private.
- Docstrings are reStructuredText by default, as in most Python code.
  The framework option `primary` declares the roles without their domain
  prefix (`:func:`), as Sphinx's `primary_domain` makes them work; only
  roles, since unprefixed directives (`class`) clash with docutils'.
- The docs site documents the Python plugin SDK and `lsdocs-rst` (under
  `api/`), part of this phase's exit.
- [x] **TypeScript:** a Rust TypeScript parser (oxc) for `.ts` and
      `.d.ts` files, with TSDoc; types as written, without the type checker
      (`apidoc-typescript`).
- [ ] TypeScript: re-exports (`export * from`, `export { x } from`) and
      `export =`; JSDoc type annotations in plain JavaScript
      (`@param {T}` types are kept as documented, not as signatures).

Decisions (TypeScript):
- **oxc, pinned exactly** (`=0.158.0`): 0.158 needs Rust 1.97, the
  plugin's MSRV; oxc breaks its API in every minor release.
- The domain is Sphinx's `js`, with TypeScript's kinds added
  (`js:interface`, `js:type`, `js:enum`, `js:namespace`). Doc comments
  are TSDoc tags over Markdown; `{@link X}` (and `| text`) becomes a
  `js:obj` reference, so it resolves like any other.
- Modules are files, named after them (`index` after its directory) or
  as the `paths` entry says (`{ path, module }`, e.g. an npm package
  name); namespaces get pages as modules do. What a module exports is
  public (in a file with no exports, everything); `export { a as b }`
  documents `a` as `b`. Signatures are written from the source's parts
  (`function f<T>(a: T = 1): R`), long type aliases keeping their lines.
- The docs site documents `@lsdocs/plugin` and `@lsdocs/rst` from their
  `.d.ts`, under `api/typescript` (Python's moved to `api/python`, with
  a hand-written `api/` index).
- [x] **C/C++:** libclang (`apidoc-clang`: the `apidoc-c` and
      `apidoc-cpp` builtins), with Doxygen comments.
- [ ] C/C++: C++20 concepts are not documented (the `clang` crate knows
      libclang 10's cursor kinds; newer ones are `NotImplemented`).
      Overloads are one item: every signature, but the first documented
      overload's comment only. Template specializations are left out.
      Types in signatures are text, not links.
- [ ] Objective-C (and Objective-C++): libclang parses them too; an
      `apidoc-objc` with an `objc` domain (classes, protocols,
      categories, methods by selector) would fit the same crate.

Decisions (C/C++):
- **libclang** (the user's call, over tree-sitter: nothing else parses
  the C family as a compiler does), through the `clang` crate with
  `clang-sys`'s `runtime` feature: loaded when the plugin runs, so
  building lsdocs needs no LLVM, and the crate needs only the
  workspace's MSRV. Using it needs libclang 10 or later; the plugin's
  README and the docs say how to install it on Windows (winget), macOS
  (Command Line Tools, Homebrew) and Linux (apt, dnf, pacman, zypper,
  apk), and `LIBCLANG_PATH` for anything else.
- libclang allows one `Clang` per process at a time (a mutex), and
  dropping it unloads the library, after which LLVM's exit handlers
  crashed the process on Windows: the plugin keeps the library loaded
  until the process ends.
- One crate, two plugins: C and C++ differ in their domain (Sphinx's `c`
  and `cpp`, with their directive and role names), the separator (`.`,
  `::`) and the default arguments (`-x c -std=c17`, `-x c++
  -std=c++20`). Clang's AST also covers Objective-C, CUDA and OpenCL;
  nothing outside the C family.
- Each header is parsed on its own and documents what it declares
  itself: a module per header (`#include "..."` as its signature, its
  `@file` comment as its docs), namespaces as pages. A directory entry is
  also an include directory. Signatures are the declarations as
  written, from libclang's tokens: bodies, initializer lists and comments
  dropped, whitespace collapsed, a template head on its own line, long
  parameter lists one per line.
- C's idioms: a typedef of an anonymous struct or enum is that struct
  (clang names it after the typedef); an opaque `typedef struct x x;` is
  a type alias; an anonymous enum's enumerators are constants; include
  guards are not macros. libclang does not attach comments to macros,
  so a macro's is the doc comment above it.
- Doxygen: comment markers stripped, `\code` blocks fenced, `\c` / `\p` /
  `\b` / `\e` as Markdown, `\ref x` and `#x` as `obj` references; the
  sections (`@param`, `\return`, ...) are the framework's tags style. An
  override without a comment takes the overridden method's.
- The docs site documents a sample library, `examples/clang-sample` (a C
  header and a C++ one, without the C++ standard library so that
  libclang needs nothing from the system), which the tests use too.

**Exit:** the lsdocs docs site documents `lsdocs-plugin-sdk` (Rust), the
Python and Node.js bindings, and a C/C++ sample, with links between the
generated pages and the guides. **Met** with 12c's four packages; the
unchecked items above stay open as follow-ups.

## Phase 13: HTML themes

**Goal:** themes configured by settings, not one renderer per theme
variant, with a flagship theme, `default`, whose look follows the
[zensical theme](https://github.com/zensical/ui)'s (MIT licensed; lsdocs
took the look, not the code). The earlier simple theme stays as `plain`.

### Protocol names
Decided (the user's names; design in
`docs/superpowers/specs/2026-11-18-phase-13-protocol-renames-design.md`):
the pipeline's hooks are named by phase and scope, `each` per document,
`all` once.

| Method | Was |
|---|---|
| `parse/transform/each` | `transform/collect` |
| `parse/transform/all` | `transform/collected` |
| `render/transform/each` | `transform/apply` |
| `render/transform/all` | `render/site` |
| `host/parse` | `site/parse` |

Capabilities: `transform.each` (was `collect`), `render.all` (was
`site`). SDKs: Rust `Transformer::READS`, `read`, `conclude`, `apply`
and `Renderer::RENDERS_ALL`, `render_all`; Python `@plugin.read`,
`@plugin.render_all`; Node `read`, `renderAll`. No aliases: nothing is
published. "site" now means only the project being built (`SiteInfo`,
`[site]`).

### Plugin settings in `.config/`
Done (design in
`docs/superpowers/specs/2026-11-18-phase-13-plugin-config-design.md`):
`options` left `lsdocs.toml` (an `options` key is an error saying where
settings went). Each plugin reads its own files under `.config/` next
to `lsdocs.toml`, in any format; the host only says where `.config/` is
and the plugin's instance name (`InitializeParams.config`), and lays
down no layout inside it (recommended: `<vendor>/<name>/`).

Decisions:
- **The plugin reports what it read** (`InitializeResult.config_files`,
  missing files included); the host digests those into its cache keys.
  The host never needs a vendor.
- **Settings are read once, at `initialize`.** `lsdocs serve` restarts
  the plugins when anything under `.config/` changes (its watcher skips
  hidden directories, so `.config/` is watched on its own).
- **Rust SDK:** a loader registered with `Plugin::settings` runs at
  `initialize`; `Setup` (the params, the settings, the files) feeds the
  syntax and cache-key closures, and `Context::settings()` /
  `Context::config()`. `lsdocs_plugin_sdk::config` reads TOML; lsdocs'
  plugins use `.config/lsdocs/<name>/settings.toml` and reject unknown
  keys (`settings_toml_keys`, `settings_toml_as`; apidoc packages list
  theirs with `Language::settings`).
- **Python and Node** name their files (`config_files` / `configFiles`,
  with `{name}`); the Rust side reads them as text at `initialize` (a
  callback would need JavaScript to run synchronously there), and
  `ctx.settings` maps each to its text for the plugin to parse.
- **parser-rst** reads docutils' `docutils.conf` (INI): the settings
  lsdocs-rst implements from `[general]`, `[parsers]` and
  `[restructuredtext parser]`, and `file_insertion_enabled` (was the
  `file_access` option); other sections are skipped, and docutils
  settings it does not implement are a warning, once.

### 13a: The settings scheme
- [x] A theme is a directory: `theme.toml` (its `[settings]` with their
      defaults), `templates/` (minijinja, with `extends` and blocks;
      `page.html` renders each page) and `assets/`. No JSON Schema: each
      setting's kind is its default's (my call; simpler for theme
      authors, and enough to catch typos and wrong kinds). The built-in
      themes (`default`, `plain`) live in `plugins/render-html/themes/`,
      embedded by `build.rs`.
- [x] Site configuration: render-html's settings
      (`.config/lsdocs/<name>/settings.toml`) take `theme` (a built-in
      name, else a directory relative to the site), `theme_settings`
      (the design's `[theme]` table, renamed since TOML cannot have both a
      `theme` string and a `[theme]` table) and `overrides` (a directory
      of `templates/` and `assets/` layered on the theme's file by file;
      an override extends the original as `theme/<path>`). `site.theme`
      is gone from `lsdocs.toml` (a `theme` key there is an error saying
      where it went), and render-html's `template` setting with it.
- [x] Settings every theme should take: palette (light, dark or following
      the system; primary and accent colors), fonts, logo and favicon,
      language and translatable labels, extra CSS and JS, social links,
      footer text, edit-this-page links. The `default` theme takes them
      (`scheme`, `primary`, `accent`, `font_text`, `font_code`, `logo`,
      `favicon`, `language`, `extra_css`, `extra_js`, `social`, `footer`,
      `edit_url`). Decisions: `primary` and `accent` are a palette name
      (zensical-ui's colors) or else any CSS color (my call: a site's
      brand color needs no override); they reach the page as a `style`
      on `<html>` (`--lsd-primary`, ...), and the scheme as
      `data-lsd-scheme`, which an inline script sets from `localStorage`
      (`lsd-scheme`) before first paint. Colors are `light-dark()`
      pairs; link colors derive from the primary color with relative
      color syntax where supported. A `url` template filter makes a path
      from the site root relative to the page (logo, favicon, extra
      files, social links, the edit link). The element shapes of
      `extra_css`, `extra_js` and `social` are checked for the built-in
      `default` theme only (a directory theme's empty-array defaults say
      nothing about their elements). Labels: English only so far
      (`labels` in `base.html`; other languages fall back to it).
      Generated documents (from `parse/transform/all`) carry
      `generated: true` metadata, set by the host (replacing a plugin's
      value), so the theme gives them no edit link.
- [x] Assets: written at `render/transform/all` to
      `_lsdocs/<path-stem>.<hash8>.<ext>` (blake3), referred to through
      the `asset()` template function; `asset_importmap()` maps JavaScript
      modules' plain URLs to their hashed ones, so modules keep plain
      relative imports. Not minified (the files are small).
- [x] The `default` theme's scripts: TypeScript in
      `themes/default/src/` (TypeScript 6.0.3 pinned, not 7: the plan
      named 6), compiled by `tsc` alone to `assets/js/` (checked in;
      `nur gen theme`, and `nur test theme` fails when it is stale).
      `@preact/signals-core` 1.14.5 is vendored from npm into
      `src/vendor/` (its `.mjs`, types and LICENSE; the source map
      comment dropped, since the map is not shipped) and copied beside
      the modules. Elements: `lsd-palette` (cycles auto, light, dark),
      `lsd-copy`, `lsd-tabs` (WAI-ARIA tabs; linked by label, keeping the
      clicked set in place on the screen), `lsd-toc` (wraps the toc
      sidebar, `display: contents`; marks `aria-current="true"` and
      `lsd-active`). Decisions (mine): the labels the scripts show come
      from the theme's `labels` table as JSON in the page (`lsd-labels`;
      needs minijinja's `json` feature, for `tojson`); stored state is
      written only when it changes, never at load, so a site's default
      scheme can change later; the copy button falls back to selecting
      the code and `execCommand("copy")` where the Clipboard API is
      missing or refused (plain HTTP); the toc's fold is the page's
      `scroll-padding-top`, and at the end of the page the last section
      is current (the last ones may never reach the fold).

### 13b: Data for themes
- [x] The table of contents as data for templates (a sidebar), not only
      inserted into the content: `transform-toc` writes it to the `toc`
      metadata (`[{id, title, level, children}]`, the level 1 page title
      left out; no `toc` when nothing is listed). The inline list became
      opt-in (`inline = true`, default `false`), and the sample site stays
      on the default, so its snapshots lost their inline lists. The tests
      that look for the inline list set `inline = true`. The Python and
      Node ports do the same.
- [x] Search: an index written at `render/transform/all` (pages, sections, text), and
      a client-side search the theme can use. `render/transform/all` only saw
      pages' metadata, and render results are cached, so the protocol grew an
      optional `data` on `render` results, handed back as `RenderedPage.data`
      (cached with the result; additive, version unchanged). render-html's
      `render` puts the page's sections there when the theme's `theme.toml`
      says `search = true` (`default` does, `plain` not), and `render_all`
      writes `_lsdocs/search.json` (not hashed: fetched by name). Every page
      is indexed, generated ones and pages left out of the navigation too;
      front matter `search: false` leaves one out. Code blocks are indexed;
      raw markup and math are not. `<lsd-search>` runs the query in a module
      worker (`search-worker.js`, self-contained since workers get no import
      map; its pure functions are exported for the tests): a simple inverted
      index built on load, words matched by prefix, every word required, title
      matches above text, one-letter words matched whole only. On the docs
      site (37 pages, 853 sections) search.json is 199 KB, 47 KB gzipped;
      a real engine (or a prebuilt, tokenized index) can come later if that
      grows too much.
- [~] Content components themes style. Done: content tabs (`tab-set` /
      `tab-item` directives, sphinx-design's names, in the `extras`
      plugin, for both parsers) and
      copy buttons. Not done, and on the TODO list: buttons, icons and
      emoji, code block titles, highlighted lines, and MkDocs-style `===`
      tab blocks.

### 13c: The flagship theme (replaces the plan to port zensical's)
Decided while building it: no port of zensical-ui's templates or assets.
Its look is the reference (colors, layout, components), reimplemented
as the `default` theme's own templates, CSS and TypeScript; nothing of
its code is copied, so no license notice is needed (zensical-ui is MIT
anyway).
- [x] Features: header with palette toggle and search, navigation
      sidebar, table-of-contents sidebar with scroll highlighting,
      drawers on narrow screens, previous/next pager, footer with social
      links, edit-this-page link, content tabs, code copy buttons, search.
- [x] Settings, overrides, theme directories: 13a.
- [x] The docs site uses `default` (`docs/.config/lsdocs/html/settings.toml`),
      and has a "Themes" guide page.
- [x] Browser baseline: 2024-era evergreen browsers, no fallbacks (CSS
      nesting, `light-dark()`, relative color syntax, `:has()`, import
      maps, module workers). Search needs http(s), not `file://`.
- [ ] Not done: instant navigation, code annotations (the other zensical
      features), navigation tabs (top-level sections as header tabs).
- [ ] Tracking upstream is not needed while nothing is ported; revisit
      the look when zensical-ui changes a lot.

**Exit:** the docs site builds with the `default` theme, configured only
by settings. Met.

## Phase 14: Release

- [ ] Freeze protocol 1.0, after the release candidate has been used by the
      plugins of phases 10-13.
- [ ] Get CI running: it is written but has never run.
- [ ] Release CI (5c): wheels and per-platform npm packages for win/mac/
      linux on x64 and arm64, plus linux-musl; free-threaded Python wheels.
- [ ] Publish crates, wheels and npm packages under checked names.
- [ ] Host the docs site.

