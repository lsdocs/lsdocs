# Icons and Custom Admonitions Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The role `ii` and one stylesheet of the icons a site uses, admonitions defined and changed in extras' settings, and admonitions that fold.

**Architecture:** A crate `lsdocs-icons` in lsdocs-extras looks icons up in the redist-icons packs. extras' document hooks turn roles into `custom:icon` nodes and record icons and kinds in collections; a project hook makes one hashed stylesheet of them, which render-html links. `collapsible` is a field of the core `admonition` node, set by every directive that makes one.

**Tech Stack:** Rust (lsdocs-doctree, lsdocs-plugin-sdk), the four redist-icons crates from crates.io, minijinja, CSS masks and `<details>`, insta snapshots.

**Spec:** docs/superpowers/specs/2026-12-31-icons-admonitions-design.md

## Global Constraints

- Icon names: `material/<slug>`, `octicons/<slug>`, `fontawesome/<solid|regular|brands>/<slug>`, `simple/<slug>`; a value that ends in `.svg` (any case) is a file, relative to the directory of `lsdocs.toml`.
- A CSS variable is `--lsd-ii-` and the name with each character but letters, digits and `-` as `-`; a file's is `--lsd-ii-file-<stem>-<8 hex digits of a hash of its path>`.
- The stylesheet is `_assets/icons.<8 hex digits of a hash of its contents>.css`; none without icons and kinds.
- `:collapsible:` is open for `open` (trimmed, any case); closed for anything else, no value included.
- Settings `[admonitions.<name>]`: `title`, `icon`, `color`, `override = false`. Names match `[a-z0-9_-]+`.
- An unknown icon is a warning, never an error; a bad color, name or a taken name is an error at startup.
- `cargo deny`: exceptions by crate for `CC-BY-4.0`, `OFL-1.1` and `CC0-1.0`, never in the general list.
- No migration guides; docs never mention what was before.
- ASCII comments and docs, LF, no `unwrap`/`expect`/`panic` outside tests, Conventional Commits ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`.
- Tasks run through `mise exec -- nur ...`; `nur ci` passes before each pull request. The user merges. One tier of pull requests is open at a time; each starts with `nur bump` of what the tier before changed.

## Review Focus

- An icon in a heading that has a label: the page title, the navigation, the table of contents, the search index and a `ref` to the label show no icon name. (Tasks 7, 11)
- An SVG with `#`, `%`, quotes, line breaks, an XML declaration or no `viewBox`: valid CSS, and the right shape. (Task 8)
- An SVG file that changes, or is deleted, between builds and under `lsdocs serve`: what uses it is rebuilt, or warns. (Tasks 7, 11)
- A site that sets `[admonitions.note]` with `override` in a Markdown-only project, a reStructuredText-only one and both: the same look, and no clash at startup. (Tasks 9, 11)
- A folded admonition with a heading's target, a search hit or a footnote in it: the link opens it. (Task 10)

## Order

| Tier | Pull requests | Tasks |
|---|---|---|
| 1 | lsdocs-doctree; redist-icons | 1, 2 |
| 2 | lsdocs-protocol | 3 |
| 3 | lsdocs-plugin-sdk | 4 |
| 4 | lsdocs-rst; lsdocs-markdown | 5 |
| 5 | lsdocs-sphinx-addons; lsdocs-apidoc; lsdocs-extras | 6; 7, 8, 9 |
| 6 | lsdocs-render-html | 10 |
| 7 | lsdocs, then lsdocs.github.io | 11, 12 |

Before a repository is worked on, its clone is on the current `main` (several were behind when this was written). `nur bump` past Task 3 changes the protocol's version in the `executable.rs` tests that name it.

A fresh reviewer reads each tier before its pull requests are opened. While a tier is being built, later repositories are tried with `nur link`, undone before the pull request.

---

### Task 1: `collapsible` (lsdocs-doctree)

**Files:** Modify `crates/doctree/src/lib.rs`.

