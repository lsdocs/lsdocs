# Versioned documentation, a version picker and a repository link

Status: approved design (2026-12-15).

## Intent

Let an lsdocs site publish several versions of its documentation side by
side, and let readers switch between them from the page header, on any
host. Two setups must both work:

- **Self-hosted versioning**, in the spirit of mkdocs' `mike` plugin: each
  release's build is added to a folder that already holds the earlier
  ones (typically a checkout of a `gh-pages` branch), next to a
  `versions.json` listing them.
- **ReadTheDocs**, whose Addons provide the versions the project has on
  RTD. The default theme draws its own picker from that data.

They are not exclusive: an RTD project pinned to one tag can still hold
lsdocs' own versions inside it (say, one per protocol version). Where
both exist, lsdocs' own list is the one shown.

Versioning is a **plugin** that moves the output root, whatever the
render format, and tells other plugins about the versions through a
collection. In the same header, add a link to the project's git
repository.

lsdocs is not copying mike's or mkdocs' command line; the aim is the
outcome, with lsdocs' own shape.

## Goals

### The `versions` plugin

A new first-party plugin, `versions`, in a new repository
`lsdocs/lsdocs-versions` (crate `lsdocs-versions`), built into lsdocs as
`builtin = "versions"` like the other first-party plugins.

- **Its version** is `[project] version` (already in `initialize`; also
  `LSDOCS_VERSION`). With the plugin configured and no version, startup
  fails.
- **Its settings**, in `.config/lsdocs/<name>/settings.toml` like every
  lsdocs plugin's: `aliases` (list), `default` (bool), `title` (string,
  default: the version). A version request from the CLI
  (`project.versioning`, below) replaces each value it carries.
- **Its prefix**: it declares the output prefix `<version>` at
  startup (protocol change 1), so the build goes to
  `<output_dir>/<version>/`.
- **An early hook** (project scope, `generate`, priority `first`)
  writes the `versions` collection: one entry
  `{version, title, aliases, list: <URL of versions.json relative to
  the build root, "../versions.json">, versions: [{version, title,
  aliases}]}` (the list as it will be after this build). Its exact shape
  is the builder's, as long as render-html can read the current version
  and the file's URL from it.
- **An `index` hook** reads `pages` and writes, as `outside` files
  (protocol change 4):
  - `versions.json`, mike's format: `[{"version", "title", "aliases"}]`;
    mike's optional `properties` is kept as found. A new version goes
    first; a rebuilt version keeps its place (no version parser; a
    branch mike published keeps its order). An alias moves off any other
    version that had it.
  - `<alias>/<path>` for every HTML page: a redirect page
    (`meta refresh`, a link, `rel=canonical` to the target). *Call made
    in writing the plan:* other formats get no alias page (one info
    diagnostic): files are not on disk yet when `index` hooks run, so
    they cannot be copied there.
  - with `default`, `index.html` redirecting to `<version>/`.
- **Existing alias folders** are generated output, never authored: before
  writing an alias the plugin removes whatever is at `<alias>/` itself (a
  symlink, mike's default alias type, is removed, not followed; a folder
  is deleted). This is the one thing it does to disk directly. A name
  that is both an alias and a version, or an alias that is a version's
  folder, is an error.

### The CLI

`lsdocs build version VERSION [--alias NAME]... [--default] [--title TEXT]`

- A subcommand of `build`; `build`'s options (`-c`, `--source-dir`,
  `--output-dir`, `--base-url`, `--no-cache`, `-W`) are accepted on
  either side of `version`. Plain `lsdocs build` is unchanged.
- It sets `[project] version` and sends a **version request** to every
  plugin: `project.versioning` in `initialize` (`{aliases, default,
  title}`, only what was given). The CLI does not know which plugin
  builds versions: the builtin `versions` plugin and a third-party
  replacement read the same request. *Call made in writing the plan,
  revised with the user:* earlier drafts targeted the plugin with
  `builtin = "versions"` (by environment variables, then by settings
  overrides); a plugin replacing the builtin would have been missed.
- After startup the host checks that some plugin declared a prefix
  segment equal to the requested version; otherwise the build fails
  ("no configured plugin builds versions"). An i18n prefix such as `fr`
  does not count.
- `--graph` with `version` is rejected.

### Protocol changes (lsdocs-protocol, next rc)

1. **`output_prefix` capability.** The `initialize` result's
   capabilities may carry `output_prefix`, an `output-path`. Prefixes of
   several plugins are joined in config order, the first outermost (an
   i18n plugin listed before `versions` gives `fr/2.1/`).
2. **Adjusted site in `initialized`.** The `initialized` notification
   carries `site` (as in `initialize`, with `base_url` ending in the
   whole prefix and `/`) and `output_prefix` (the whole joined prefix).
   A plugin that uses `base_url` uses this one; the `initialize` one is
   the site root's.
3. **The output directory in `initialize`.** `project.output_dir`, the
   absolute output directory (the site root, without prefixes), so a
   plugin can read what earlier builds left there.
4. **Files outside the prefix.** A `files` entry may carry
   `base: "outside"`: its `path` is then relative to the folder the
   writing plugin's own prefix segment sits in. Without a prefix of its
   own, a plugin's `outside` entry is an error (dropped with a
   diagnostic). Clash detection covers `outside` paths too.
5. **Version request.** `project.versioning` in `initialize`:
   `{aliases, default, title}` from `lsdocs build version`, absent
   otherwise. It is part of the project info, which the cache keys
   already cover.

The host applies the prefix to every page, copied file and `files`
entry; `pages` paths stay relative to the build root (the prefixed
folder). The output manifest records the files under the build root and
the `outside` files, keyed by the build root, so building 2.1 then 2.2
from one checkout never prunes 2.1.

