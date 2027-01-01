# Sass for the Built-in Themes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The stylesheets of the themes `default` and `plain` are made from small Sass files, and look the same as before.

**Architecture:** `sasso` (npm, pinned beside TypeScript) compiles `themes/<theme>/styles/*.scss` to the committed `themes/<theme>/assets/*.css`, through `nur gen theme`. `nur test theme` fails when the committed CSS is stale. First the files as they are, then the split.

**Tech Stack:** sasso 0.23.4, nushell (`nurfile`), Rust (`build.rs`), Chrome's DevTools protocol for the comparison.

**Spec:** `docs/superpowers/specs/2026-12-31-theme-sass-design.md` (lsdocs)

## Global Constraints

- Only in lsdocs-render-html's themes. No Sass in the plugin or in lsdocs, no new setting, no new dependency of a crate. Building needs no Node.js.
- `content.css`, `theme.css`, `plain.css`, the `lsd-` classes, the `--lsd-` properties and the cascade layers keep their names and order.
- Standard Sass only, so that Dart Sass compiles the sources too: `@use`, never `@import`; no `if()` function.
- sasso's command line, not its JavaScript API (which does not find partials on Windows).
- Committed CSS: expanded style, no source map, LF. Sass writes escapes as characters, so a file that has some begins with `@charset "UTF-8"`.
- What a site, a setting or the color scheme changes is a `--lsd-` property. Sass variables are for what is fixed.

## Review Focus

- The two rules nested in a list of selectors of unequal specificity, `.lsd-tier-bar, .lsd-tier > .lsd-tier-bar, .lsd-toc-sidebar > .lsd-tier-bar` (theme.css, `& :is(a, span)` and `& :is(...):hover`): Sass gives them less specificity. The colors of the menu's bar on a phone stay, hovered too.
- A checkout on Windows: `nur test theme` passes, though paths and line ends differ.
- An override `assets/theme.css` of a site still replaces the whole file.
- A directory in `themes/` without `theme.toml` is no theme, and the error that lists the themes does not name it.
- Print and forced colors: icons are drawn, without thin lines beside them.

---

### Task 1: Compare pages before and after (a scratch tool)

**Files:** Create `compare.mjs` in the scratchpad; it is not committed. Model: `print2.mjs` there.

**Interfaces:** Produces `node compare.mjs <dir of old site> <dir of new site>`: prints each difference and exits with 1, or prints `same: <n> elements` and exits with 0.

- [x] **Step 1:** For each page, theme, scheme (light, dark), width (375, 900, 1400), and for the media `screen`, `print` and forced colors: the computed style of every element, its `::before`, `::after` and `::marker`, with menus closed and, at 375, open at each tier. It finishes in about a minute: one Chrome, a page for each theme at a time.
- [x] **Step 2:** Hovered rules are not in computed styles. For both stylesheets, list each style rule from the CSSOM as (layer, conditions, selector with `&` resolved to `:is(parent)`, specificity, declarations); compare specificity and order of rules that set the same property.
- [x] **Step 3:** Prove that it sees a change: remove `.lsd-tier-bar`'s `:is(a, span)` color in a copy. Expected: exit 1, naming that element. The same site twice: exit 0.
- [x] **Step 4:** Build the "before" sites with lsdocs-render-html at `main`: the pages of `icons-trial`, `kinds.md`, and the lsdocs documentation, in both themes.

### Task 2: The tool and the three files (pull request 1)

**Files:**
- Modify: `crates/render-html/themes/default/src/package.json`, `package-lock.json`, `nurfile`, `AGENTS.md`
- Create: `themes/default/styles/content.scss`, `themes/default/styles/theme.scss`, `themes/plain/styles/plain.scss`
- Generated: `themes/default/assets/{content,theme}.css`, `themes/plain/assets/plain.css`

**Interfaces:** Produces in `nurfile`: `def theme-styles [themes: string, out: string]: nothing -> nothing`, which compiles each `<themes>/<theme>/styles/<name>.scss` (not `_*.scss`) to `<out>/<theme>/<name>.css`.

