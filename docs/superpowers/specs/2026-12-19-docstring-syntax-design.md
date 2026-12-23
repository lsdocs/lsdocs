# Directives-first API docs, docstring syntax by path

## Intent

The apidoc plugins extract an API (its items and their doc comments) and
nothing more. Pages are written by hand with the domains' directives: a
describe directive documents an item by hand, an auto directive places
an extracted item and its doc comment, a role links to an item. No page
is generated. Generated pages, summaries and grouping come later, each
built on these directives, in designs of their own.

A doc comment keeps its own syntax wherever it is placed: a project
chooses how its doc comments are written (their markup, `doc_format`,
and their sections, `doc_style`) by file and folder, in settings. An
auto directive on a page in one markup places a doc comment written in
another, parsed in its own, as `include :parser:` places a file in
another markup. No single member of a file uses a syntax its siblings do
not: an outlier is fixed by a file or folder setting, never by a setting
for one member.

Conventions are defaults, not limits. rustdoc writes Markdown, Doxygen
writes tags, TSDoc writes Markdown; lsdocs may loosen these if projects
adopt it for API docs (C and C++ projects already write reStructuredText
through Doxygen and breathe, and a self-hosted Rust project need not
follow docs.rs). Every plugin accepts every format and style.

## Today

- The `generate` project hook (`lsdocs-apidoc-plugin`) extracts the API
  and writes a page per module plus an index page, under `output`. It
  extracts only when `generate = true` (the default); with it off, the
  auto directives have no items to place. The hook's result lists the
  source files read (`depends_on`), so the host's cache reuses it while
  they are unchanged.
- The hook writes `documents`; an extraction (rustdoc, libclang) can take
  minutes and reports nothing while it runs.
- `doc_format` (the parser extension for doc comments, `md` or `rst`)
  and `doc_style` (`auto`, `plain`, `google`, `numpy`, `sphinx`, `tags`,
  `headings`) are plugin-wide settings, with defaults each language
  declares (`Language::doc_format`, `Language::doc_style`).
