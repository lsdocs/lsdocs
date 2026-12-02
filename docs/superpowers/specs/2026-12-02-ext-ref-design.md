# External references: `ext-ref` and `ext-links` (#11)

Status: draft for review. Issue: lsdocs/lsdocs#11.

## Intent

Let an lsdocs project link to objects and labels documented by other
projects the way
`sphinx.ext.intersphinx` does, and let other projects link to it. The
inventory format is Sphinx's `objects.inv` for now. That is one format
among others, not the only one: Doxygen tag files come later, once
apidoc-clang matures. In the same pass, port `sphinx.ext.extlinks` as
`ext-links`: roles that expand to URLs from a template.

Doing this needs one thing the doctree lacks: a reference that a plugin
could not resolve has to stay in the tree as a reference, so that a later
plugin can resolve it, and so that what nobody resolves is reported.
Today `apidoc-plugin` turns such a reference into plain text.

## Goals

- **Pending references.** A new doctree node, `PendingReference`, for a
  cross-reference that no plugin has resolved yet. Resolvers leave it in
  place on a miss.
- **Object targets.** A new doctree node, `ObjectTarget`, for an anchor
  that names a documented object (domain, kind, name). Used to export
  this project's inventory.
- **Missing references are reported by the host.** After the transform
  phase, the host replaces every remaining `PendingReference` with its
  children and adds a `missing-reference` warning. This works whichever
  plugins are configured.
- **`-W` / `--fail-on-warning`** on `lsdocs build`: any warning fails
  the build (after it runs to the end, as errors already do).
- **`ext-ref` plugin**, in a new repository `lsdocs-ext-ref`:
  - reads Sphinx inventories (v2 `objects.inv`) from a URL or a local
    file, downloads them and caches them
  - resolves `PendingReference` nodes against them, turning each into a
    `Link` to the external URL
  - writes this project's own `objects.inv` at the output root
- **`ext-links` plugin**, in the same repository: roles defined in
  settings, each expanding its text into a URL from a template, with an
  optional caption template.

## Non-goals

- Doxygen tag files (`[doxygen-tags]`, later).
- Other URL-template sets (cppreference and the like) beyond what
  `ext-links` gives.
- Intersphinx's explicit-inventory syntax (`:external+python:py:func:`,
  or a `python:` prefix in the target). Later, if needed.
- Inventory formats other than Sphinx's v2 (v1 is from 2009).
- Checking that external URLs exist.

## Anti-goals

- A reference that silently becomes plain text. Whatever no plugin
  resolves must be reported (`missing-reference`), and `-W` must be able
  to fail the build on it.
- A build that hangs on the network. Downloads have a timeout, and a
  failed download falls back to the cache or a warning, never an error.
- Keeping present code unchanged at the cost of a worse model. This is
  pre-1.0; breaking changes to plugins, the doctree and settings are
  fine.

## Constraints

- The protocol version stays `1.0-rc.1`: it has not been released, so
  the new node kinds go into it as they are.
- Every lsdocs repository's conventions (AGENTS.md): workspace
  dependencies, lints (no `unwrap`/`expect`/`panic` outside tests,
  `missing_docs`), ASCII comments, LF, Conventional Commits, `nur ci`.
- Plugins' settings are read from `.config/lsdocs/<config name>/settings.toml`
  at `initialize`, as the other plugins' are.
- Plugins run in config order. The order a project needs is: the local
  resolvers (`apidoc` languages, `sphinx-addons`), then
  `transform-links`, then `ext-ref`. `ext-links` can go anywhere before
  the renderer.
- New repository: creating `lsdocs/lsdocs-ext-ref` on GitHub, and adding
  it to `scripts/org.nuon` in every repository that keeps the list, is
  done by the maintainer.

## Approaches

Decided in conversation:

