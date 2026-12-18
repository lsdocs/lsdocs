# Language server: design

Issue: lsdocs#16. Date: 2026-12-17.

## Intent

lsdocs should feel native in the editor people write docs in. `lsdocs lsp`
runs a Language Server Protocol server over stdio for a project's sources
(the files its parser plugins handle: `.rst`, `.md`, ...). A VS Code
extension, designed separately, will be a thin client of it; any other
LSP client can use it too.

The server knows what the project's build knows: it loads the project's
`lsdocs.toml` and its plugins, so completion offers the directives and
roles those plugins declare and diagnostics are what `lsdocs lint` and
`lsdocs build` would report.

## Goals

- Diagnostics while typing: a document's parser problems and lint
  findings, from the editor's unsaved text.
- Diagnostics across the project on save: broken links, unknown labels
  and other build problems before rendering.
- Completion of directive names, role names and a directive's options,
  with descriptions in the completion menu.
- Hover: the description of the directive or role under the cursor.
- Go to definition for cross-references.
- Quick fixes: each lint fix is a code action; safe fixes are also
  offered together as "fix all".

## Non-goals (for now)

- Find references, rename, previews of rendered output, formatting,
  semantic highlighting. They can come later on the same foundations.
- Editor-specific behavior: the server is plain LSP.

## Anti-goals

- **No direct access from the editor to plugins.** The plugin protocol
  gains no editor requests (completion, hover, definition) forwarded to
  plugins. The server answers from what the host already has: the
  declared syntax, the documents' trees and the diagnostics.
- **No LSP crate dependency.** Not `lsp-types` (its transitive
  dependencies lag), nor `tower-lsp`/`tower-lsp-server` (which bring
  `lsp-types` or a fork of it), nor `lsp-server`. Our dependencies stay
  under our control.
- The server must never write output or the cache's render entries; it
  never renders.

## Approaches considered

How the server speaks LSP:

- **A. `tower-lsp-server`.** Maintained async framework; brings `ls-types`,
  a fork of `lsp-types`: the same transitive-dependency risk under another
  name.
- **B. rust-analyzer's `lsp-server` plus generated types.** Small and
  maintained, but synchronous and thread-based while the host is tokio:
  every request would cross a thread/async bridge, and cancellation is
  left to us anyway.
- **C. Our own JSON-RPC loop on tokio plus generated types. Chosen.** LSP
  framing is a `Content-Length` header and a JSON body. The server owns
  the host `Session` on one task and receives requests on a channel, so
  overlays, debouncing and dropping stale work are ordinary tokio code.
  The legacy attempt (`lsdocs-legacy-attempt`, `lsdocs-lsp-server`)
  landed on the same choice.

How far plugins take part:

- Host only, no protocol change; plugins answering editor requests
  (forwarding); host first plus declarative additions. **Chosen: host
  only, plus one declarative addition: optional descriptions** (below).

## Decided

### Where it lives

- A new crate `lsdocs-lsp` at `crates/lsp` in the lsdocs repository (it
  needs the host), and an `lsdocs lsp` subcommand in `crates/cli` that
  runs it on stdin/stdout. It takes no config option: it finds each
  project's `lsdocs.toml` from the files opened (see Projects). Logs go
  to stderr (the client shows them) and, at info and above, as
  `window/logMessage`.
- LSP 3.17.

### LSP types: generated

- The LSP 3.17 `metaModel.json` is vendored in the repository (with its
  source URL and version in a comment beside it or in the nurfile).
- `nur gen lsp` runs a small generator (ours, in the repository, e.g.
  `crates/lsp/gen` or a script) that writes Rust types for an allowlist
  of requests, notifications and the structures they reach into a
  checked-in file (e.g. `crates/lsp/src/types.rs`). It is a generated
  file under the repository's rule: never hand-edited, regenerated and
  the diff reviewed. Types are serde structs and enums; LSP's `or` types
  become untagged enums.
- Adding a request later means adding it to the allowlist and
  regenerating.

### Transport

- Our own reader and writer: `Content-Length` header, JSON-RPC 2.0
  messages, over stdin/stdout, on tokio.
- Requests are handled in order by the task that owns the session, except
  that `$/cancelRequest` and newer edits make queued work for an older
  document version stale: stale requests answer with
  `RequestCancelled`/`ContentModified`.