- `auto` (Python's default) is detected separately for each docstring,
  so siblings can mix styles.
- Each plugin lists what it documents as entries: apidoc-python `paths`
  (strings), apidoc-typescript `paths` (strings or `{ path, module }`),
  apidoc-rust `crates` (strings or `{ path, package, features }`),
  apidoc-clang `paths` (strings or `{ path, language }`).
- Three extractors write Markdown into the docs they extract (see
  Language constructs become nodes).

## Goals

- No page is generated; the plugins extract, index and serve items to
  the directives and roles.
- Extraction starts when a build first needs it, runs beside the other
  plugins' extractions, reports progress, and is cached by the plugin
  between runs.
- An edit to a source file reaches every page that places one of its
  items on the next build, whether or not the page changed: `lsdocs
  build`, `lsdocs serve` (which rebuilds when a file the last build
  depended on changes), and the language server's next rebuild.
- `doc_format` and `doc_style` can be set for a file or folder; every
  doc comment's syntax comes from the file it is written in.
- `doc_style` is always explicit: no `auto`; Python defaults to
  `sphinx`.
- Every plugin accepts every format and style; languages declare
  defaults only.
- A nested entry overrides; nothing is documented twice.
- Extractors hand over a language's own comment constructs as nodes.

## Non-goals

- Generated pages, summaries, an index page, grouping (later designs).
- Changes to the protocol's messages or to the host's hook scheduling.
  (The host runs project hooks of different plugins one after another,
  stricter than the wire spec; that is a host bug fixed on its own. This
  design does not depend on it.)
- A setting for one member, or syntax switched from inside a doc
  comment.
- Detecting `doc_format` from the text.
- The Doxygen dialect preset (a later design).
- Following re-exports the plugins do not follow today (apidoc-python's
  `from ._impl import X`).
- Narrowing which pages re-run `apply` after a docstring changes (see
  Source changes).
- Showing progress at default verbosity, in the CLI or the editor
  (`$/progress`): it stays a debug log until the CLI's output is
  reworked. (The user's choice.)
- The language server rebuilding when a source file is saved: it
  watches only config files and rebuilds on `didSave` of a page, and
  editors do not send it `.py`, `.rs` or `.h` files. Watching the last
  build's dependencies is a host change (a Known limitation of the
  framework until then). (My call.)
- Noticing a source file added under an entry with nothing else
  changed: neither the host's cache of the `generate` hook nor the
  plugin's own lists anything but files read, and a directory cannot be
  a dependency. Today's `generate` has the same gap; a clean build, or
  an edit to a file already read, picks the new file up. A Known
  limitation. (My call.)

## Anti-goals

- A translation layer: an extractor writing a comment's constructs as
  text in some markup format.
- Hard-coding a language's convention as the only syntax it may use.
- Parsing a doc comment in the syntax of the page it is placed on rather
  than the file it is written in.
- A plugin that stops answering the host while it extracts, or answers
  `initialize` only once extraction is done.

## Approaches

### Where extraction runs

1. **At `initialize`.** Plugins would extract side by side before the
   build. Rejected: `initialize` has a fixed 30 s limit
   (`STARTUP_TIMEOUT`, lsdocs-runtime) that `progress` does not extend,
   and it is never cached, so every `lsdocs build` and every editor
   start would extract again in full.
2. **In the cached project hook, as today.** Cached by source files, no
   time limit. But the host runs project hooks one after another, so
   each plugin's extraction waits for the one before it.
3. **In the background, cached by the plugin (chosen).** The plugin
   answers `initialize` at once; its first hook request of a build
   starts extraction on its own thread, reporting `progress`, with a
   cache in its stash. The hooks that need items wait for it. Extractions run side by side (each
   plugin is its own process or task), startup is cheap when nothing
   changed, and neither the protocol nor the host changes. Each plugin
   caching its own extraction was accepted by the user.

An LSP-style "files changed" notification, or a re-initialize method,
was considered and set aside: it is a protocol change, and checking file
digests in the project hook needs none.

### How a page places a doc comment written in another syntax

1. **The auto directive (chosen).** `.. py:auto-function:: pkg.f` hands
   the docstring to `host/parse` as a block fragment in its file's
   `doc_format` and puts the result in place of the directive, as
   `include :parser:` does with a file. No new author syntax.
2. **`include` naming a docstring** (`.. include:: py:pkg.f` with
   `:parser: md`). More general, but needs a new host request to look a
   docstring up, and the author repeats the format at every use.

### Page generation

Removed rather than kept behind `generate = false`: nothing then has to
keep the generator working through this refactor, and generated pages
return in their own design, built on the directives.

### Settings and constructs (unchanged from the first version)

- Per-path settings on the entries (chosen) over a separate table of
  path rules like `.editorconfig`: what to document and how it reads sit
  together, in the structure the plugins already have.
- The unit of consistency is the file a doc comment is written in, not
  "a module is its file": the latter breaks wherever an item's docs are
  written elsewhere than where the item is shown (a `.pyi` stub, an
  inherited docstring, a TypeScript re-export or merged declaration, a
  C++ namespace reopened in several headers). Keying on the file matches
  how ruff, pydocstyle, ESLint and `.editorconfig` scope settings.
- A comment's own constructs become placeholders standing for doctree
  nodes, not text written in each file's format (a translation layer per
  format).

## Design

### No pages

- The framework writes no documents: the project hook no longer
  `writes_documents()`, `render::pages` and the index page go, and so do
  the settings `generate`, `output` and `title` (also in a family's
  per-domain tables, which keep no keys; a table there is a settings
  error naming the domain). `private` and `primary` stay.
- The project hook `generate` keeps its name, stage and priority, as
  generated pages return to it later. It reads `described` and writes
  the plugin's index, `link-targets` and `link-roles`, and no longer
  `documents`.
- `link-targets` entries are written for items a page describes by hand
  and for items an auto directive places, at that page and anchor. An
  extracted item no page places has no page: a role naming it is left a
  `pending_reference`, and the host's `missing-reference` warning reports
  it, as for any other target. (My call: no special case for API items.)