**Interfaces:** Produces `Admonition.collapsible: Option<Collapsible>` and

```rust
#[serde(rename_all = "snake_case")]
pub enum Collapsible { Open, Closed }
impl Collapsible {
    /// What the option `:collapsible:` says: open for `open`, closed for
    /// any other value and for none.
    pub fn from_option(value: Option<&str>) -> Self;
}
```

- [ ] **Step 1: Failing tests** `collapsible_is_optional_on_the_wire`: a node without it has no such key and reads back; one with it is `"collapsible": "open"`. `from_option_reads_open`: `Some(" Open ")` is open; `None`, `Some("")`, `Some("closed")`, `Some("yes")` are closed.
- [ ] **Step 2:** Run `nur test`. Expected: does not compile.
- [ ] **Step 3:** Implement, with the `schema` derives `ImageAlign` has, and `skip_serializing_if`.
- [ ] **Step 4:** `nur ci` passes. Commit `feat: admonitions that fold`.

### Task 2: Font Awesome's credit (redist-icons)

**Files:** Modify `crates/fontawesome/main.ts`; regenerate `crates/fontawesome/src/icons`.

- [ ] **Step 1: Failing test** in `crates/fontawesome/tests/test_fontawesome.py`, `test_credit`: `get_icon("solid/star").svg` has `Font Awesome Free` and `https://fontawesome.com/license/free` in a comment.
- [ ] **Step 2:** The generator puts the comment of the package's own SVG files (`svgs/<family>/<slug>.svg`) after the opening `<svg ...>` of each icon. `nur gen fontawesome`.
- [ ] **Step 3:** `nur ci` passes. Commit `fix(fontawesome): the credit its license asks for`. A pull request of its own adds `nur post-release <pack>`; with both merged, `nur post-release fontawesome` in a third makes `7.3.2-post.1`, which its merge publishes. Task 7 depends on that version (`fontawesome-free-pack = "7.3.2-post.1"`, which matches later ones too).

### Task 3: The wire (lsdocs-protocol)

**Files:** Modify `crates/protocol/src/lib.rs` (`PROTOCOL_VERSION`), `spec/wire.md`, `AGENTS.md`; regenerate `schema/`, `fixtures/`.

- [ ] **Step 1:** `nur bump lsdocs-doctree`; a fixture's admonition gets `collapsible: closed`; `nur gen`, and read the diff: only the new field and definition.
- [ ] **Step 2:** `PROTOCOL_VERSION` is `0.10.2`. The version notes say what it adds, and that a plugin of an earlier version that rewrites a document drops the field.
- [ ] **Step 3:** In `spec/wire.md` the worked example of inline icons is made to match this plan (the role `ii`, the collections `icons` and `admonition-kinds`, the hashed file).
- [ ] **Step 4:** `nur ci` passes. Commit `feat: collapsible admonitions, protocol 0.10.2`.

### Task 4: Hooks from settings (lsdocs-plugin-sdk, closes #47)

**Files:** Modify `crates/plugin-sdk/src/lib.rs`, `src/hooks.rs`; the bindings' type stubs (`bindings/node/index.d.ts`, `bindings/python/python/lsdocs_plugin/__init__.py`) and Lua's; `tests/cli.rs` (the version).

**Interfaces:** Produces

```rust
impl Plugin {
    /// Adds a hook declared from the session's setup, so that it may depend
    /// on the settings; `None` leaves it out of the session.
    pub fn hook_with<S, H: Handler<S>>(
        self,
        id: &str,
        declare: impl Fn(&Setup) -> Option<Hook<S>> + Send + Sync + 'static,
        handler: H,
    ) -> Self;
    pub fn hook_decls(&self, setup: &Setup) -> Vec<HookDecl>;
}
```