- [x] **Step 1:** Add `"sasso": "0.23.4"` to `devDependencies`, and install with `npm install --ignore-scripts`. Expected: the lock file adds `sasso` and its optional `sasso-native-*` packages, nothing else.
- [x] **Step 2: The failing check.** In `nur test theme`, compile into `target/theme-check/styles` and compare each file with the committed one; error `<path> is stale: run \`nur gen theme\``. Run it with the sources copied as they are and one color changed. Expected: FAIL, naming the file.
- [x] **Step 3:** `git mv` the three files to `styles/*.scss`. Turn comments into `//`, but for the first one of each file, which becomes `/* <name>.css of lsdocs' theme <theme>. Made from styles/ by nur gen theme: do not edit. */`.
- [x] **Step 4:** Keep the specificity of the two rules of the Review Focus: take them out of their parent, as `:is(.lsd-tier-bar, .lsd-tier > .lsd-tier-bar, .lsd-toc-sidebar > .lsd-tier-bar) :is(a, span)` and the same with `:is(.lsd-tier-open, .lsd-tier-back):hover`.
- [x] **Step 5:** `theme-styles` runs `node src/node_modules/sasso/cli.mjs --style=expanded --no-source-map --no-error-css <in>:<out> ...`; `nur gen theme` calls it with `out` at the themes' `assets/`. Run `nur gen theme`, then `nur test theme`. Expected: PASS.
- [x] **Step 6:** Dart Sass (in the scratchpad) compiles the same sources; the results differ only in spaces around `/`.
- [x] **Step 7:** Build the "after" sites with the same pages; run `compare.mjs`. Expected: `same`.
- [x] **Step 8:** AGENTS.md: what `styles/` is, that `assets/*.css` is generated, which values are Sass variables. `INSTA_UPDATE=always cargo test --test site`; only hashes change. `nur ci`, `nur deny`, `nur msrv`.
- [x] **Step 9:** Commit `build(themes): stylesheets from Sass`. A fresh reviewer, then the pull request.

> Built: `theme-compile-styles` compiles into a fresh directory, and `nur gen theme` copies from there, since sasso deletes its output file after an error. `nur test theme` compares the whole sets, so it finds CSS without a source. sasso runs with `SASSO_ENGINE=wasm`: else it takes a native one where there is one. The rules for the styles are in THEMES.md.

### Task 3: Parts, and what the themes share (pull request 2)

**Files:**
- Modify: `crates/render-html/build.rs`, `crates/render-html/src/theme.rs` (test), the three `.scss` files
- Create: `themes/shared/styles/_icons.scss`, `themes/shared/styles/_mask.scss`, `themes/default/styles/_breakpoints.scss`, and one partial for each topic in `themes/default/styles/content/` and `themes/default/styles/theme/`

**Interfaces:**
- `_breakpoints.scss`: `$menu: 76.25em`, `$toc: 60em`; mixins `below($width)` (`@media (width < $width)`) and `from($width)` (`@media (width >= $width)`), and `screen-below($width)` with `screen and`.
- `_icons.scss`: `$shapes` (name to data URI: note, info, tip, check, question, warning, cross, list); mixin `shapes($prefix)`, which writes `--<prefix>-<name>`; mixin `kinds($prefix)`, which writes `--lsd-kind-icon` for each `[data-kind]`.
- `_mask.scss`: mixin `mask($image)`, which draws an image in the color of the background and prints it; mixin `print-edge`, which keeps Chrome's thin lines away.

- [x] **Step 1: Failing test** in `theme.rs`, `built_in_names_are_themes`: `built_in_names() == ["default", "plain"]` with `themes/shared/` there. Expected: FAIL, it has `shared`.
- [x] **Step 2:** `build.rs` skips a directory without `theme.toml`. Expected: PASS.
- [x] **Step 3:** Split `content.scss` by its section comments: base, prose, code, tables, figures, icons, admonitions, tabs, buttons, api, toc, notes (footnotes, backlinks), sphinx. Split `theme.scss`: header, versions, search, nav, toc, page (edit link, pager, footer), menu, print. The two files stay as lists of `@use` within their `@layer`, through `meta.load-css` if `@use` cannot be in a layer. The order of the output stays.
- [x] **Step 4:** Replace the repeated breakpoints with the mixins, and both themes' shapes, kinds and masks with the shared ones. `the_built_in_themes_give_a_kind_the_same_icon` still passes.
- [x] **Step 5:** `nur gen theme`. Expected: the diff of `assets/*.css` has only moved or repeated rules. Read all of it.
- [x] **Step 6:** `compare.mjs`, "before" being Task 2's sites. Expected: `same`. Look at both themes in the browser, at a phone's width too.
- [x] **Step 7:** Snapshots, AGENTS.md, `nur ci`. Commit `refactor(themes): styles in parts, shared between the themes`. A fresh reviewer, a demo over Wi-Fi, the pull request.

> Built: parts are loaded with `meta.load-css`, by load paths (the theme's `styles/` and `themes/`), since on Windows sasso does not find them by their path from the file it compiles. `_hidden.scss` has the text for screen readers, which was there three times. `build.rs` skips `shared/` by name, and a theme without `theme.toml` is an error. The CSS differs in the grouping of the rules for icons; the pages do not.

### Task 4: lsdocs and its documentation (pull requests 3 and 4)

- [x] **Step 1 (lsdocs):** The revision of lsdocs-render-html in `Cargo.lock`, and nothing else there; snapshots; `nur ci`. The design and this plan are in the same pull request.
- [ ] **Step 2 (lsdocs.github.io, after the merge):** `guide/themes.md`, "Browser support": without "CSS nesting". It says that a theme's CSS can come from any tool, as lsdocs takes the files in `assets/` as they are. `nur ci`.
- [ ] **Step 3:** An issue for sasso's JavaScript API on Windows, in its repository, only if the user wants to report it.