- Placing an item is known only in `apply` (edit), after `link-targets`
  is written. So `collect` (which already reads every page with a
  describing directive) also reads the auto directives and records each
  placement (domain, the name as written, page, scope) in `described`;
  the `generate` hook resolves each against the extracted items and writes
  their targets. An auto directive naming no item is reported once, by
  `apply`, as today. (My call.)
- An item placed on two pages: the first page in document order owns the
  anchor; the second placement warns, naming the first. (My call: one
  target per name, as for two describe directives today.)

### Extraction in the background

- **When it starts:** on the plugin's first hook request of a session
  (`collect`, `generate` or `apply`), not at `initialized`, so sessions
  that run no build (`lsdocs <command>`, `build --graph`, `shapes`, a
  language-server restart before its first build) extract nothing. The
  first request starts it and does not wait for it unless it needs
  items; `collect` needs none, so across plugins the extractions start
  together at the top of the `generate` stage, whatever order the host
  runs project hooks in. (My call, from the review: starting at
  `initialized` would run a full rustdoc for `build --graph`.)
- **Shutdown:** an extraction still running at `shutdown` is abandoned:
  an extractor that runs child processes (cargo, a TypeScript compiler)
  kills them, the framework writes no cache for it, and a cache is
  always written whole (to a temporary file, then renamed) so an
  interrupted write leaves the previous one. `Family::extract` takes a
  cancel flag beside its progress argument and checks it between files
  where it can; libclang parses in-process and finishes the header in
  hand. (My call.)
- **SDK (lsdocs-plugin-sdk, additive):** the plugin builder gains a
  `shutdown` callback (run when `shutdown` arrives, before the SDK
  answers it). Progress needs nothing new: extractors send it when they
  have something to report, with the SDK's existing
  `Context::progress(message, percentage)`; the SDK sends none on its
  own. `progress` has no effect on the host's timers, and the host logs
  it at debug level only (`lsdocs-runtime`), which stays so: the
  notifications are in place for when the CLI shows them.
- **Framework:** the first hook request starts the family's extraction
  on a blocking thread and keeps a shared handle to its result. Every hook
  that needs items (`generate`, `apply`, the language server's requests
  through them) awaits it. An extraction error is the `generate` hook's
  error, as today.
- **Progress:** `Language::extract` (and `Family::extract`) gain a
  progress argument: a plain message by default ("Extracting the Rust
  API"); a percentage where the extractor can count. apidoc-clang counts
  headers parsed of headers found; apidoc-python files read of files
  found; apidoc-typescript files; apidoc-rust what cargo reports while
  building rustdoc's JSON (the units cargo's JSON messages report, if a
  total is known; else none). How each counts is the builder's.
- **Cache:** the framework keeps the extraction in the plugin's stash
  (`extract.msgpack`), with each file it read and that file's digest,
  and a key: the plugin's version, its settings, and the language's own
  cache key (`Language::cache_key`, empty by default; apidoc-rust gives
  the nightly toolchain's version). At start, if the key matches and
  every file's digest does, the cached extraction is the result; else it
  extracts in full and rewrites the cache. The stash is the host's to
  keep (`.lsdocs-cache/stash/<plugin>/`); a clean build empties it, and
  the next start extracts in full. (My call: whole extractions, not per
  file. Per-file reuse needs each extractor's own model of what depends
  on what, a C header on another; it can come per plugin later.)
- **Files read:** an extraction lists the files it read, as
  `Extracted::files` does today. An extractor whose input is a tool's
  output (rustdoc's JSON) lists the sources the tool read (the crate's
  `.rs` files and `Cargo.toml`) as well, so an edit to one is seen.

### Source changes

- The `generate` hook lists the extraction's files as its dependencies, as
  `generate` does today, so the host's cache reuses its result while they
  are unchanged.
- When the hook runs, it compares the extraction's file digests with the
  files on disk. If one changed (in a session that outlived the edit:
  `lsdocs serve`, the language server), the plugin extracts again, with
  progress, rewrites the cache, then writes its collections from the new
  items. An unchanged project costs a digest of each file read.
- A page with an auto directive picks up a changed docstring without
  changing: its `apply` result is keyed on the index collection it reads
  (host cache, "a digest of each export the hook reads"), and the index
  holds the docstrings. Every page with one of the plugin's directives
  or roles re-runs `apply` after any change to the index. Narrowing that
  to the pages placing the changed items is left for later.

### Settings on entries

- Every plugin's entries accept `doc_format` and `doc_style` (Python's
  `paths` gains table entries `{ path, doc_format, doc_style }`):

  ```toml
  paths = [
    "src/pkg",
    { path = "src/pkg/legacy", doc_style = "numpy", doc_format = "rst" },
  ]
  ```