- Lifecycle: `initialize` (capabilities below), `initialized`,
  `shutdown`, `exit`. Position encoding: UTF-16 (the LSP default), with
  conversion from the host's byte offsets; if the client offers
  `utf-8` in `general.positionEncodings`, use it.

### Projects

- One host `Session` per `lsdocs.toml`, started when the first file under
  it opens (a file belongs to the nearest `lsdocs.toml` in it or above
  it, within the workspace folders). A workspace may hold several
  projects side by side; nested projects are not supported (the nearest
  config wins, nothing more).
- Each session is started with `BuildOptions { cache: true, output: false
  }`, as `lsdocs lint` uses it. Requests, watches and diagnostics are
  routed by project.

### Session and overlays (host changes)

The host gains:

- **Overlays.** The session takes a set of overlays, path to text, that
  replace a source file's disk content wherever the host reads sources
  (the parse stage now reads with `std::fs::read_to_string`). The server
  sets an overlay on `didOpen`/`didChange` and removes it on `didClose`.
  Results derived from overlay text are cached in memory only, never
  written to `.lsdocs-cache/` (our call: one entry per keystroke would
  pile up there, and with `output: false` nothing prunes). The host
  needs a way to put an entry in memory without writing it.
- **Parse one document.** `Session::parse(source, text)` runs the parse
  stage for one document (the parser that handles it, with the project's
  syntax) and returns its `ParseResult`: the document and its
  diagnostics. That is what parser-rst reports as lint findings too, so
  it covers parser problems and lint.
- **The documents after a pre-render build.** The build's report (or the
  session) gives access to each document's tree as it stands after the
  hooks that run before render, so the server can read resolved links
  and anchors.
- **Concurrency** (our call). `Session::parse` can run while a project
  build is in progress (it takes the session shared, not exclusively;
  plugins already take concurrent parse requests). Completion and hover
  answer from a snapshot of the declared syntax taken when the session
  starts, outside the task that runs builds, so they never wait for a
  build. A save during a build queues one more build after it
  (coalesced); a running build is not cancelled.
- **The declared syntax.** Access to the session's resolved syntax (the
  parsers' builtins plus plugin definitions, as the parse stage passes
  it), for completion and hover.

### Keeping current

- **As you type** (`didChange`, debounced by about 150 ms per document):
  `Session::parse` on the overlay text. The document's published list is
  its new parse-stage diagnostics plus the build-stage ones from the last
  project build (broken links, `unhandled-*`, findings in text hooks
  parse), whose spans are shifted through the edits since; a build-stage
  diagnostic whose span an edit touched is dropped until the next build
  (our call). The server keeps each document's diagnostics by stage for
  this.
- **On save** (`didSave`, debounced by about 300 ms across documents): a
  project build (no output, cache on). Publish every document's
  diagnostics from it: the parse-stage ones plus later-stage problems
  (broken links). Refresh the link index used by go to definition.
  Documents with no diagnostics left get an empty list, so stale ones
  clear.
- **On start** (`initialized`): one project build, as on save.
- **Config changes**: the session's config files (`Session::config_files`:
  `lsdocs.toml`, `.config/`, a theme directory, ...) are watched with
  `workspace/didChangeWatchedFiles` where the client supports dynamic
  registration, otherwise by the server itself; a change restarts the
  plugins (a new session, as `lsdocs serve` does) and rebuilds.
- A config error or a plugin that fails to start is a diagnostic on
  `lsdocs.toml` (and a `window/showMessage`), and the server keeps running
  with the last good session, or none.

### Diagnostics

- **Which files.** Project source documents get both kinds. Other files
  a diagnostic names get the project build's diagnostics only (on save):
  doc comments in code (`.py`, `.rs`, ... through doc-comment lint) with
  their code actions, and included fragments (`.rst` files included but
  not source documents), which are never parsed alone (that gives false
  findings) and get no overlay. The VS Code extension activates for the
  languages of those files too.
- Each host `Diagnostic` becomes an LSP diagnostic on its document: span
  to range, severity mapped (error, warning, info, hint), `code` as the
  diagnostic's code, `source` as `lsdocs` (or the reporting plugin's
  name where the host knows it).
- Which diagnostics are shown follows `lsdocs lint`: lint findings and
  parser problems at their own severity, plus the build's problems; the
  level filter of `lint` does not apply (the editor filters).
- A diagnostic without a span is placed at the start of its document.