1. **Where a pending reference lives.**
   - Picked: **a new node, `PendingReference`.** It reads as what it is
     (Sphinx's `pending_xref` is a node of its own too), and a tree dump
     shows unresolved references plainly.
   - Not picked: an `object` field on `LinkTarget`, next to `label`. It
     would have changed fewer plugins, but an unresolved reference would
     have looked like a link.
2. **Who reports what nobody resolved.**
   - Picked: **the host**, after the transform phase. It works with any
     set of plugins and does not depend on plugin order.
   - Not picked: `transform-links`. A project without it would report
     nothing, and it would have to run after `ext-ref`.
3. **How local objects are marked for export.**
   - Picked: **a new node, `ObjectTarget`.** It says what it is, and
     breaking changes are fine at this stage.
   - Not picked: an `object` field on `Anchor`.
4. **How a plugin that is not a renderer writes a build-wide output file.**
   - Picked: **every plugin whose render capability sets `all` gets
     `render/transform/all`**, whether it has render formats or not. The
     host merges every plugin's `files` and checks them as it checks the
     renderer's. This is a protocol change, made within `1.0-rc.1`.
   - Not picked: a new phase for build-wide output files (more protocol, host and
     SDK work), or `ext-ref` writing the file itself (outside the host's
     output tracking and stale-file cleanup).
   - The wider question (which plugins take part in which renderer's
     workflow, ordering, concurrent renderers) is lsdocs/lsdocs#32.
5. **What happens to `sphinx-addons`' `extlinks`.** It already does what
   `ext-links` does (an `extlinks` setting with `url` and `caption`).
   - Picked: **move it into `ext-links` and remove it from
     `sphinx-addons`**, a breaking settings change. `sphinx-addons` stays
     about docutils/Sphinx syntax, and external links live together.
   - Not picked: keep it in `sphinx-addons` and drop `ext-links`.
6. **Where `ext-links` lives.**
   - Picked (my call): **the same repository as `ext-ref`**, as a second
     crate and builtin. Both are about links to other projects' documentation, and they
     share settings conventions.

## Design

### Doctree (`lsdocs-doctree`)

`PendingReference` (inline):

| Field | Type | Meaning |
|---|---|---|
| `domain` | `String` | `py`, `cpp`, `js`, ..., or `std` for labels, terms and documents. |
| `role` | `String` | The role without its domain: `func`, `class`, `ref`, `doc`, `term`, ... |
| `target` | `String` | The target as written, title split off, `~` and leading `.` removed. |
| `scope` | `Vec<String>` | The qualified scope it was written in (module, class), for scoped lookups. |
| `explicit` | `bool` | The author gave a title. If not, a resolver may replace `children` with a better title. |
| `attrs` | `BTreeMap<String, Value>` | Domain-specific extras. |
| `children` | `Vec<Node>` | What to show, resolved or not. |
| `span` | `Option<Span>` | As other nodes. |

`ObjectTarget` (block or inline, like `Anchor`):

| Field | Type | Meaning |
|---|---|---|
| `id` | `String` | The anchor id, as `Anchor::id`. |
| `domain` | `String` | `py`, `cpp`, `std`, ... |
| `kind` | `String` | The object type as inventories name it: `function`, `class`, `method`, `label`, `term`, ... |
| `name` | `String` | The fully qualified name, e.g. `os.path.join`. |
| `display` | `Option<String>` | A display name, if it differs from `name` (a section title, say). |

Everything that collects or renders anchors treats an `ObjectTarget` as
an anchor with its `id`:
- `transform-links`' anchor index and check
- `render-html`'s body renderer
- the MyST parser and `sphinx-addons`, wherever they produce or look for
  `Anchor`
- the host's `normalize`, if it touches anchors

The schema in `lsdocs-doctree/api` is regenerated.

### Resolvers

- **`apidoc-plugin`** (`domain.rs`, `render.rs`):
  - emits `ObjectTarget` instead of `Anchor` for every item's anchor
  - in `role()`, emits a `PendingReference` with its domain, role,
    target, scope, `explicit` and the shown text as children when
    `index.resolve` finds nothing (instead of `vec![shown_node]`)
- **Parsers** (`lsdocs-rst`, `lsdocs-markdown`'s MyST parser): an
  explicit label (`.. _My_Label:`, MyST's `(label)=`) is the one place
  that knows the label was written by the author, and its spelling. The
  parser emits `ObjectTarget { domain: "std", kind: "label", name: <as
  written>, display: <the section title, if the label is on a section> }`
  with the same `id` as the target (the section's id for a section
  label). `normalize` does not count an `ObjectTarget` that shares its
  enclosing section's id as a duplicate id. Inventories compare labels
  lower-cased.
- **`sphinx-addons`**:
  - Its `extlinks` setting, roles and tests are removed (they move to
    `ext-links`). Its README gets a migration note: move the
    `[extlinks.<role>]` entries to `ext-links`' settings as
    `[links.<role>]`, same `url` and `caption`.
  - `:ref:` becomes a `PendingReference` (`std`, `ref`), always, not a
    `Link` with a `label` target.
  - `any`, `numref`, `term`, `doc` and the std-domain object roles emit a
    `PendingReference` on a miss, where they now warn and emit plain
    text.
  - The std-domain object directives (`option`, `envvar`, ...) emit
    `ObjectTarget`.
- **`transform-links`**:
  - resolves `PendingReference { domain: "std", role: "ref" }` against
    the project's anchors, as it resolves `label` targets today. On a miss
    it leaves the node alone instead of reporting `broken-label`.
  - `LinkTarget::label` stays, for links that name a label directly.

### Protocol and host (`lsdocs-protocol`, `lsdocs`, `lsdocs-plugin-sdk`)

- `spec/wire.md` and the capability docs: `render/transform/all` goes to
  every plugin whose render capability has `all: true`, in config order,
  after the renderer's own call. A plugin with `all: true` and no
  `formats` renders nothing; it only takes part in this call.
- The host selects the renderer as now (the first plugin with formats).
  It then calls `render_all` on every plugin with `all: true`, gathers
  their `files`, and writes them through the same path checks.
  - Two plugins writing the same path is an error.
  - A file may not replace a rendered page, as now.
- The SDK's builder lets a plugin set `render.all` without a renderer.

### Host (`lsdocs`)

- After the transform phase, before render, a pass over every document
  replaces each `PendingReference` with its children and adds a
  diagnostic: severity warning, code `missing-reference`, the reference's
  span, message ``no target for `{domain}:{role}` `{target}` ``.
- `lsdocs build -W` / `--fail-on-warning`: the exit status is a failure
  if the report has any warning or error. Without it, only errors fail
  the build, as now. `serve` does not take it.

### `ext-ref`

**Settings** (`.config/lsdocs/<name>/settings.toml`):

```toml
# How long a downloaded inventory is used before it is fetched again.
refresh_days = 5
# How long one download may take.
timeout_secs = 10
# Write this project's objects.inv.
export = true

[sphinx-inventories.python]
url = "https://docs.python.org/3/"
# Where the inventory is, if not `<url>/objects.inv`: a URL, or a path
# relative to the project root.
# inventory = "inventories/python.inv"
```

Each key under `[sphinx-inventories]` names an inventory. Domains don't
come into it: one inventory holds every domain its project documents.
`[doxygen-tags]` comes later, in the same shape.

**Fetching and the cache:**
- At `initialize`, each inventory is read: a local file directly, a URL
  from `.lsdocs-cache/ext-ref/<name>.inv` if it was fetched less than
  `refresh_days` ago, else downloaded (with `timeout_secs`) and cached.
- `serve` keeps the plugin running, so it never fetches again during a
  session. A restart (`r`, or a settings change) reads the cache again.
- When a download fails, a stale cache entry is used with a warning. With
  no cache entry either, a warning is logged and that inventory is
  empty, so its references end up as `missing-reference`.
- The cache file and its age are part of the plugin's `config_files`
  digest only through the cache key the plugin sets: a re-fetched
  inventory with new contents must not reuse cached transform results.

**Resolving:**
- It is a transformer that selects `pending_reference` nodes and
  `custom:role` nodes.
- It declares, as syntax, the domain roles in its table (`py:func`,
  `py:class`, `cpp:func`, `std:ref`, ...), so a project that documents no
  Python can still write `:py:func:` to Python's docs. A role node of a
  domain in its table that is still in the tree when `ext-ref` runs is
  resolved like a `PendingReference` (title split, `~` handled, empty
  scope). When `apidoc` is configured, it comes earlier and handles its
  own roles first. A miss becomes a `PendingReference`, for the host to
  report.
- A reference matches an inventory entry `name domain:objtype priority
  uri dispname` when:
  - the domains are equal
  - the role maps to the object type. There is a per-domain table, as
    Sphinx's domains have: `py:func` takes `py:function`, `py:meth`
    takes `py:method`, `py:class` takes `py:class` and `py:exception`,
    `std:ref` takes `std:label`, `std:doc` takes `std:doc`, `std:term`
    takes `std:term`, and so on for `c`, `cpp`, `js`, `rst`. A role the
    table doesn't know takes the object type of the same name.
  - the name equals the target. For a scoped reference, names in the
    scope are tried innermost first (`scope + target`), then the bare
    target. `std:label` and `std:term` compare lower-cased, as Sphinx
    does.
- On a match, the node becomes a `Link` to the entry's URI (`$`
  expanded to the name, joined to the inventory's base URL). An untitled
  reference (`explicit: false`) gets the entry's `dispname` as text when
  it isn't `-` and the role is `ref`, `doc` or `term`. Otherwise the
  children stay.
- When several inventories match, the first in settings order wins.
  Within one inventory, the entry with the lowest priority number wins.
- No match: the node is left alone for the host to report.

**Export:**
- In its collect pass, the plugin gathers from every document:
  - every `ObjectTarget`
  - every document's title, as `std:doc`
- In `render/transform/all` it writes `objects.inv` (v2 header, then the
  zlib-compressed entries) to the output root. Each entry's URI comes
  from the `RenderedPage` path of the document defining it, plus `#id`.
  `$` replaces the name in the URI where Sphinx would.
- Project name and version in the header: the project's title (`[site] title`), and an empty
  version (a `version` setting can come later).

### `ext-links`

**Settings:**

```toml
[links.issue]
url = "https://github.com/lsdocs/lsdocs/issues/%s"
# Optional: the link text; `%s` is the role's text. Without it, the text
# is the full URL, as extlinks does.
caption = "#%s"
```

**Behavior:** the same as `sphinx-addons`' `extlinks` today (its tests
move with it), with these settings:
- Each key under `[links]` is declared as a role (syntax) from
  `initialize`, so it works in reStructuredText and Markdown.
- A transformer turns each such role into a `Link`. It accepts
  `title <text>` as roles do: the title is the link text, and `<text>`
  fills `%s`. Without a title, the caption template applies.
- A URL template without `%s` is a settings error, reported at
  `initialize` (the plugin fails to start).
- A role name another plugin also declares: the first declaration in
  config order wins (`Syntax::merge`), as for every directive and role
  today. This is documented; a host-wide conflict warning is a TODO.

### Docs and housekeeping

- Each touched repository's README: Known limitations and TODO.
- `lsdocs` ROADMAP.md:
  - point the ticked `extlinks` item at `ext-links`
  - tick "Inventory export and import"
  - move the `ext-ref` item from "Plugins to write"
  - add a `[doxygen-tags]` TODO
- `lsdocs.github.io`: pages for `ext-ref` and `ext-links` (settings, the
  plugin order a project needs), and `missing-reference` and `-W` in the
  build docs.
- The `lsdocs` CLI: `ext-ref` and `ext-links` become builtins behind
  default features, as the other first-party plugins are.

### Tests

- **doctree:** round trip of both nodes, and a schema snapshot.
- **host:**
  - a leftover `PendingReference` becomes its children plus one
    `missing-reference` warning, with its span
  - `-W` fails a build that has only warnings
- **resolvers:**
  - `apidoc` and `sphinx-addons` emit `PendingReference` on a miss and
    `ObjectTarget` for objects
  - `transform-links` resolves `std:ref` locally and leaves a miss alone
- **`ext-ref`:**
  - parsing a v2 inventory (a small checked-in `objects.inv` fixture)
  - role-to-object-type matching, scoped lookup, dispname use
  - writing an inventory and reading it back
  - the cache: fresh, stale, a failed download with and without a
    stale entry (with a local test server or a file URL; no network in
    tests)
- **`ext-links`:** expansion with and without a caption or title, and a
  template without `%s`.
- **End to end (`lsdocs`):** a project with `apidoc-python`,
  `sphinx-addons`, `transform-links`, `ext-ref` (with a local inventory
  file) and `ext-links`. It builds, links out where the inventory has
  the target, warns `missing-reference` where nothing does, fails with
  `-W`, and writes an `objects.inv` that `ext-ref` reads back.

## Order of work

Each step is its own PR, in this order:

1. `lsdocs-doctree`: the two nodes.
2. `lsdocs-protocol`, `lsdocs-plugin-sdk`, `lsdocs`: `render.all` for
   plugins that are not the renderer.
3. `lsdocs-render-html`, `lsdocs-transform-links`, `lsdocs-rst`,
   `lsdocs-markdown`: understand `ObjectTarget` as an anchor; the parsers
   emit it for explicit labels; `transform-links` resolves `std:ref`.
4. `lsdocs-apidoc`, `lsdocs-sphinx-addons`: emit the new nodes.
5. `lsdocs`: the host's `missing-reference` pass, and `-W`.
6. `lsdocs-ext-ref` (new repository): `ext-ref` and `ext-links`.
7. `lsdocs`: the builtins and the end-to-end test. Then the docs website.

## Left to the builder

- Crate choices: the HTTP client (blocking is fine: fetching happens at
  `initialize`; prefer few dependencies, no `syn` 2) and zlib (`flate2`
  with `miniz_oxide`, or similar).
- The exact role-to-object-type tables, taken from Sphinx's domains.
- How `ext-ref` keys its transform cache, as long as new inventory
  contents invalidate it.
- Splitting each step into commits.

## Calls I made (check these)

- `ext-ref` declares the domain roles of its table and resolves leftover
  role nodes of those domains, so it works without `apidoc`.
- The parsers, not `sphinx-addons`, emit `ObjectTarget` for explicit
  labels, keeping the label as written; it shares the section's id.
- Role-name collisions stay first-wins, documented, with a TODO for a
  warning.

- `ext-links` lives in `lsdocs-ext-ref`, and its settings table is
  `[links.<role>]`.
- Explicit labels become `ObjectTarget` (`std:label`), so they are
  exported. Generated heading ids are not exported. As in Sphinx, only
  labels the author wrote are linkable from outside.
- Every document is exported as `std:doc`.
- `-W` is on `build` only, not `serve`.
- Defaults: `refresh_days = 5`, `timeout_secs = 10`, `export = true`.
- When several inventories match, the first one in settings order wins.