- An entry's values apply to every file under its path; the plugin-wide
  values apply where no entry sets one; the language's defaults where
  neither does. Each of the two settings is resolved on its own (an
  entry setting only `doc_style` keeps the format from further out).
- The longest entry path holding the file wins.
- An entry inside another entry's path documents nothing new: its
  fields override the outer entry's for the files under it. This ends
  today's duplicates:
  - apidoc-typescript: `["src", { path = "src/index.ts", module =
    "my-pkg" }]` names `index.ts` `my-pkg` once, rather than documenting
    it as `index` and as `my-pkg`.
  - apidoc-python: a nested folder entry is no longer a second top-level
    package (`legacy` beside `pkg.legacy`).
  - apidoc-clang: a nested entry's `language` works as today; a header
    is named from the outermost entry holding it, and a nested
    directory adds no include directory of its own.
  - apidoc-rust: entries naming a `package` stay crates (several may
    share a path, and a workspace crate's directory holds its members');
    an entry with only a `path`, inside a crate's directory and not
    itself a crate (no `Cargo.toml` or rustdoc `.json` of its own), is an
    override.
- A nested entry may still name something the outer walk skips (a file
  apidoc-clang only parses with a `language`); it is then documented,
  as part of the outer entry.
- Values: `doc_format` names any parser extension the project parses (a
  build with none for it reports the doc comments it cannot parse, as it
  does today); `doc_style` any style. Unknown style names are settings
  errors, as today.

### Where a doc comment is written

- An item's syntax comes from the file its doc comment is written in:
  the item's `location.file` (whose byte offsets `docs_lines` already
  index), resolved against the entry paths.
- An item whose docs come from several files (a merged declaration)
  parses each piece in its own file's syntax and joins the results.
  Today apidoc-clang keeps only the first header's docs of a reopened
  namespace, so nothing needs this yet; the model and the rule leave
  room for it.
- An item with no location (or none the entries cover) takes the
  plugin-wide values. (My call.)
- Where a doc comment is in fact written in another file than
  `location.file` (rustdoc joins `///` on `mod x;` in the parent file
  with `//!` in `x.rs`; libclang may attach a comment from elsewhere),
  all of it is parsed in `location.file`'s syntax. Recording each
  piece's file waits until merged docs are needed. (My call.)
- apidoc-rust matches spans, normalised to the workspace, against its
  entries' paths. Items whose spans no entry path holds (a rustdoc
  `.json` entry, `include!` from `OUT_DIR`) take their crate entry's
  values. (My call.)

### Placing a doc comment

