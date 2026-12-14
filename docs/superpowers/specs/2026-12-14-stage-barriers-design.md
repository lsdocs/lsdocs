# Stages as labeled barriers

Date: 2026-12-14. Status: design, awaiting approval.
Follows `spec/proposals/collections.md` (lsdocs-protocol), whose **Open**
section listed "What each stage promises".

## Intent

A plugin author should be able to tell, from a stage's name alone, what
work is already done when their hook runs. Today stage order only orders
hooks that share a declared data item (`spec/wire.md`, "Ordering rules",
rule 1). Hooks that share nothing are not ordered, even across stages. So
the stage table's description of `decorate` as working on "the finished
tree" is not a promise. Generated pages are the main way this goes wrong:
lsdocs-sphinx-addons#27 (the index page must come after other generated
pages) and lsdocs-apidoc#21 (index object directives in pages other
plugins generate) both need "every earlier page exists". Related:
lsdocs-apidoc#20, lsdocs/lsdocs#48, lsdocs-protocol#37.

The stages become **barriers**, named after writing and publishing a
work (`draft` → `edit` → `layout` → press → `index` → `audit`), so the
set is generic and reads the same to every author.

## Goals

- Each stage promises **completion**: when a hook of a stage runs, every
  hook of every earlier stage has finished on every document (and every
  earlier project hook has run).
- A fixed, generic set of stage names, defined in the protocol.
- Remove the need for hand-tuned ordering in the generated-pages cases.

## Non-goals

- Policing what a stage writes. A later stage may write anything an
  earlier one could; the names are a convention for where work belongs.
