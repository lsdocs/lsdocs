# Stage priorities and the `generate` stage (protocol 1.0-rc.5)

Status: approved direction, design for review. Follows
[the stage-barriers design](2026-12-14-stage-barriers-design.md) (rc.4).

## Intent

rc.4 made every stage a barrier, so the order *across* stages is settled.
The order *within* a stage is still inferred from declarations (ordering
rule 3, data flow), and that inference has a trap: its rules are each
reasonable, but together they can promise two contradictory orders.

- lsdocs#54: a node flow can order a hook that reads `documents` before
  the hook that generates pages, so the reader never sees them.
- lsdocs#48: a pair whose data flows both ways (a collector that reads
  `documents` and feeds a generator through a collection) is decided by
  config order, and fails startup in one of the two orders.
- Fixing #54 the obvious way (every generator before every `documents`
  reader of its stage) turns #48's pair into a real cycle.
- lsdocs-protocol#37: a node kind in `reads` both orders a hook and
  filters the documents it gets, so a hook cannot be ordered after the
  writers of inline text without being sent every page. Five plugin
  issues wait on it (transform-links#18, ext-ref#20, extras#21,
  sphinx-addons#25, #26).

sphinx-addons shows the cost in code: its hook comments explain which
inferred flows would order its pipeline wrongly and which `after` pins
undo them.

The user's direction: stop inferring order. Order within a stage by an
explicit **priority**, like Sphinx's transform `default_priority` and
event-listener `priority`, with named levels like logging levels. And
make sure **every page exists before anything reads it**, by a new first
stage, `generate`.

## Goals

- One ordering rule within a stage that a plugin author can read off
  the declarations: priority, then config order.
- Every hook from `draft` on sees every page (except late pages, below).
- `reads` keeps its other jobs (document filter, cache key, collection
  delivery, the collection-completeness check) and stops ordering.
- Closes lsdocs-protocol#37, lsdocs#54, lsdocs#48, and the plugin issues
  above where a priority fixes them.

## Non-goals

- The 1.0 freeze questions: subtree patches (lsdocs-protocol#13), shared
  site data (#14), several renderers (lsdocs#32).
- Policing what a hook writes; the host still trusts declarations
  (rc.4: "only promise completion").
- A compatibility layer for rc.4 declarations (see Approaches).

## Anti-goals

- Startup that succeeds or fails depending on config order.
- Any remaining inference of order from data flow within a stage: a
  second orderer that can disagree with priority is the trap again.
- Magic numbers with no convention: named levels and a per-stage guide
  are part of the spec, not an afterthought.

## The design

### Stages

`generate` → `draft` → `edit` → `layout` → render → `index` → `audit`.
Every stage is still a barrier.

| Stage | Before render | For |
|---|---|---|
| `generate` | yes | Bring pages into being: from settings, environment conditions, files, or the source pages (apidoc scans them, then builds API pages). |
| `draft` | yes | As rc.4, minus page generation. |
| `edit`, `layout`, `index`, `audit` | as rc.4 | as rc.4 |

- Document hooks in `generate` see the pages that exist when they run:
  the source pages, plus pages generated at a lower priority in
  `generate`.
- From `draft` on, every hook sees every page generated in `generate`.
- **Late pages.** A project hook in any stage before render may still
  write `documents` (a glossary or general index built from everything,
  as sphinx-addons' `site` does). Such a page goes through only the
  document hooks after its generator in priority order, in its stage and
  later ones. The spec says so plainly.

### Priority

- A hook declaration gains `priority`, an integer from 0 to 999. It is
  optional on the wire, and the default is 500. Lower runs first. A value
  out of range is a startup error naming the hook.
- Named levels, as constants in the SDKs and a table in the spec (the
  wire carries the number): `first` 100, `early` 300, `normal` 500,
  `late` 700, `last` 900.
- Per-stage conventions in the spec. For example, `edit`: expanding
  directives and roles into nodes `early`, resolving references
  `normal`, reading final text (titles, headings, inventories) `late`.
  The builder writes this table from what the first-party plugins need
  (see Migration).
- **Ties** go to config order of the plugins, then the plugin's own
  hook order (today's rule 4).

### Running a stage

- **On each page,** a stage's document hooks run strictly in priority
  order, related or not. Pages still run in parallel with each other.
  This replaces "unrelated hooks may run in either order on a document".
- **A project hook** runs once every lower-priority hook of its stage
  that writes what it reads has finished on every page.
- **A document hook after a project hook** waits for it on a page only
  if it reads what the project hook writes. Otherwise it may pass it:
  the strict order on a page is among document hooks, and a project
  hook is not on any page.
- Pages a project hook generates join the walk at that hook's position
  (as today's "go through the document hooks the generating hook
  precedes", with "precedes" now meaning priority order).

### Declarations

- `reads` no longer orders. A node, directive or role kind in `reads`
  filters which pages a document hook is sent (now written into
  wire.md, which today does not describe the filter at all). `reads`
  still keys the cache and triggers collection delivery.
- **`{"documents": {}}` in `reads` is removed.** It had no job left.
  `writes` `documents` stays: it marks a generator.
- **`before` / `after` are removed.** Priority covers them; only
  sphinx-addons and transform-links use them today.
- Ordering rule 3 and the startup errors tied to rule 3 and
  `before`/`after` go. These stay:
  - a hook that reads a collection ordered before a writer of it (a
    later stage, or a lower priority in the same stage). A collection is
    only read once complete. A tie between hooks of different plugins is
    an error too, rather than letting config order decide it; within one
    plugin, the plugin's own hook order decides;
  - a renderer that reads a collection an `index` or `audit` hook
    writes;
  - a hook or renderer that writes `pages`, a hook that reads it outside
    `index` or `audit`, or one that reads `files`;
  - shape mismatches.
- `index` and `audit` stay `project` scope only.

### Protocol version

This breaks rc.4 declarations (new stage, `priority`, removed items), so
it is **1.0-rc.5**. `Stage` gains `Generate` as its first variant, so the
`Ord` derive still follows stage order.

## Approaches

Ordering within a stage:

- **Fix the inference** (lsdocs#54 as a collection-like flow, lsdocs#48
  by letting collection flows win). Rejected: the two fixes collide, and
  more inference rules mean more unexpected orders.
- **Priority as a tiebreaker only**, in place of config order. Rejected:
  inference still does most of the ordering, so #54 and #48 stay.
- **Priority replaces data-flow ordering (chosen).** One rule, all three
  issues go away; authors take on ordering explicitly.

Guaranteeing pages exist before they are read:

- **A reserved early priority band in `draft`**, with a startup error for
  a page reader ahead of a generator. Rejected: a priority rule instead
  of a barrier.
- **A `generate` stage (chosen).** A barrier, so the guarantee is
  structural. The cost is reopening the stage names settled in rc.4.

Rollout:

- **A. One rc.5 cut, like rc.4 (chosen).** One PR set in dependency
  order, with no compatibility code. The cost is another lockstep merge
  chain.
- **B. Deprecate, then remove.** rc.5 keeps inference as a fallback for
  hooks without a priority, and rc.6 removes it. Rejected: two orderers
  that can disagree, for plugins that are all first-party.
- Host first, plugins later (SDK keeps no-op builders). Dropped: lsdocs
  unifies every plugin onto one SDK and protocol, so the lock bumps are
  lockstep anyway.

## Rollout (approach A)

PRs, merged in this order, each repo on branch
`claude/protocol-plugins-perspective-7tu1mf`, with lock bumps after each
dependency merges (as in rc.4):

1. **lsdocs-protocol.** `spec/wire.md`: stages, priority, running a
   stage, the document filter, removed items, startup errors. The types:
   `Stage::Generate`, `HookDecl.priority` (`u16`, default 500, skipped
   when 500), removing `before`/`after` and `Data::Documents` from reads.
   Whether `Data::Documents` stays as a write-only item or becomes a
   `generates: true` flag is the builder's call. Generated schema and
   examples. A note in `spec/proposals/` that rc.5 supersedes the
   ordering parts of the plugin-graph and collections proposals. Closes
   #37.
2. **lsdocs-plugin-sdk.** Rust `Hook::priority(u16)` plus
   `Priority::{FIRST, EARLY, NORMAL, LATE, LAST}`. `after`, `before` and
   `reads_documents` removed. Python, Node and Lua bindings get the same
   names, and the port tests are updated.
3. **Plugins**, in parallel. See Migration.
4. **lsdocs.** `crates/runtime/src/graph.rs`: order by stage, then
   priority, then config order, with rule 3 removed. The collection
   check uses priority. `crates/host/src/schedule.rs`: per-page strict
   priority order, project-hook waits as above, and generated pages
   joining at their generator's position. `lsdocs build --graph` shows
   each hook's priority. The CLI test from rc.4,
   `every_api_page_is_generated_before_any_apply`, becomes a test that
   every `draft` hook sees apidoc's pages. Closes #54 and #48.
5. **lsdocs.github.io.** Plugin-author guide: the `generate` stage,
   priorities and the per-stage table, and generating pages.

## Migration of first-party plugins

The builder chooses each priority and records the choices in the plan.
Known constraints:

- **apidoc** (and the four language plugins' declared-hooks tests):
  `collect` and `generate` move to `generate`, and `apply` stays in
  `edit`. Several language plugins each have `collect` and `generate` in
  one stage. Their `collect` must not read another's generated pages
  unless it wants them; it filters on object directives, so a priority
  that puts every `collect` before every `generate` keeps rc.4's
  behaviour.
- **sphinx-addons** (the hard case; plan decision: `collect`, `titles`
  and `site` move to `generate`, after apidoc's generators, as apidoc's
  pipeline does; `apply` stays in `edit` at `early`): `collect` and `titles` feed `site`
  (which writes the index page and `link-targets`), and `site` feeds
  `apply`. Today `after` pins hold this together. With priorities the
  pipeline is `collect`/`titles` < `site` < `apply`. `apply` turns
  cross-reference roles into `pending_reference`, which transform-links
  resolves, so transform-links' `resolve` and `apply` must come after
  sphinx-addons' `apply`. sphinx-addons#25 and #26 ask for `collect`
  after other plugins' heading rewriters. The builder checks which
  plugins rewrite heading text in `edit`, and whether a `late` `collect`
  still fits before `site` and `apply`. If it does not, those two issues
  stay open, with a note.
- **transform-links:** `collect`, `titles`, `index`, `resolve`, `apply`
  and `backlinks` keep their internal order by priority, replacing its
  one `after`. `collect` and `titles` read final text, so they go `late`
  relative to rewriters. That fixes transform-links#18 if its readers
  all fit after the rewriters.
- **ext-ref:** `objects` and `titles` read final heading text, so they
  go `late` (ext-ref#20). `files` stays in `index`.
- **extras:** `expand` runs in `generate` at 600 (revised after the
  final review): after the generators (500), before the collectors
  (700), so sphinx-addons' todo copies hold expanded buttons, as in
  rc.4. extras#21 is fixed by priority: a hook that rewrites its
  directives' inner nodes first declares a lower one.
- **transform-nav, transform-toc, transform-highlight, render-html,
  ext-links:** drop `reads_documents` and `after`, take `normal` unless a
  constraint appears.
- apidoc#20 (indexing objects inside a false `only`) is not fixed by
  this: `collect` moves earlier, further from sphinx-addons evaluating
  `only`. It stays open.

Close each issue only when its fix lands, with a test that pins it.

## Left to the builder

- The per-stage priority table in the spec, and every first-party
  hook's priority.
- `Data::Documents` as a write-only item, or a `generates` flag.
- How the scheduler represents in-stage project-hook waits (an extension
  of rc.4's barrier nodes is the natural fit).
- Cache keys need no change (plan decision): a hook's key covers the
  document as it reaches the hook, which already reflects every hook
  before it.
- Whether `lsdocs build --graph` groups by stage and priority.
