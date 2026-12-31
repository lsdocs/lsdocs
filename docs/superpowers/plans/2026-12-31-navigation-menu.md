# Navigation Menu Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A full-height menu of sliding tiers in the `default` theme, with toctree captions as groups in the navigation and the page's contents as a tier.

**Architecture:** `nav_children` entries may be groups; sphinx-addons writes them and transform-nav turns them into items without a `source`, which themes already show. The theme's templates write one hidden checkbox per tier, the CSS makes tiers of the lists below 76.25em and leaves them plain lists above, and a small script adds what CSS cannot do.

**Tech Stack:** Rust (lsdocs-plugin-sdk), minijinja templates, CSS (`:has()`, nesting), TypeScript compiled to `assets/js`, insta snapshots.

**Spec:** docs/superpowers/specs/2026-12-31-navigation-menu-design.md

## Global Constraints

- The menu is what the header's button opens: below 76.25em. "Phone" is below 60em.
- Everything but closing on a link, Escape and following the reader works without JavaScript.
- The page's contents are in the HTML once, with either setting.
- Settings `toc_integrate = false` and `toc_title_is_page_title = false`.
- Buttons of rows: at least 44 by 44 CSS pixels.
- Above 76.25em the sidebar looks as it does today when `toc_integrate` is off, but for the captions.
- No migration guides; docs never mention what was before.
- ASCII comments and docs, LF, no `unwrap`/`expect`/`panic` outside tests, Conventional Commits ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`.
- Tasks run through `mise exec -- nur ...`; `nur ci` passes before each pull request. The user merges.

## Review Focus

- A page with contents that is in no navigation (`nav_exclude`, `genindex`, a page no toctree names): its contents can still be reached from the menu. (Task 4)
- A window made narrower or wider, or a tablet turned, while the contents' tier is open: neither the page list nor the contents may be blank. (Task 5)
- Titles with `<`, `&`, `"` or `{title}` in them: escaped in the text and in the boxes' names. (Task 4)
- The same page named in two captioned toctrees: listed once, and a caption left with nothing is not shown. (Task 1)
- A row far down a long list: its tier opens at the menu's top, not cut off by the list that scrolls. (Task 5)

## Tried first

A throwaway page with this layout was measured at 375, 800, 1100 and 1400 pixels without a script. It works as designed, and settles these points for Task 5:

- A tier is `position: absolute; inset: 0` in the nearest tier above. The scrolling `ul` between them must not be positioned, or it cuts the tier off.
- The box comes before its label and its tier in the row, so `box:checked ~ .lsd-tier` shows the tier, and Tab goes from the box to the first link in it.
- What is above an open tier is hidden by `visibility` with `:has(> ul > li > box:checked)`, on the bar, links, labels and unchecked boxes. Its checked box stays visible, so it can be focused.
- Measuring needs a tab in front, or transitions turned off: a tab in the back does not run them.

## Files

| Repository | File | What |
|---|---|---|
| lsdocs-transform-nav | `crates/transform-nav/src/lib.rs` | Groups in `nav_children` |
| lsdocs-sphinx-addons | `crates/sphinx-addons/src/{directives,roles,lib,tests}.rs` | Captions as groups |
| lsdocs-render-html | `themes/default/theme.toml`, `templates/base.html`, `templates/partials/{nav,toc,icons}.html` | Settings, tiers' markup |
| | new `templates/partials/tier.html` | The macros for a tier's box, button and bar, which nav and toc share |
| | `themes/default/assets/theme.css` | Tiers, integrated contents |
| | new `themes/default/src/menu.ts`; `src/toc.ts`, `src/main.ts`, `test/components.test.mjs` | Behavior |
| | `src/lib.rs`, `tests/site.rs` | Tests |
| lsdocs | `crates/cli/tests/build.rs`, `Cargo.lock` | End to end |
| lsdocs.github.io | `docs/content/guide/{themes,writing}.md`, `docs/content/plugins/index.md` | Docs |

(`themes/` is in `crates/render-html/`.)

---

### Task 1: Groups in `nav_children` (lsdocs-transform-nav)

**Files:** Modify and test `crates/transform-nav/src/lib.rs`; `README.md` if it describes the entries.

**Interfaces:**
- Produces: a `nav_children` entry is a string or `{"title": string, "children": [entry]}`. A group is a `nav` item `{title, children, open?}` without `url` or `source`.

- [ ] **Step 1: Failing tests**, beside `listed_children_replace_the_directories`, with `outline`:
  - `groups_title_the_pages_they_list`: index lists `["about.md", {"title": "Guide", "children": ["guide/a.md", {"title": "More", "children": ["guide/b.md"]}]}]`. Seen from `guide/b.md`:

```
Home(../index.md)
About(../about.md)
Guide+
  A(a.md)
  More+
    B(b.md)*
```

  and `prev` is `a.md`, `next` is null.
  - `a_page_is_listed_once_in_groups_or_not`: `["a.md", {"title": "G", "children": ["a.md"]}, {"title": "H", "children": ["missing.md"]}]` gives Home and A alone.
  - `entries_that_are_neither_are_ignored`: `[1, {"title": "No children"}, {"children": ["a.md"]}, {"title": 2, "children": []}, "b.md"]` gives Home and B.
  - `a_group_on_a_page_below`: a listed page whose own `nav_children` has a group shows it below itself.
  - In `declares_hooks`: `children` is `{"optional": {"list": "any"}}`.
- [ ] **Step 2:** `mise exec -- nur test`; the new tests fail.
- [ ] **Step 3: Implement.** `Entry.children: Option<Vec<Child>>` with

```rust
/// An entry of `nav_children`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Child {
    /// A page, by source path.
    Page(String),
    /// A title for some of the entries.
    Group { title: String, children: Vec<Child> },
}
```

  `Shaped` for it is `NamedShape::Any`, as `Item`'s children are. `fn children(from: &str, list: &[Value]) -> Vec<Child>` reads the metadata and resolves paths with `absolute`. `listed_items` takes the `&[Child]` to list, so that a group and a page's own list are the same call; a group whose items are empty is dropped.
- [ ] **Step 4:** `nur test` passes.
- [ ] **Step 5:** The module docs' line on `nav_children` names groups. Commit `feat: groups with a title in nav_children`.

### Task 2: Captions become groups (lsdocs-sphinx-addons)

**Files:** Modify `crates/sphinx-addons/src/directives.rs` (the toctree note), `roles.rs` (`Tree`, `Site`), `lib.rs` (`Apply`, module docs); test in `tests.rs`.

**Interfaces:**
- Consumes: Task 1's entry form.
- Produces: `Site::toctree_children(&self, doc: &str) -> Vec<Value>`, the value of `nav_children`.

- [ ] **Step 1: Failing test** `captions_group_the_navigation`: an index with, in this order, a toctree of `one`; a hidden one with `:caption: Guide` of `two`; one with `:caption: Guide` and `:glob:` of `sub/*`; one with an empty `:caption:` of `three`; one with `:caption: Links` of only `Site <https://example.com>`. Its `nav_children`:

```json
["/one.md",
 {"title": "Guide", "children": ["/two.md"]},
 {"title": "Guide", "children": ["/sub/a.md", "/sub/b.md"]},
 "/three.md"]
```

  And a page with its own `nav_children` in the front matter and a captioned toctree keeps its own.
- [ ] **Step 2:** `nur test`; it fails.
- [ ] **Step 3: Implement.** The note gets `"caption"` (trimmed, null if empty or missing); `Tree` gets `caption: Option<String>`. `toctree_children` writes a group for a tree with a caption and documents, and the paths otherwise. `toctree_documents` stays for `:numbered:`.
- [ ] **Step 4:** `nur test` passes; `numbered_toctrees_and_navigation` is unchanged.
- [ ] **Step 5:** The module docs' `toctree` row says a caption titles its pages in the navigation. Commit `feat: toctree captions title groups in the navigation`.

### Task 3: The contents' title and place (lsdocs-render-html)

**Files:** Modify `theme.toml`, `templates/base.html`, `templates/partials/{nav,toc}.html`; test in `src/lib.rs`.

**Interfaces:**
- Produces: template variables set in `base.html`: `toc_title` (string), `in_nav` (a top item of `page.nav` is `current` or `open`), `integrated` (`theme.toc_integrate and page.toc`). The class `lsd-toc-integrated` on `.lsd-layout` when `integrated`.

- [ ] **Step 1: Failing tests:**
  - `the_contents_are_titled_with_the_page`: with `toc_title_is_page_title`, `.lsd-toc-title` is the page's title, escaped (`A <b> & "c"`), and `aria-label="On this page"` stays; without, "On this page".
  - `the_contents_are_in_the_page_once`: for each value of `toc_integrate`, and for a page in the navigation, a landing page, a page not in it and one without `nav`: one `<lsd-toc>`, one `id="lsd-contents"` at most, and no `id` twice.
  - `integrated_contents_are_below_the_current_page`: with it, `<lsd-toc>` is inside the `li` of the link with `aria-current="page"`, before that `li`'s list of pages; not in the navigation: in the first `li` of the first list; no `nav`: where it is without the setting.
- [ ] **Step 2:** `nur test`; they fail.
- [ ] **Step 3: Implement.** Both settings go into `theme.toml`, each with its comment. `nav.html` includes `toc.html` where the contents are integrated; `base.html`'s block `toc` does otherwise.
- [ ] **Step 4:** `nur test` passes. Snapshots differ by nothing.
- [ ] **Step 5:** Commit `feat(default): settings for the title and place of the page's contents`.