- An auto directive splits the item's doc comment into sections by its
  file's `doc_style`, parses each piece with `host/parse` as a block
  fragment (an inline one for a parameter's description) in its file's
  `doc_format`, with `origin` set to the source file, and puts the
  result where the directive is, headings nested under the page's
  current section (`fragment::nest_sections`), as `include :parser:`
  does.
- The page's own markup plays no part: an `rst` page placing a Rust
  item parses its doc comment as Markdown; a MyST page placing a Python
  one, as reStructuredText.

### Language constructs become nodes, not text

Doc comments keep their own syntax: there is no translation layer from
a language's comment conventions into a markup format. Today three
extractors write Markdown into the docs they extract (apidoc-clang turns
Doxygen into fenced code and `{c:obj}` roles, apidoc-typescript turns
`{@link X}` into `{ts:obj}` roles, apidoc-rust rewrites intra-doc links
and appends a Markdown "Re-export of" line); that goes.

- An extractor replaces each construct of the language's own comment
  syntax that no markup format parses (a `{@link}`, `\ref`, an
  intra-doc link, a `\code` block) with a placeholder token in the doc
  text, and records the node it stands for on the item: a link to an
  item is a `Role` node (`c:obj`, its target as text), which the
  domain resolves as it does a role written by hand (scope, fallback,
  `()`, `~`); a link to a page elsewhere a `Link`; a code block a
  `CodeBlock`; Doxygen's `\b`, `\e`, `\c` `Strong`, `Emphasis` and
  `InlineCode`; a re-export note a paragraph. rustdoc's fenced code
  blocks are its own construct too (hidden lines dropped, `rust` by
  default), so they become `CodeBlock`s.
- The framework splits the text into sections by `doc_style`, parses
  each piece in the file's `doc_format`, and puts each recorded node
  where its token is. A block node replaces the paragraph its token
  stands alone in.
- Tokens are private-use characters every parser keeps as text (e.g.
  U+E000, the node's index, U+E001); a token found where its node cannot
  go (a block node inside a sentence) warns and keeps the token's
  original text.
- The item model gains the recorded nodes beside `docs`.
- Section syntax (`@param`, `Args:`, `# Panics`) is not a construct: it
  stays text, read by `doc_style`.

### Diagnostic offsets through placeholders

The same problem as `include` fragments: diagnostics in parsed text must
point into the file it came from. `Origin.lines` (protocol) maps each
line's start only, which cannot express a token shifting columns within
a line. It becomes `Origin.spans`: a list of pairs of spans, `{ text,
source }`, each a `Span` (`start`, `end`, as in the doctree), sorted by
`text.start` and not overlapping. A text offset inside a pair's `text`
maps into its `source`: by its distance from `text.start` where the two
spans are the same length (a line of a doc comment without its
markers), else to `source.start` (a placeholder token, whose `source` is
the whole construct it stands for, so a diagnostic on it points at the
`{@link Foo}` it replaced); a span's end at `text.end` maps to
`source.end`. An offset in no pair is unmapped, as an
offset on a line `lines` did not cover is today. Empty: the text is
contiguous at `offset`. `include` fragments and doc comments share it. A
breaking change to the field (no new message), so the protocol becomes
`0.9.0` (a renamed field needs a new minor version before 1.0); it goes
in the PR bodies. Every reader of `origin` moves with it: the SDK,
parser-myst (`lsdocs-markdown`), parser-rst and lsdocs-rst's line
mapping (`lsdocs-rst`), and lsdocs' no-SDK example plugin
(`examples/plugins/txt-parser`).

### Styles are explicit

`doc_style` names a style; there is no `auto`. Every doc comment is split
by the style its file resolves to (entry, plugin-wide, language
default), never by detecting one from its text: a project writing Google
or NumPy docstrings says so, as a Sphinx project turns on napoleon. A
docstring written in another style than its file's is parsed in its
file's style, without a warning. `DocStyle::Auto` and
`docstring::detect` go; `auto` is an unknown style name, a settings
error. (The user's choice: detection guessed per docstring and could
disagree with its siblings.)

### Language defaults

Languages keep declaring their defaults: Python `rst` and `sphinx`
(reST field lists, which Sphinx's autodoc reads with no extension; it
was `auto`), TypeScript `md` and `tags`, Rust `md` and `headings`, C and
C++ `md` and `tags`. A language that declares none gets `md` and
`plain`. Docs describe them as defaults, not rules: apidoc-python's
README and settings table say a Google or NumPy project sets
`doc_style`.

## Constraints

- No protocol message changes; the one protocol change is `Origin.lines`
  becoming `spans` (`0.9.0`).
- No host changes.
- No migration guides: breaking changes (no pages, removed settings, the
  `Origin.spans`, entry handling) go in PR bodies only.
- Terminology: "project" for the input, "output" for anything rendered,
  "site" only for HTML websites.
- Diagnostics are warnings, as for the framework's other doc-comment
  findings.

## Repos and order

1. **lsdocs-protocol** (`Origin.spans`, version `0.9.0`).
2. **lsdocs-plugin-sdk** (the `shutdown` callback,
   mapping diagnostics through spans), on the new protocol.
3. **lsdocs-markdown** and **lsdocs-rst** (on the new SDK), with the
   other plugin repositories' SDK bumps: apidoc dev-depends on the
   parsers, so they move first.
4. **lsdocs-apidoc** (no pages, background extraction and its cache,
   placements in `collect`, entry settings, explicit styles,
   placeholders), on the new SDK and parsers.
5. **The four language plugins** (entry keys, nested entries,
   placeholders, progress, cancelling, `cache_key` for Rust) and
   **lsdocs** (the protocol bump, the txt-parser example, the CLI's
   tests and sample site, which use generated pages today), on the new
   framework and parsers.
6. **lsdocs.github.io**: the plugins page's "API documentation" section
   (writing API pages with the directives; no generated pages), each
   plugin's settings table.

## Testing

- Framework: no documents are written; the removed settings are
  settings errors; an auto directive places an item, and its page and
  anchor are a `link-targets` entry; an item no page places has none,
  and a role to it is a `pending_reference`; an item placed twice warns
  once.
- Background extraction: hooks wait for an extraction still running; a
  second start with unchanged files and settings loads the cache and
  does not extract (a test language counting calls); a changed file, a
  changed setting or a changed `cache_key` extracts again; the `generate`
  hook re-extracts when a file changed after start, and the next
  `apply` places the new docstring on a page whose text did not change.
- SDK: the `shutdown` callback runs before `shutdown` is answered.
- Extraction: a session that runs no hook extracts nothing; a
  `shutdown` during extraction writes no cache and leaves the previous
  one.
- One test per rule of settings on entries, where a doc comment is
  written and placeholders, in the framework; `auto` is a settings
  error, and an unset Python style is `sphinx`; one per plugin that its entries accept the
  two keys; an `rst` page placing a Markdown doc comment parses it as
  Markdown.

## Left to the builder

- Entry types accept the two keys: apidoc-rust's `CrateEntry`
  (`deny_unknown_fields`), apidoc-typescript's `Entry::Named` (requires
  `module`), apidoc-python's `paths` (`Vec<String>` today).
- Where entry parsing lives. My call: the framework reads `doc_format` /
  `doc_style` (and `path`) from the entries of the option each plugin
  names (a new `Language` method, `entries_option`, `paths` by default,
  `crates` for Rust), so plugins keep parsing their own entry fields and
  ignore these two.
- How `location.file` and entry paths are compared (both relative to the
  project directory once normalised); extractors that name files
  otherwise normalise them.
- The construct-to-node mapping in apidoc-clang, apidoc-typescript and
  apidoc-rust, replacing their Markdown output, and their tests.
- How each extractor counts progress; the digest used for the cache.
- What lsdocs' end-to-end sample site writes in place of its generated
  API pages (hand-written pages with auto directives).
- Docs: the framework's crate docs and README (the "One page per module"
  limitation and the "page per item" TODO go).

## As built

Where the implementation differs from the design above:

- **Doc comments are placed in `draft`, not `edit`.** A document hook
  `place` (`draft`, 500) expands the domains' directives, doc comments
  included; `apply` (`edit`, 300) only resolves roles. Every plugin's
  later hooks so read a doc comment as if written on the page: extras
  expands tab sets and buttons at `draft` 600, and sphinx-addons collects
  at 700 and generates `genindex.md` at 800, as a late page.
- **Directives inside doc comments are expanded and indexed.** `generate`
  parses each placed doc comment and keeps the result in the index for
  `place`.
- **An auto directive places members** unless it has `:no-members:`.
- **The organization's API sites** (lsdocs-doctree, lsdocs-plugin-sdk,
  lsdocs-protocol, lsdocs-rst, lsdocs-apidoc-clang) have hand-written
  pages; the plan has no task for them.

Left for later: the doc-style directive (lsdocs-apidoc#44), warnings in
doc comments that point into the source file (lsdocs-apidoc#46), and
re-exports in apidoc-python (lsdocs-apidoc-python#13).