- Post-render rewriting of files (minify, hashing, compression). Minify
  goes in the renderer (lsdocs-render-html#43). Hooks still cannot read
  `files`.
- Settling non-filtering reads (lsdocs-protocol#37) or two-way flows in
  one stage (lsdocs/lsdocs#48). Barriers remove some of their cases; the
  rest stays open.

## Anti-goals

- Plugin-defined stage names. They would undo the shared vocabulary, and
  `before` / `after` already order hooks inside a stage.
- A per-document barrier that lets one page reach `layout` while another
  is still in `draft`. It would break the promise the motivating cases
  need.

## Approaches

- **A. Project-wide barrier (chosen).** No hook of a stage starts on any
  document until every hook of every earlier stage has finished on every
  document. Keeps the promise for the whole project. Cost: one slow
  document holds the build at each barrier, the same pause Sphinx makes
  between reading and resolving.
- **B. Per-document barrier.** A document moves on once its own earlier
  hooks are done; project hooks wait for all. More parallel, but the
  promise holds only within one page. Rejected.
- **C. Plugin-defined labels between fixed stages.** Flexible, but
  duplicates `before` / `after` and loses the shared vocabulary.
  Rejected.

Names. The set was distilled from bundlers (Rollup's `buildEnd` and
`generateBundle`, webpack's `processAssets` stages, Parcel), Sphinx (its
`env-updated` barrier) and print production, then settled on the
vocabulary of writing and publishing a work, which every author knows.
Rejected names: `bind` (dated), `catalog` (a librarian's word),
`publish` (reads as deploy), `package` (suggests zipping), `cite` (that
is reference work, which belongs in `edit`).

Also considered and set aside:

- A `finish` stage after `index` for rewriting files (webpack's
  `OPTIMIZE`, print's finishing). No plugin needs it once the renderer
  minifies its own output (lsdocs-render-html#43); it would also need
  hooks to read and replace `files`. Add it when a plugin needs that.
- A pre-render stage between `edit` and `layout` for pages made from all
  pages. Its one candidate, sphinx-addons' index page, must stay in
  `edit` (it writes data `edit` hooks read), and a page made after
  `edit` never has its references resolved. Add it when a plugin needs
  that.

## The stages

| Stage | Was | Work | Scope |
|---|---|---|---|
| `draft` | `structure` | Bring in content: add documents, expand placeholders, sections, toctrees, numbering. | document, project |
| `edit` | `resolve` | Copy desk: check references, turn them into links, collect and use inventories. | document, project |
| `layout` | `decorate` | Presentation on the final tree: toc, nav, highlighting. | document, project |
| *press* | render | The renderer. Not a hook stage. | |
| `index` | `assemble` | Project files that point into every rendered page: sitemap, search index, feeds. Reads `pages`. | project only |
| `audit` | new | Checks on what goes out: warnings, stats, a report file. Reads `pages` and collections. | project only |

The spec defines `index` in one line (like a book's index, compiled last
from the finished pages and pointing into them) so it is not confused
with a plugin's own index collections, such as apidoc's `-index`.

`audit` is "read-only" by convention, not by rule. It runs after `index`;
anything it writes to `files` is still written out.

## Promise and ordering rules (spec changes)

In `spec/wire.md`:

- **Stages**: replace the table with the one above; state the promise:
  "A hook of a stage runs only after every hook of every earlier stage
  has finished, on every document. A stage's name says what work belongs
  in it; it does not limit what a hook may write."
- **Ordering rules**: rule 1 (stage) now orders **every** pair of hooks
  in different stages, not only related ones. "Unrelated hooks are not
  ordered" becomes "Unrelated hooks of one stage are not ordered". Rules
  2–4 are unchanged and apply within a stage.
- Startup errors unchanged in substance. Renamed: "`before` / `after`
  that contradicts stage order (a `layout` hook `before` a `draft`
  hook)". A hook that reads a collection written in a later stage is
  still an error (a collection is only read once complete).
- Unchanged: across stages a reader before a writer of a node kind or
  metadata key sees the tree as it was before the write.
- **Generated documents**: a document generated by a project hook walks
  only the document hooks of its own stage that the generating hook
  precedes, and of later stages (as today). Add the guidance: generate
  pages in `draft`, or early in `edit` for a page made from other pages
  (an index page), so their references are resolved.
- Protocol version: **1.0-rc.4** (rc.3 is merged; renaming the stage
  values is a wire change; nothing past rc.0 was published).
- JSON Schema in `schema/protocol/`: the stage enum.

In `spec/proposals/collections.md`: move "What each stage promises" out
of **Open** into the answered list, pointing at this design.

## Host (lsdocs)

- `crates/runtime/src/graph.rs`: order every cross-stage pair by stage
  (rule 1 for all pairs). Stage labels in errors and `--graph` use the
  new names.
- `crates/host/src/schedule.rs`: add the barrier. Today a document's next
  hook waits for its gates (earlier project hooks and read collections).
  Add one gate per stage boundary: a latch that fires once every
  document is done with every document hook of the earlier stages and
  every project hook of those stages has fired. A hook of a later stage
  waits for it. Generated documents join the latches of the boundaries
  they can still reach, as they join other nodes today.
- `crates/host/src/lib.rs` module docs: the pipeline steps name the new
  stages.
- Render still runs after `layout`; `index` after render; `audit` after
  `index`.
- Tests: an unrelated `layout` hook runs only after a slow `draft` hook
  on another document; a page generated in `edit` is seen by every `layout`
  hook; `audit` runs after `index`; the renamed startup errors.

## SDK (lsdocs-plugin-sdk)

- `Stage` enum: `Draft`, `Edit`, `Layout`, `Index`, `Audit`, with
  the wire names above.
- Python, Node and Lua bindings: the same names.
- Docs and doctests use the new names.

## First-party plugin migration

| Plugin | Hook | From | To | Why |
|---|---|---|---|---|
| apidoc | `collect`, `generate` | structure | `draft` | |
| apidoc | `apply` (expands its placeholders) | resolve | `edit` | Stays in `edit` (changed after review): in `draft`, one language plugin's `apply` could run before another's `generate` and miss its pages. In `edit`, every `generate` has finished first, and data flow runs `apply` before transform-links. |
| apidoc language plugins | their hooks | as now | same mapping | |
| extras | `expand` | resolve | `draft` | Buttons and tabs carry references for `edit`. |
| sphinx-addons | `apply`, `collect`, `titles`, `site` (generates `genindex`) | resolve | `edit` | `site` stays in `edit`: it writes `sphinx-addons-site` (read by `apply`) and `link-targets` (read by transform-links). Settles sphinx-addons#27: every generator in `draft` finishes first, so the index page comes after them. Pin with a test using a second, `draft`-stage generating plugin. |
| transform-links | all | resolve | `edit` | |
| ext-ref | `objects`, `titles`, `targets`, `roles` | resolve | `edit` | |
| ext-ref | `files` | assemble | `index` | |
| transform-nav, transform-toc, transform-highlight | all | decorate | `layout` | Nav sees every generated page. |
| render-html | `files` | assemble | `index` | |

lsdocs-apidoc#21 (index object directives in pages other plugins
generate): with `draft` complete before `edit`, apidoc's indexing hook
placed in `edit` sees every drafted page. Whether that closes #21 is
checked during migration, not assumed.

## Hosted docs (lsdocs.github.io)

Update every page naming stages: `reference/protocol.md`,
`authoring/index.md`, `authoring/rust.md`, `authoring/python.md`,
`authoring/node.md`, `authoring/other-languages.md`,
`guide/configuration.md`, `plugins/index.md`. Explain the promise in
`authoring/index.md`, with the stage names and one example hook per
stage.

## Left to the builder

- How the stage gate is represented in `schedule.rs` (a synthetic node
  or a counter), as long as generated documents are counted.
- Diagnostic wording for the renamed errors.
- Test names and fixtures.
- Merge order follows the last rollout: protocol → SDK → plugins → lsdocs
  → hosted docs, bumping each `Cargo.lock` after its dependencies merge.

## Calls made in this write-up

Not discussed; decided here, open to change:

- The version becomes 1.0-rc.4.
- `audit` is project scope only, read-only by convention, and may still
  write `files`.
- apidoc's and extras' placeholder expanders move to `draft`.
- sphinx-addons' `site` stays in `edit`.