- [ ] **Step 1: Failing tests** `hooks_follow_the_settings`: a plugin whose hook reads one directive per setting declares them in `capabilities_for`, and runs through `testing`; `a_hook_can_be_left_out`: with `None` it is not declared, and `hook_document` with its id is an error; `setup_checks_hooks_from_settings`: a malformed name, a second hook with the id, and a declaration whose id is not `id` each fail `setup`.
- [ ] **Step 2:** `DeclFn` takes `&Setup` and gives `Option<HookDecl>`. `Plugin::setup` loads the settings before it checks declarations. `find_hook` needs the declaration of the session: the `Context` keeps the setup it was made from.
- [ ] **Step 3:** `nur bump` for the doctree and the protocol; the bindings know `collapsible`. `nur ci`, `nur test ports`.
- [ ] **Step 4:** Commit `feat: hooks declared from a plugin's settings` and `feat: collapsible admonitions` apart.

### Task 5: The parsers (lsdocs-rst, lsdocs-markdown)

**Files:** Modify `lsdocs-rst/crates/rst/src/parser/directives/standard.rs`, `src/settings.rs`, `lsdocs-rst/crates/parser-rst/src/{lib,convert,descriptions,tests}.rs`; `lsdocs-markdown/crates/parser-myst/src/{lib,convert}.rs`, `src/plugins/directive.rs`, `lsdocs-markdown/crates/parser-markdown/src/pulldown_cmark.rs` (it makes an `Admonition` with every field named).

**Interfaces:** Produces, in both parsers, built-in directives `attention`, `caution`, `danger`, `error`, `hint`, `important`, `note`, `tip`, `warning` (content) and `admonition` (a title, required), each with the options `class`, `name`, `collapsible`; `kind` is the directive's name, for `admonition` the first class written, else `admonition`.

- [ ] **Step 1: Failing tests, reStructuredText:** `collapsible_admonitions` (each value of the constraint; `note` and `admonition`), `an_admonitions_class_is_its_kind` (`:class: tip extra` is `tip`; without a class `admonition`, also for a title like `Tip`), `docutils_has_no_collapsible` (the `rst` crate alone, by default, still says `unknown option: "collapsible"`).
- [ ] **Step 2:** The `rst` crate gets a setting, off by default, that adds the option to its admonitions; parser-rst turns it on, and `builtins()` declares and describes the option.
- [ ] **Step 3: Failing tests, Markdown:** `admonition_directives` (each name, backtick and colon fences, content parsed with the page's link references), `admonition_needs_a_title` (a warning, as for a declared directive), the two above, `an_overridden_admonition_stays_a_directive` (a `note` in the request's `syntax` gives a `directive` node), `alerts_are_as_before`.
- [ ] **Step 4:** parser-myst reads them as declared directives of its own, unless the request's syntax has the name, and converts them where it converts `directive` nodes. `name` becomes a label, as in reStructuredText. `builtins()` lists them with descriptions.
- [ ] **Step 5:** `nur ci` in each. Commits `feat: admonitions fold, and take their kind from their class` and `feat: admonition directives`.

### Task 6: Admonitions of other plugins (lsdocs-sphinx-addons, lsdocs-apidoc)