### render-html and the default theme

- render-html reads `versions` (optional; nobody writing it means an
  unversioned build) and takes `base_url` from `initialized`.
- Templates get the version data (e.g. `site.version`, `versions`) and a
  canonical URL.
- **Canonical link**: each page gets `<link rel="canonical">` to its own
  URL, when the (adjusted) `base_url` is absolute; otherwise none. On
  ReadTheDocs, `READTHEDOCS_CANONICAL_URL` is the base URL when none is
  given (host: an override like `LSDOCS_BASE_URL`, lower precedence).
- **Header**, in order: search, repository link, version picker, color
  scheme toggle (`.lsd-header-tools`).
- **Repository link**: theme setting `repo_url`; icon by host (GitHub,
  GitLab, Codeberg, Bitbucket), else a generic code icon.
- **Version picker**, shown only when it has a list. Sources, in order:
  1. with a `versions` entry, the `versions.json` it names, fetched when
     the page loads (so older versions show newer ones), falling back to
     the list in the entry if the fetch fails;
  2. ReadTheDocs Addons' data (below).
  Switching keeps the current page when that version has it, otherwise
  goes to the version's home page.
- The `plain` theme gets neither control.

### ReadTheDocs

Checked against RTD's documentation sources (`docs/user/addons.rst`,
`flyout-menu.rst`, `intro/mkdocs.rst`,
`reference/environment-variables.rst` in readthedocs/readthedocs.org):

- The theme puts `<meta name="readthedocs-addons-api-version"
  content="1">` on every page (inert off RTD) and listens for
  `readthedocs-addons-data-ready` on `document`;
  `event.detail.data()` gives `versions.current.slug` and
  `versions.active[]` (`slug`, `urls.documentation`), and
  `projects.translations` (for a later language picker).
- RTD's flyout is configured in the project dashboard; a theme can only
  set its default position (`<readthedocs-flyout position>`). The hosted
  docs tell RTD users to turn it off there. Hiding it from the theme
  with CSS is the builder's call (undocumented by RTD).
- RTD builds write to `$READTHEDOCS_OUTPUT/html/` (custom
  `build.commands`); `READTHEDOCS_VERSION` is the version's slug,
  `READTHEDOCS_CANONICAL_URL` its canonical base URL. RTD starts each
  build from an empty output folder, so lsdocs' own versions inside an
  RTD project need earlier ones fetched first, as in any CI.

### Hosted docs (lsdocs.github.io)

The `versions` plugin and `build version`; publishing a versioned site
(a GitHub Actions example that checks out `gh-pages` into the output
folder first); ReadTheDocs (`.readthedocs.yaml`, the flyout setting);
the theme's `repo_url` and picker; and the protocol changes in the
protocol reference.

## Non-goals

- **Git.** lsdocs neither checks out, commits nor pushes. Keeping earlier
  versions in the output folder is the user's job (see "Later").
- Deleting a version, renaming or removing an alias, or changing the
  default without a build: hand edits to `versions.json` for now.
- Building several versions in one run.
- A language picker or per-language builds (lsdocs/lsdocs#51); the
  prefix order only leaves room for them.
- A picker or repository link in the `plain` theme.
- Search across versions.
- `lsdocs serve` with versions is not a goal; with the plugin
  configured it serves the version folder and the picker works, as a
  side effect.

## Anti-goals

- A build of one version that deletes or changes another version's
  files.
- A link that only works at the site root: every link stays relative.
- A picker that shows dead entries, or appears empty.
- The version plugin knowing about languages.

## Layout, now and with languages

```
<output_dir>/
  versions.json
  index.html          redirect to the default version
  2.1/ ...            a version build
  2.0/ ...
  latest/ ...         redirects into 2.1
```

With translations (#51), the language folder goes outside, as on
ReadTheDocs: `<root>/en/2.1/`. The i18n plugin declares its prefix too,
listed before `versions`; `versions`' `outside` is then `<root>/en/`, so
each language has its own `versions.json` and a lagging translation
lists only the versions it has. A configurable folder order is a
possible later option.

## Approaches considered

- **Where versioning lives.** A CLI-only feature (the CLI writes
  `versions.json` and alias redirects) was the first draft; the user
  chose a plugin that moves the output root, so it works with any render
  format and tells other plugins through a collection.
- **How the root moves.** (A, chosen) the plugin declares a prefix at
  startup; the host applies it and sends the adjusted site in
  `initialized`. (B) a host setting moves the root and the plugin only
  manages the list: a smaller protocol change, but the version is stated
  in two places. The root cannot move from a hook's output: `base_url`
  reaches plugins at startup.
- **Building versions.** (chosen) add one build to a versioned folder;
  a mike-like command that commits to a branch is deferred; one run
  building many versions from tags is dropped (each tag may need its own
  config and plugin versions).
- **CLI shape.** `build version VERSION` (user's choice) over a
  `--deploy-version` flag.

## Later

- **Git, in a mike-like command** (deploy, delete, set the default, move
  aliases, commit and push), built on `build version`. Design it with an
  **opt-in plugin that tracks document authorship from git history**
  (authors and last-changed dates per page), so both share one way of
  reading repositories (a library such as `gix`, or the `git`
  executable).
- A language picker, once #51 decides the build shape.
- A configurable folder order.

## Left to the builder

- clap's shape for `build` with an optional subcommand and options on
  both sides.
- The `versions` collection's exact shape and the template variables.
- The redirect page's markup.
- The picker's component and markup, following the theme's `lsd-`
  components; the repository icons.
- How the SDK exposes `output_prefix`, `outside` files and the
  `initialized` site.