### Task 4: The tiers' markup (lsdocs-render-html)

**Files:** Create `templates/partials/tier.html`; modify `base.html` (labels, icons), `partials/{nav,toc,icons}.html`; test in `src/lib.rs` and `tests/site.rs`.

**Interfaces:**
- Consumes: Task 3's variables.
- Produces, for Tasks 5 and 6:

```html
<li class="lsd-nav-section">
  <a href="...">Guide</a>
  <input class="lsd-tier-toggle" type="checkbox" id="lsd-nav-2" autocomplete="off" aria-label="Pages in Guide" checked>
  <label class="lsd-tier-open" for="lsd-nav-2">(chevron)</label>
  <div class="lsd-tier">
    <div class="lsd-tier-bar"><label class="lsd-tier-back" for="lsd-nav-2">(arrow)</label><a href="...">Guide</a></div>
    <ul>...</ul>
  </div>
</li>
```

  - A group: no `<a>`; `lsd-tier-open` holds `<span>Title</span>` and the chevron and has the class `lsd-tier-row`; in the bar the title is in the back label.
  - The contents' box is `id="lsd-contents"`, named `t.toc`, with a label with a list icon. It is in the current page's row; on a current landing page, at the end of its tier's bar; for a page not in the navigation, in a first row that is one label with the page's title. It is written only if the page has both `nav` and `toc`.
  - `.lsd-nav` and `.lsd-toc-sidebar` are tiers too: each holds a bar and a list. The bar of the contents goes back by `lsd-contents`, if there is `nav`.
  - In the contents, the `div.lsd-tier` of an item with members has the class `lsd-toc-items` its `ul` has today, and the id `lsd-toc-<n>`; its box is named "Members of X". Lists without that class today get no box.
  - Labels: `"pages_in": "Pages in {title}"`, `"members_of": "Members of {title}"`. Icons: `chevron`, `back`, `list`.

- [ ] **Step 1: Failing tests:**
  - `rows_say_what_they_open`: a page, a landing page, a group: the forms above.
  - `the_menu_opens_at_the_current_page`: the ids of checked boxes for a page two sections down (both), a landing page (its own and those above), a page not in the navigation (none), the home page (none). `lsd-contents` is never checked.
  - `the_contents_can_be_opened_from_every_page`: where `lsd-contents` is, for the four pages of `the_contents_are_in_the_page_once`.
  - `members_have_tiers`: for a class in a module and a class in a heading, a box; for headings in a heading and for the page's only entry, none.
  - `names_of_tiers_are_escaped`: a section titled `A <b> & "c" {title}` in text and in `aria-label`.
- [ ] **Step 2:** `nur test`; they fail.
- [ ] **Step 3: Implement.** Numbers come from a `namespace` counter, one for each partial. A box is checked if its item is `open`.
- [ ] **Step 4:** `nur test` passes. Add a caption and a landing page to `tests/site.rs`'s navigation, run `INSTA_UPDATE=always cargo test --test site`, and read the whole diff; `plain`'s shows the caption as a `span`.
- [ ] **Step 5:** Commit `feat(default): the navigation and the contents as tiers`.

### Task 5: The tiers' look (lsdocs-render-html)

**Files:** Modify `assets/theme.css`; test in `src/lib.rs`.

**Interfaces:** Consumes the classes of Tasks 3 and 4.

- [ ] **Step 1: Failing test.** Extend `the_drawer_switch_takes_focus_only_where_it_shows`: in the wide part, `.lsd-tier-toggle` is `display: none`, as are the bars, the chevrons and the back labels.
- [ ] **Step 2:** `nur test`; it fails.
- [ ] **Step 3: Implement**, by "Tried first":
  - Wide: tiers are plain blocks. A group's label looks as its `span` does today and does nothing when clicked. `.lsd-toc-items` folds as today, only where the contents are a column or in the sidebar. Integrated: two columns, the contents below the current entry with a line beside them and no title; first in the sidebar, with their title, for a page not in the navigation.
  - Below 76.25em: `.lsd-nav` is a fixed box from top to bottom (`inset: 0 auto 0 0`, `align-self: stretch`), its width as now. Lists scroll with `overscroll-behavior: contain`. The bar is in the header's colors.
  - Below 60em, or below 76.25em if integrated: `.lsd-drawer:has(#lsd-contents:checked)` shows the contents over the pages and hides everything of `.lsd-nav` but the contents and their box. Without `nav`, the contents are the menu.
  - Between them, not integrated: `lsd-contents` and its label are `display: none`, and its state changes nothing.
  - Focus is drawn around the chevron or row while the tier is closed, around the arrow while it is open. Reduced motion and print: the tiers join the rules there.