> From Task 5: `{note}` in Markdown is an `admonition` node, no longer a `directive`. lsdocs-apidoc's test `language_adjusts_code_directives` uses `{note} sample` as a directive that is not code: take another name there. Its `restore_verbatim` (`render.rs`) must restore an admonition's `title` too (a doc comment's link inside it), as it does `ObjectTarget.display`; with a test.

**Files:** Modify `lsdocs-sphinx-addons/crates/sphinx-addons/src/{lib,directives,roles,tests}.rs`; `lsdocs-apidoc/crates/apidoc-plugin/src/render.rs` and its tests.

- [ ] **Step 1: Failing tests, sphinx-addons:** `collapsible_on_its_admonitions`: `versionadded`, `versionchanged`, `deprecated`, `versionremoved`, `seealso`, `todo`, in both markups; the option is not in the text. `kinds_titles_are_the_renderers`: `seealso`, `todo` and the entries of `todolist` have no `title`; `versionadded` keeps "Added in version 1.0". A folded todo is folded in the list too.
- [ ] **Step 2:** Implement: the options `class`, `name`, `collapsible` on the version directives and `seealso`, `collapsible` on `todo`.
- [ ] **Step 3: Failing test, apidoc:** `an_admonition_named_as_its_kind_has_no_title`: a doc comment's `Note` section and a deprecation have no `title`; `Notes` and `Warnings` keep theirs.
- [ ] **Step 4:** Implement, `nur ci` in each. Commits `feat: collapsible admonitions` and `feat: leave the titles of admonitions to the renderer`.

### Task 7: `lsdocs-icons` and the role (lsdocs-extras, #8)

**Files:** Create `crates/icons/{Cargo.toml,README.md,src/lib.rs}`, `crates/extras/src/icons.rs`; modify `crates/extras/src/{lib,tests}.rs`, `Cargo.toml`, `.config/deny.toml`, `scripts/org.nuon`. lsdocs-render-html comes to depend on this repository: its place in the order of `lsdocs-org/docs/releasing.md` ("The first release") moves after lsdocs-extras, in a pull request of its own to lsdocs-org.

**Interfaces:** Produces

```rust
// lsdocs-icons; features `material`, `octicons`, `fontawesome`, `simple`, all default
pub struct Pack { pub name: &'static str, pub license: &'static str, pub url: &'static str }
pub struct Found {
    pub svg: &'static str,
    pub ratio: f64,
    pub title: String,
    pub pack: &'static Pack,
    /// The icon's own license, if it has one.
    pub license: Option<&'static str>,
}
pub fn find(name: &str) -> Option<Found>;
/// Whether `name` starts with a pack's name and a slash.
pub fn is_pack_name(name: &str) -> bool;
/// Width over height, from `viewBox`, else `width` and `height`, else 1;
/// `None` for text that is no SVG.
pub fn ratio(svg: &str) -> Option<f64>;
```

The node `custom:icon` has the attributes `name`, `variable`, `ratio` (a number) and `title` (if given), and no children. An entry of the collection `icons` is `{name, variable, svg, ratio, pack?, license?}`.

- [ ] **Step 1: Failing tests, `lsdocs-icons`:** `finds_an_icon_of_each_pack` (`material/library`, `octicons/git-branch-16`, `fontawesome/solid/star`, `simple/github`), `unknown_names` (no pack, an unknown one, an unknown slug, `fontawesome/star`), `font_awesome_is_credited` (the SVG has the credit), `ratios` (640 by 512; no `viewBox`; `viewBox` with commas; not an SVG), `titles` (`simple/github` is `GitHub`; `material/account-box` is `Account box`), `own_licenses` (`simple/sass`), `a_pack_can_be_left_out` (built with `material` alone, `simple/github` is unknown).
- [ ] **Step 2:** Implement. The crate's README has the packs, licenses and where to look icons up.
- [ ] **Step 3: Failing tests, extras,** each through both parsers: `icon_role`; `icon_role_with_a_title` (``ii`written in Rust <fontawesome/brands/rust>` ``); `icon_files` (relative to the project's root, the dependency recorded; missing; no SVG); `unknown_icons_warn` (code `unknown-icon`, the role's span, its text kept); `names_never_share_a_variable` (`a/logo.svg` and `b/logo.svg`); `icons_leave_no_text` (in a heading: `plain_text` of it, and the `display` of its label's `object_target`, are without the name).
- [ ] **Step 4:** The hook `expand` (`draft`, 600: after apidoc has placed doc comments, before sphinx-addons collects titles) also reads the role `ii`, writes `custom:icon` and the collection `icons`, and calls `depends_on` for files, missing ones too.
- [ ] **Step 5:** `nur ci`, `nur deny`. Commits `feat: lsdocs-icons, the icons of redist-icons by name` and `feat: inline icons`.

### Task 8: The stylesheet (lsdocs-extras)

**Files:** Modify `crates/extras/src/{icons,lib,tests}.rs`.

**Interfaces:** Consumes the collection `icons`. Produces `html-assets` entries `{path, kind: "css"}` and `files` entries, with a local type of the shape render-html reads.

- [ ] **Step 1: Failing tests** `one_stylesheet` (an icon on two pages is in it once; entries in the order of their variables; the same bytes from pages in another order), `no_icons_no_file`, `svg_in_css` (every character of the Review Focus line; the decoded URL is the SVG), `stylesheet_names_licenses` (each pack once; `simple/sass` with its own), `the_name_follows_the_content`.
- [ ] **Step 2:** A project hook `stylesheet`, stage `layout`, reads `icons`, writes the file through the stash, `files` and `html-assets`.
- [ ] **Step 3:** `nur ci`. Commit `feat: one stylesheet of the icons a site uses`.

### Task 9: Custom admonitions (lsdocs-extras, closes #9)

> From Task 5: the kind that `:class:` gives is written as docutils writes classes, in both parsers: `reading_list` is `reading-list`. A setting `[admonitions.reading_list]` must be found for it too.

**Files:** Create `crates/extras/src/admonitions.rs`; modify `src/{lib,tests}.rs`.

**Interfaces:** Consumes `Plugin::hook_with`, `Collapsible::from_option`. Produces the settings of the constraint, and the collection `admonition-kinds`: `{kind, title?, variable?, color?}`, an entry per page and kind on it.

- [ ] **Step 1: Failing tests, settings:** `a_new_kind_is_a_directive` (title from its argument, else the setting, else the name's words: `reading-list` is `Reading list`; the options `class`, `name`, `collapsible`; an empty table is enough), `a_taken_name_is_an_error` (every built-in of Task 5 and `seealso`, `todo`, `versionadded`, `versionchanged`, `deprecated`, `versionremoved`; the message is "admonition `note` exists already; set `override = true` to change it"), `override_defines_no_directive`, `bad_settings` (a name with a capital, `color = "blurple"`, `color = "#12345"`, an unknown key), `an_unknown_icon_in_the_settings` (one warning that names the file and the key, not one per page).
- [ ] **Step 2: Failing tests, kinds:** `override_reaches_every_admonition` (a directive, an alert, sphinx-addons' `seealso`; a title the author wrote stays), `kinds_in_the_stylesheet` (`--lsd-kind` and `--lsd-kind-icon` of the kinds that pages use, and only of those).
- [ ] **Step 3:** The loader checks the settings and adds the icons' files to those the host watches. `defines` has a directive for each kind without `override`. `expand` reads those directives (`hook_with`). A document hook `admonitions`, stage `layout`, left out without settings, sets titles and writes `admonition-kinds` and `icons`; `stylesheet` reads both. Colors: hex of 3, 4, 6 or 8 digits, `rgb()` and `rgba()`, and CSS's color names.
- [ ] **Step 4:** `nur ci`. Commit `feat: admonitions of a site's own`.

### Task 10: HTML (lsdocs-render-html, closes #13)

**Files:** Modify `crates/render-html/src/{body,lib,theme}.rs`, `Cargo.toml`, `.config/deny.toml`, `themes/default/{theme.toml,assets/content.css,assets/theme.css,templates/base.html,templates/partials/icons.html,templates/partials/footer.html}`, `themes/plain/{assets/plain.css,templates/base.html}`, `tests/site.rs`.

**Interfaces:** Consumes `custom:icon`, `collapsible`, `lsdocs_icons::{find, is_pack_name}`. Produces the template function `pack_icon(name)`, and the marker `<!--lsd-plugin-css-->`: stylesheets of `html-assets` go there, or before `</head>` in a theme without it.

- [ ] **Step 1: Failing tests, body:** `icons_in_text` (the design's two forms, exactly; `--lsd-ii-ratio`), `folding_admonitions` (`<details class="lsd-admonition" data-kind="note" open>` with a `<summary class="lsd-admonition-title">`, closed without `open`; without the field as today), `default_titles` (`seealso` is "See also").
- [ ] **Step 2: Failing tests, themes:** `social_icons` (`simple/mastodon` draws the pack's mark and is named "Mastodon"; `title` wins; the generic names, paths and URLs as today; `simple/nope` is an error that names `social`), `pack_icon_in_templates` (an unknown name is an error with the name), `extra_css_is_last` (after a plugin's stylesheet, in both themes).
- [ ] **Step 3:** Implement. The four brand marks come from `simple/`. `check_default_theme` takes the optional `title`.
- [ ] **Step 4: Styles.** `.lsd-ii`: a mask, `1em` high, `calc(1em * var(--lsd-ii-ratio))` wide, `currentColor`, `CanvasText` in forced colors. `summary`: no marker of the browser, a chevron at its end that turns, a focus ring; no motion if reduced. Printed, `::details-content` of all is shown. In `plain.css` the kinds set `--lsd-kind`, and the edge reads it.
- [ ] **Step 5: In a browser,** with a site of every pack, a file, both kinds of folding and `[admonitions]`: light, dark, forced colors; the two themes; 375 and 1400 px; Space and Enter on a summary; a link to a heading in a closed one opens it; print preview.
- [ ] **Step 6:** Snapshots; `nur gen theme`, `nur ci`, `nur deny`. Commits `feat: icons in pages`, `feat: admonitions that fold`, `feat(default): brand icons by name`.

### Task 11: End to end (lsdocs)

> From Tasks 7 to 9: a heading that starts with an icon leaves a space at the start of the page's title, the navigation and the links to it: trim where titles are made. End to end, run an override over what sphinx-addons and apidoc write (`seealso`, `versionadded`, a note in a doc comment). Trial project: `scratchpad/icons-trial`; a host with tier 5 patched in: `scratchpad/host-trial`.

> Ruling: the space stays. It is made in ten places of seven repositories, and browsers do not show it: lsdocs-doctree#31 has it.

**Files:** Modify `Cargo.lock`, `Cargo.toml` and `.config/deny.toml`; create `crates/cli/tests/icons.rs`.

- [x] **Step 1:** `nur bump` for each repository of tiers 1 to 6, in one commit: the parsers and plugins from before the new field do not compile with it. `Cargo.lock` changes only those and the new icon crates.
- [x] **Step 2: Tests** `icons_reach_the_page` (a paragraph, a labelled heading, a doc comment; both markups; the stylesheet is linked and has each once; no icon name in the title, the navigation, the table of contents, `search.json` or a `ref` to the label), `a_changed_svg_is_rebuilt` (a second build with the cache has the new shape and file name; a deleted file warns), `custom_admonitions` (the settings of the design; Markdown only, reStructuredText only, both), `a_taken_admonition_fails_the_build`, `icons_out_of_process` (the same bytes as in process).
- [x] **Step 3:** The size of the release build before and after, for the pull request. `nur snapshots`, `nur ci`.
- [x] **Step 4:** Serve a site of all of it over Wi-Fi for the user to look at. Commit `feat: icons and custom admonitions`. The design and this plan are in the same pull request.

### Task 12: Docs (lsdocs.github.io), and what is left

- [x] **Step 1:** The design's section "Docs", page by page. The licenses: which packs need credit, that the stylesheet and Font Awesome's icons carry it, and that some brands' marks have terms of their own that a site must check. `:collapsible:`: what no value means here, and in Sphinx.
- [x] **Step 2:** `nur docs` builds without a warning with Task 11's binary. Commit `docs: icons and custom admonitions`.
- [x] **Step 3:** Issues: markup in an admonition's title (lsdocs-doctree); completing icon names in editors (lsdocs-extras; the packs would need to list their names). Tick what this closes in lsdocs-render-html#16.
