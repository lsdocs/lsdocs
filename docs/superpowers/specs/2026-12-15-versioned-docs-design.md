# Versioned documentation, a version picker and a repository link

Status: draft for review.

## Intent

Let an lsdocs site publish several versions of its documentation side by
side, and let readers switch between them from the page header. Two
hosting setups must both work:

- **Self-hosted versioning**, in the spirit of mkdocs' `mike` plugin: each
  release's build is added to a folder that already holds the earlier
  ones (typically a checkout of a `gh-pages` branch), next to a
  `versions.json` listing them.
- **ReadTheDocs**, whose Addons provide the list of versions the project
  has on RTD. The default theme draws its own picker from that data
  instead of RTD's floating menu.

The two are not exclusive: an RTD project pinned to one tag can still
hold lsdocs' own versions inside it (for example, one per protocol
version). Where both exist, lsdocs' own list is the one shown.

In the same header, add a link to the project's git repository.

lsdocs is not trying to copy mike's or mkdocs' command line. The aim is
the outcome (a versioned site, on any host), with lsdocs' own CLI shape.

## Goals

- **`lsdocs build version VERSION`**, a subcommand of `build`, which
  builds the project into `<output_dir>/<VERSION>/` and records the
  version in `<output_dir>/versions.json`.
  - `--alias NAME` (repeatable): `<output_dir>/<NAME>/` redirects to
    this version, page by page; the alias is recorded in
    `versions.json` and moved off any other version that had it.
    Redirect pages, not mike's default symlinks: symlinks do not survive
    every upload (CI artifacts, ReadTheDocs' output upload), while a
    redirect page works on any static host.
  - `--default`: `<output_dir>/index.html` redirects to this version.
  - `--title TEXT`: the version's label in the picker (default: the
    version).
  - All of `build`'s existing options (`-c`, `--source-dir`,
    `--output-dir`, `--base-url`, `--no-cache`, `-W`) are accepted on
    either side of `version`.
  - `VERSION` becomes `[project] version` for the build (plugins already
    receive it at `initialize`), and the version folder is appended to
    `site.base_url`, so the sitemap and other absolute URLs point into
    the version.
- **`versions.json`** in mike's format, so a `gh-pages` branch already
  published by mike can carry on with lsdocs:
  `[{"version": "2.1", "title": "2.1", "aliases": ["latest"]}, ...]`,
  newest first. mike's optional `properties` field is kept as found and
  otherwise ignored. *Order (call made in writing this up):* a new
  version goes first; a rebuilt version keeps its place. This needs no
  version-number parser and keeps the order of a branch mike published.
  Reordering is a hand edit for now.
- **A version picker** in the default theme's header, shown only when it
  has a list. Its sources, in order:
  1. `versions.json` in the folder above the current version;
  2. on ReadTheDocs, the versions from RTD Addons' data (see
     "ReadTheDocs" below).
  Switching keeps the current page if that version has it, and otherwise
  goes to the version's home page.
- **A repository link** in the default theme's header: a new theme
  setting, `repo_url`. Its icon follows the host (GitHub, GitLab,
  Codeberg, Bitbucket), else a generic code icon.
- **Header order**: search, repository link, version picker, color
  scheme toggle.
- **A canonical link** (*call made in writing this up*). Each page of a
  version build gets `<link rel="canonical">` to its own URL in its own
  version, when `site.base_url` is absolute (as for the sitemap);
  otherwise none. On ReadTheDocs, `READTHEDOCS_CANONICAL_URL` is used as
  `site.base_url` when none is given. An earlier draft pointed every
  version at the default version's copy; dropped, because a build may
  not change other versions' files, so older versions would keep
  pointing at whatever was the default when they were built.
- **Hosted docs** (lsdocs.github.io, in scope; attach the repository
  when the plan reaches it): the `build version` subcommand,
  publishing a versioned site (a GitHub Actions example that checks out
  `gh-pages` into the output folder first), ReadTheDocs, and the new
  theme settings.

## Non-goals

- **Git.** lsdocs neither checks out, commits nor pushes anything.
  Keeping earlier versions in the output folder is the user's job (in
  CI, one checkout step). See "Later" for when git comes in.
- Deleting a version, renaming or removing an alias on its own, or
  changing the default without a build. These are edits to
  `versions.json` (and folders) by hand until a later command does them.
- Building several versions in one run, from tags or folders. Each
  version can have its own `lsdocs.toml` and plugin versions.