### Code actions

- Each fix of a diagnostic is a `quickfix` code action with the fix's
  message as title and its edits as a `WorkspaceEdit` on that document.
- When the document has safe fixes, one more action, "Fix all safe lint
  problems", applies them all (non-overlapping, as `lsdocs lint --fix`
  chooses them), kind `source.fixAll.lsdocs`, so editors can run it on
  save.

### Completion and hover

- Triggers: after `.. ` at the start of a line (rst) or after a fence
  opener with `{` (MyST) for directive names; inside a directive's
  option block (`:` at the option indent) for its options; after `:`
  where a role can start for role names. The exact trigger rules per
  syntax are the builder's, from the parsers' grammars; the server
  determines the syntax from the parser that handles the file.
- Items: name, kind (directive and role as `Keyword` or `Function`, option
  as `Property`; builder's call), detail (argument count and content
  kind for directives), documentation from the declaration's
  `description`.
- Domain role patterns (`py:*`) complete as the domain prefix.
- Hover over a directive or role name shows its description (and the
  same detail line).

### Go to definition

- On a cross-reference in a document, the server finds the link node
  whose span contains the position in the document's tree from the last
  project build, reads its resolved target (`LinkTarget`: `document` and
  `anchor`), and answers with the location of the node carrying that
  anchor id in the target document (its span), or the target document's
  start when there is no anchor.
- External targets (another project's inventory) and unresolved labels
  give no definition.
- Positions in a document edited since the last build are mapped
  through no edits: definitions are as fresh as the last save.

### Protocol: descriptions (lsdocs-protocol, then SDKs and plugins)

- `DirectiveSyntax` and `RoleSyntax` gain `description: Option<String>`:
  Markdown, shown in completion menus and on hover. Omitted on the wire
  when absent.
- Directive options gain an optional description too. On the wire an
  option stays `"name": "flag"` (shorthand) or may be
  `"name": { "kind": "flag", "description": "..." }`; both deserialize to
  the same type. (Our call: the shorthand keeps every existing
  declaration valid.)
- Protocol version: the next release candidate. Spec (`spec/wire.md`),
  schemas and fixtures updated with it.
- The plugin SDK (Rust, and the Python and Node.js bindings) exposes the
  new fields.
- **Our own descriptions.** Every built-in plugin fills in descriptions
  for what it declares: parser-rst's builtins (the standard rst
  directives and roles), parser-myst's, sphinx-addons', and any other
  first-party plugin's definitions. Short (one sentence, then the
  arguments/options in a line if useful), in the docs site's voice.

## Known limitations (documented)

- Overlays change only what the host reads. A plugin that reads files
  itself (parser-rst's `include`) sees the saved file.
- A new file joins the project when it is first saved (plugins get the
  file list when they start; the change restarts them, as in
  `lsdocs serve`).
- Go to definition is as fresh as the last save.

## Rollout

Tiers, one at a time (each after the previous merges):

1. lsdocs-protocol: descriptions (and the rc bump).
2. lsdocs-plugin-sdk: the fields in the SDK and bindings.
3. Plugins with declarations: descriptions (lsdocs-rst, lsdocs-markdown,
   lsdocs-sphinx-addons, others that declare directives or roles). These
   are independent of each other.
4. lsdocs: host changes (overlays, `Session::parse`, documents and syntax
   access), the `lsdocs-lsp` crate and `lsdocs lsp`, docs on
   lsdocs.github.io (a page on the language server and its features).

The host changes and the server's transport and generated types do not
need tiers 1-3 and can be built in parallel; completion's descriptions
show up once the bumps land.

## Testing

- Generated types: round-trip tests on recorded LSP messages for each
  allowlisted request.
- Transport: framing (split and joined messages, bad headers), cancel.
- An end-to-end test that drives `lsdocs lsp` as a child process with a
  small project (like the CLI's other tests): initialize, open a document
  with a lint finding, see the diagnostic, change the text, see it clear,
  request completion after `.. `, a code action, a definition across
  documents, shutdown.
- Host: overlays take precedence over disk; `Session::parse` returns the
  same diagnostics as a build's parse stage for that document.

## Left to the builder

- The generator's form (Rust binary or script) and where it lives.
- Exact debounce intervals, within the spirit above.
- Completion item kinds and the exact trigger rules per syntax.
- Logging detail.
