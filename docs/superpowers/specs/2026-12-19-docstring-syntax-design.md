# Docstring syntax by path

## Intent

A project chooses how its doc comments are written (their markup,
`doc_format`, and their sections, `doc_style`) by file and folder, in
settings. No single member of a file uses a syntax its siblings do not:
an outlier is fixed by a file or folder setting, never by a setting for
one member. Grouping (a later design) is marked in doc comments, so it
needs their syntax settled first.

Conventions are defaults, not limits. rustdoc writes Markdown, Doxygen
writes tags, TSDoc writes Markdown; lsdocs may loosen these if projects
adopt it for API docs (C and C++ projects already write reStructuredText
through Doxygen and breathe, and a self-hosted Rust project need not
follow docs.rs). Every plugin accepts every format and style.

## Today

- `doc_format` (the parser extension for doc comments, `md` or `rst`)
  and `doc_style` (`auto`, `plain`, `google`, `numpy`, `sphinx`, `tags`,
  `headings`) are plugin-wide settings of the apidoc framework, with
  defaults each language declares (`Language::doc_format`,
  `Language::doc_style`).
- `auto` is detected separately for each docstring, so siblings can mix
  styles.
- Each plugin lists what it documents as entries: apidoc-python `paths`
  (strings), apidoc-typescript `paths` (strings or `{ path, module }`),
  apidoc-rust `crates` (strings or `{ path, package, features }`),
  apidoc-clang `paths` (strings or `{ path, language }`).

## Goals

- `doc_format` and `doc_style` can be set for a file or folder.
- Every doc comment's syntax comes from the file it is written in.
- `auto` decides once per file; a docstring in another style warns.
- Every plugin accepts every format and style; languages declare
  defaults only.
- A nested entry overrides; nothing is documented twice.
- Extractors hand over a language's own comment constructs as nodes.

## Non-goals

- A setting for one member, or syntax switched from inside a doc
  comment.
- Detecting `doc_format` from the text.
- Grouping, and the Doxygen dialect preset (later designs).
- Following re-exports the plugins do not follow today (apidoc-python's
  `from ._impl import X`).

## Anti-goals

- A translation layer: an extractor writing a comment's constructs as
  text in some markup format.
- Hard-coding a language's convention as the only syntax it may use.
- Parsing a doc comment in the syntax of the page or module it is shown
  on rather than the file it is written in.

## Approaches

1. **On the entries (chosen).** An entry of `paths` (or `crates`) may
   carry `doc_format` and `doc_style`, like apidoc-clang's `language`.
   What to document and how its doc comments read sit together, in the
   structure the plugins already have.
2. **A separate table of path rules**, like `.editorconfig`. Keeps "what
   to document" apart from "how it reads", but adds a second, flatter
   list to keep in step with the first. The user preferred entries.

For the unit of consistency, a fixed "a module is its file" rule was
considered and dropped: it breaks wherever an item's docs are written
somewhere other than where the item is shown (a `.pyi` stub, an
inherited docstring, a TypeScript re-export or merged declaration, a C++
namespace reopened in several headers). Keying on where the doc comment
is written covers those cases and needs no language's definition of
"module"; it matches how ruff, pydocstyle, ESLint and `.editorconfig`
scope settings, by path.

For a comment's own constructs (links, code blocks) in a file whose
format is not Markdown, extractors writing them in each file's format
was considered and dropped: it is a translation layer per format. The
user chose placeholders standing for doctree nodes.

## Design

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
- Items are listed and paged as today; only the syntax of their docs
  follows the file.
- An item whose docs come from several files (a merged declaration)
  parses each piece in its own file's syntax and joins the results.
  Today apidoc-clang keeps only the first header's docs of a reopened
  namespace, so nothing needs this yet; the model and the rule leave
  room for it.
- An item with no location (or none the entries cover) takes the
  plugin-wide values; under `auto` its docstring is detected on its own,
  without a warning, as today. (My call.)
- Where a doc comment is in fact written in another file than
  `location.file` (rustdoc joins `///` on `mod x;` in the parent file
  with `//!` in `x.rs`; libclang may attach a comment from elsewhere),
  all of it is parsed in `location.file`'s syntax. Recording each
  piece's file waits until merged docs are needed. (My call.)
- apidoc-rust matches spans, normalised to the workspace, against its
  entries' paths. Items whose spans no entry path holds (a rustdoc
  `.json` entry, `include!` from `OUT_DIR`) take their crate entry's
  values. (My call.)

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
- The framework splits the text into sections by `doc_style`, as today,
  parses each piece with host/parse in the file's `doc_format`, and
  puts each recorded node where its token is. A block node replaces the
  paragraph its token stands alone in.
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
a line. It becomes a list of points (text offset, source offset), each
mapping text from that offset on: a line start is one point, the end of
a token another. `include` fragments and doc comments share it. A
breaking protocol change, in the PR bodies.

### `auto`, once per file

- Each file's style is resolved once, before pages render, and kept in
  the plugin's state: hand-written `auto-*` directives (the `apply`
  hook) use it, and outlier warnings are reported once. The majority
  counts every docstring in the file, private ones included, since they
  are written in it whether or not they are shown. (My call.)

- In a file whose resolved `doc_style` is `auto`, the style is the one
  most of its sectioned docstrings use (`docstring::detect`); a tie goes
  to the one first in source order.
- A docstring with no sections takes the file's style without a word.
- A docstring whose detected style differs warns, naming the file, the
  style chosen for it, and the entry that would set the style; it is
  parsed in the file's style.
- A file with no sectioned docstrings is `plain`.
- `auto` works in every language.

### Language defaults

Languages keep declaring their defaults (unchanged): Python `rst` and
`auto`, TypeScript `md` and `tags`, Rust `md` and `headings`, C and C++
`md` and `tags`. Docs describe them as defaults, not rules.

## Constraints

- No migration guides: breaking changes go in PR bodies only.
- Terminology: "project" for the input, "output" for anything rendered,
  "site" only for HTML websites.
- Diagnostics are warnings, as for the framework's other doc-comment
  findings.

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
- Where per-file detection runs (before pages render, over every item of
  the file, whichever page it is on).
- The construct-to-node mapping in apidoc-clang, apidoc-typescript and
  apidoc-rust, replacing their Markdown output, and their tests.
- Tests: one per rule above, in the framework; one per plugin that its
  entries accept the two keys.
- Docs: the plugins page's "API documentation" section and each plugin's
  settings table; the framework's crate docs.