- [ ] **Step 4:** `nur test` passes.
- [ ] **Step 5: By eye and measure.** Build the docs site and a project with captions, a landing page, an API page and a page not in the navigation, with the working tree's plugin (`nur link`). In a tab in front, at 375, 800, 1100 and 1400 pixels, light and dark, both settings, JavaScript off: which rows are visible in each tier, the menu's height equal to the window's, a tier from the last row of a list that scrolls, the same after a resize across 60em and 76.25em with the contents open, Space and Tab on each kind of row. At 1400 without `toc_integrate`, compare with a screenshot from `main`: the same but for captions.
- [ ] **Step 6:** Commit `feat(default): a menu of sliding tiers as high as the screen`.

### Task 6: What needs a script (lsdocs-render-html)

**Files:** Create `themes/default/src/menu.ts`; modify `src/main.ts`, `src/toc.ts`, compiled `assets/js`; test in `test/components.test.mjs`.

**Interfaces:**
- Consumes: the ids `lsd-drawer`, `lsd-contents`; `.lsd-toc-items[data-open]`, which `<lsd-toc>` keeps.
- Produces: `menu.ts` exports `define(): void` and `closesMenu(link: string, page: string): boolean` (both absolute URLs); `toc.ts` exports `hashId`, as now.

- [ ] **Step 1: Failing test** `links_in_the_page_close_the_menu`: `closesMenu` is true for the same page with a hash, and with an empty hash (`#`); false for another page with one, another query, and the same page without a hash (it loads again).
- [ ] **Step 2:** `nur test theme`; it fails.
- [ ] **Step 3: Implement** `closesMenu`, and in `define`:
  - A plain click (no modifier, first button) on such a link in `.lsd-drawer` unchecks `lsd-drawer`.
  - Escape, with `lsd-drawer` checked and no dialog open: unchecks it and focuses it.
  - `pageshow` with `persisted`: unchecks it.
  - `lsd-drawer` becoming checked: each box of a tier of the contents is checked if and only if its tier has `data-open`. The other boxes keep the reader's state.
  - In `toc.ts`, `show` scrolls whichever of `.lsd-toc-sidebar` and `.lsd-nav` around the link scrolls, so that the integrated contents follow the reader; in the menu, the list of the link's tier.
- [ ] **Step 4:** `nur gen theme`, `nur test theme` and `nur test` pass.
- [ ] **Step 5: By hand**, at 375 pixels on an API page: open at a method being read, follow a link, Escape, the browser's Back button; at 1400 with `toc_integrate`, scroll a long page. Read the accessibility tree with a tier closed and open: "Pages in Guide", checked while open.
- [ ] **Step 6:** Commit `feat(default): the menu closes on links and Escape and opens at what is read`.

### Task 7: Reviews and the first tier of pull requests

- [ ] **Step 1:** `nur ci` in the three repositories, at once if the computer allows.
- [ ] **Step 2:** The size of the plugin SDK's Rust page, built with `main` and with the branch, plain and gzipped. The numbers go into the pull request.
- [ ] **Step 3:** One fresh reviewer for the three diffs against the design. Settle what it finds; an issue for each limitation left.
- [ ] **Step 4:** Serve the built sites over Wi-Fi for the user's phone; the address goes to the user.
- [ ] **Step 5:** With the user's yes, push and open three pull requests, each against `main`; render-html's says `Closes #59`. **Stop: the user merges.**

### Task 8: End to end (lsdocs)

**Files:** Modify `crates/cli/tests/build.rs`, `Cargo.lock`.

- [ ] **Step 1:** `nur bump` for the three plugins.
- [ ] **Step 2: Test** `toctree_captions_reach_the_menu`, beside the toctree tests: an index with a captioned toctree of a landing page with a toctree of its own, and an API page. The built landing page has the caption as a row without a link, its own box checked, and `lsd-contents` once.
- [ ] **Step 3:** `nur ci`. Commit `feat: toctree captions and tiers in the navigation menu`. The design and this plan are in the same pull request.

### Task 9: Docs (lsdocs.github.io)

- [ ] **Step 1:** `guide/themes.md`: a row for each setting in the settings table and what the menu does on narrow screens; where templates are described, a `page.nav` item without a `source` is a group. `guide/writing.md`: a group in the `nav_children` row, with the design's example. `plugins/index.md`: captions at sphinx-addons' toctree and at transform-nav.
- [ ] **Step 2:** `mise exec -- nur docs` builds without a warning, with Task 8's binary.
- [ ] **Step 3:** Commit, one fresh reviewer for Tasks 8 and 9, then with the user's yes two pull requests. **Stop: the user merges.**