- A language picker and per-language builds (lsdocs/lsdocs#51); the
  layout below only leaves room for them.
- A picker or repository link in the `plain` theme.
- Search across versions: each version keeps its own index.
- `lsdocs serve` with versions.

## Anti-goals

- A build of one version that deletes or changes another version's
  files.
- A link in the output that only works at the site root. Every link
  stays relative, so a build placed in any folder works.
- A picker that shows dead entries, or that appears with nothing in it.
- Tying the build flag to languages before #51 is designed.

## Constraints and how things work today

- **Output links are already relative** (`site_url`, `relative_path` and
  `page.root` in render-html), so a build in `<output_dir>/2.1/` needs no
  change to the renderer's linking.
- **`[project] version` exists** in `lsdocs.toml` and reaches every
  plugin in `initialize` (`project.version`); templates do not see it
  yet.
- **The output manifest** (`.lsdocs-cache/outputs.json`) records the
  files the last build wrote and the output directory they were for; a
  build only deletes files the previous build of the same directory
  wrote. A version build's output directory is `<output_dir>/<VERSION>`,
  so building 2.1 and then 2.2 from one checkout does not prune 2.1.
  Alias folders and `versions.json` are written by the CLI outside the
  manifest's directory.
- **Alias folders are generated, never authored** (*call made in writing
  this up*). Writing an alias replaces whatever is at
  `<output_dir>/<alias>/`: a symlink (mike's default) is removed, not
  followed, and a folder (mike's `copy` type, or lsdocs' earlier
  redirects) is deleted and rewritten whole. A name that is both an
  alias and a version in `versions.json`, or an alias path that is a
  version's folder, is an error.
- **The CLI** has `#[command(version)]`, so `lsdocs --version` prints
  lsdocs' version; `version` as a `build` subcommand does not clash
  with it. `build` takes no positional arguments, so `version` cannot be
  mistaken for a path.
- **Header markup**: `.lsd-header-tools` in
  `themes/default/templates/partials/header.html` holds `<lsd-search>`
  and `<lsd-palette>`; the new controls go between them.
- **The theme already has `edit_url`**, a URL template for the
  edit-this-page link. `repo_url` sits next to it; deriving one from the
  other is left out.

## ReadTheDocs

Checked against RTD's documentation sources (`docs/user/addons.rst`,
`flyout-menu.rst`, `intro/mkdocs.rst`,
`reference/environment-variables.rst` in readthedocs/readthedocs.org):

- A page opts into Addons' data with
  `<meta name="readthedocs-addons-api-version" content="1">`; the theme
  adds it to every page (it does nothing off RTD).
- Addons dispatch `readthedocs-addons-data-ready` on `document`;
  `event.detail.data()` gives `versions.current.slug` and
  `versions.active[]` (each with `slug` and `urls.documentation`), and
  `projects.translations` (for a language picker later).
- RTD's flyout is configured in the project's dashboard (Settings,
  Addons); a theme can only set its default position, through a
  `<readthedocs-flyout position="...">` element. RTD documents no way
  for a theme to turn it off, so the hosted docs tell RTD users to
  disable the flyout in the dashboard once the theme's picker shows
  RTD's versions. Whether the theme also hides the element with CSS is
  the builder's call (undocumented by RTD).
- Builds on RTD write to `$READTHEDOCS_OUTPUT/html/` (custom
  `build.commands`); `READTHEDOCS_VERSION` is the version's slug and
  `READTHEDOCS_CANONICAL_URL` the canonical base URL of the version
  being built. The hosted docs give a `.readthedocs.yaml` example.
- RTD starts each build from an empty output folder, so lsdocs' own
  versions inside an RTD project need the earlier ones fetched first
  (for example by cloning their branch in the build commands), as in
  any CI.

## Layout, now and with languages

```
<output_dir>/
  versions.json
  index.html          redirect to the default version (--default)
  2.1/ ...            a version build
  2.0/ ...
  latest/ ...         redirects into 2.1 (--alias latest)
```

With translations (#51, later), the language folder goes outside, as on
ReadTheDocs: `<root>/en/2.1/`, `<root>/fr/2.0/`. A version build then
runs with `output_dir` set to `<root>/<lang>`; each language has its own
`versions.json`, so a translation that lags behind lists only the
versions it has. The version subcommand needs no knowledge of
languages. A later `lsdocs build lang LANG` could sit next to
`build version`. Making the order of the two folders configurable is a
possible later option.

## Approaches considered

- **A. A build subcommand that adds one build to a versioned folder**
  (chosen). Small, no git, host-agnostic; works on ReadTheDocs and in
  any CI. Removing versions or moving aliases without a build is manual
  for now. It is the foundation for B.
- **B. A deploy command that commits to a branch, like mike.** The most
  convenient, but brings git (commits, pushes, credentials, conflicts)
  into lsdocs. Deferred; it would reuse A.
- **C. One run that builds many versions from tags or folders.** Each
  tag may need different config and plugin versions; mike avoids this
  too. Dropped.
- **A flag on `build` (`--deploy-version`)** instead of a subcommand was
  the first form of A; the user preferred `build version VERSION`.

## Later

- **Git, in a mike-like command.** A command that manages a branch
  (deploy, delete, set the default, move aliases, commit and push) is
  the natural next step on top of `build version`, and the place where
  lsdocs starts to involve git. It should be designed together with an
  **opt-in plugin that tracks document authorship from git history**
  (authors and last-changed dates per page), which also needs git, so
  both share one approach to reading repositories (a library such as
  `gix`, or the `git` executable) rather than each picking its own.
- A language picker, once #51 decides the build shape.
- A configurable folder order (version outside language).

## Left to the builder

- How clap expresses `build` with an optional subcommand and options
  accepted on both sides of it.
- The redirect page's exact markup (a `meta refresh` plus a link and a
  `rel=canonical`, as mike's redirect template does).
- How templates get the version and canonical data (for example
  `site.version` and a `page.canonical`), and the picker's component
  name and markup, following the theme's existing `lsd-` components.
- Host-to-icon matching for `repo_url`.
