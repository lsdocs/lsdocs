# Apidoc grouping: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Doc comments are read by their markup's parser alone, in every language, with headings that are real sections of the page; and items are given groups (a tag, or a settings pattern) that `<domain>:auto-group` places, on a page or in a doc comment.

**Architecture:** The host gives ids to sections a hook adds, as it does after parsing, and transform-toc finds sections inside `custom` nodes. lsdocs-apidoc-plugin numbers a placed doc comment's heading levels from where it is placed. Groups are read by `docstring::take_groups`, resolved to item paths once in `generate`, and kept in `State`. `generate` decides each item's target page in two passes (named placements, then groups on pages); `place` renders the same showings and keeps the anchor on one.

**Tech Stack:** Rust 2024, lsdocs-protocol, lsdocs-plugin-sdk, lsdocs-doctree, nur tasks (`mise exec -- nur ci`).

**Spec:** `docs/superpowers/specs/2026-12-22-apidoc-grouping-design.md` (lsdocs)

## Global Constraints

- Tags: `:group: helpers`, alone on an unindented line, for `plain`, `sphinx`, `google`, `numpy`; `@group helpers` / `\group helpers` (one name, the rest of the line, trimmed) and `@ingroup a b` / `\ingroup a b` (names separated by spaces) for `tags`. Names are case-sensitive.
- `DocStyle::Headings` is removed: `headings` is an unknown style, a settings error. Rust's default is `md`/`plain`.
- The directive is `<domain>:auto-group`, in every domain, with the option `:no-members:`. It adds no heading.
- Setting `groups`: a table from a name to a list of patterns. `*` stays within a part of the qualified name, `**` crosses parts. For untagged items only.
- Target order: named showings, by page in document order; then groups on pages, by source path as text, case-sensitive; then first on the page.
- A showing that is not the target has no anchor, and no other explicit id.
- Diagnostics are warnings with the code `apidoc`.
- Nothing plugin-specific in the doctree or the host. No new dependency for patterns.
- Every plugin accepts every `doc_style`; conventions are defaults.
- No migration guides; docs never mention superseded designs. Breaking changes (`headings` removed, Rust sections no longer read as parts) go in PR bodies.
- "project" is the input, "output" anything rendered, "site" only HTML websites. Comments and docs: ASCII only.
- Branch `feat/apidoc-grouping` in each repo, from up-to-date `main`. Build against unmerged upstreams with `nur link ../<repo>`, undone with `nur unlink <repo>` (never bare). Don't commit Cargo.lock changes a link causes.
- One tier of PRs at a time; the next is pushed after the user merges the one before. Feature PRs wait for the user's review; only approved mechanical bumps merge on CI.
- Clippy bans `expect()` in tests: use `unwrap()`. Commits: Conventional Commits, ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. PR bodies end with the Claude Code attribution line.

## Review Focus

- One doc comment with a written label (`(units)=`, `.. _units:`) shown twice on a page: one id in the output, no `duplicate-id`. Test: Task 8 `second_showing_keeps_no_written_ids`.
- Two items on a page whose doc comments both have `# Examples`: ids `examples` and `examples-1`, and neither changes the id of a heading the page itself has. Test: Task 2 `new_sections_do_not_take_or_change_ids`.
- A tag as the only text of a doc comment, or between two paragraphs: nothing left behind, and warnings in the rest still point at the source line. Test: Task 5 `blanked_tags_keep_offsets`.
- A group whose item's comment places the same group again: ends, and shows nothing inside itself. Test: Task 7 `group_inside_its_own_item_ends`.
- An intra-doc link inside a Rust fence that is a directive (`{note}`) links; inside one that is code (`{code-block}`, plain fences) it is text as written, never a placeholder character. Test: Task 9 `links_in_directive_fences`, Task 4 `tokens_in_verbatim_text_are_restored`.

## Files

| Repo | File | Change |
|---|---|---|
| lsdocs-protocol | `spec/wire.md` | ids after a hook |
| lsdocs | `crates/host/src/normalize.rs`, `schedule.rs` | `new_ids`, called after a hook |
| lsdocs-transform-toc | `crates/transform-toc/src/lib.rs` | sections in `custom` nodes |
| lsdocs-apidoc | `crates/apidoc/src/docstring.rs` | `headings` out, `take_groups` in |
| lsdocs-apidoc | `crates/apidoc/src/pattern.rs` (new) | name patterns |
| lsdocs-apidoc | `crates/apidoc-plugin/src/groups.rs` (new) | which items are in which group |
| lsdocs-apidoc | `crates/apidoc-plugin/src/showing.rs` (new) | what a placement shows; targets |
| lsdocs-apidoc | `crates/apidoc-plugin/src/{lib,domain,render}.rs` | levels, the directive, ownership |
| lsdocs-apidoc-rust | `crates/apidoc-rust/src/{docs,lib}.rs` | fences and headings as written |
| lsdocs | `crates/cli/tests/api_groups.rs` (new) | end-to-end tests |
| lsdocs.github.io | `docs/content/plugins/index.md` | the docs |

---

## Tier 1: doc comments as part of the page

Four independent PRs: lsdocs-protocol, lsdocs (host), lsdocs-transform-toc, lsdocs-apidoc (tasks 3 and 4).

### Task 1: The table of contents finds sections in custom nodes (lsdocs-transform-toc)

**Files:** Modify and test: `crates/transform-toc/src/lib.rs` (`entries`; also `first["children"]`, which is built by it)

**Interfaces:** Produces: `fn entries(nodes: &[Node], depth: u64) -> Vec<Value>` lists, in order, the sections among `nodes` and those inside a `Node::Custom` among them, at any depth of `custom`. Sections inside any other node (an admonition, a quote) are not listed, as today.

- [ ] **Step 1: Write the failing test** `sections_in_custom_nodes_are_listed`: a level 1 section "Page" holding `Custom("api-item") [ Custom("api-item") [ Section(id "helpers", level 2, "Helpers") ] ]` and an admonition holding a section "Hidden". Assert the `toc` metadata is `[{"id": "helpers", "title": "Helpers", "level": 2, "children": []}]`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-transform-toc sections_in_custom`. Expected: FAIL, `toc` missing.
- [ ] **Step 3: Implement**, and say so in the module's doc comment and README.
- [ ] **Step 4: Run** `mise exec -- nur ci`. Expected: success.
- [ ] **Step 5: Commit** `feat: list the sections inside custom nodes`

### Task 2: Sections a hook adds get ids (lsdocs, lsdocs-protocol)

**Files:**
- Modify: lsdocs `crates/host/src/normalize.rs`; `crates/host/src/schedule.rs` (beside `writes_links`, ~line 826)
- Modify: lsdocs-protocol `spec/wire.md` (step 3 of the build; "Document shape")
- Test: `normalize.rs` unit tests

**Interfaces:** Produces: `pub(crate) fn new_ids(doc: &mut Document)`: notes every explicit id in `used` without diagnostics, then runs `generate_ids`. Called after a document hook whose `writes` has the node kind `section`, `heading` or `*`.

- [ ] **Step 1: Write the failing test** `new_sections_do_not_take_or_change_ids`: a document whose section "Examples" has id `examples` (from parsing), with two sections titled "Examples" without ids inside a `Custom` placed *before* it. After `new_ids`: `examples-1`, `examples-2`, and the page's own still `examples`. A second call changes nothing.
- [ ] **Step 2: Run** `cargo test -p lsdocs-host new_sections`. Expected: FAIL, `new_ids` not found.
- [ ] **Step 3: Implement**, and call it in `schedule.rs` before `link_targets`.
- [ ] **Step 4: Edit `wire.md`.** In "Document shape", after the ids list: "It does so again after each hook that writes sections or headings, for those without an id; ids already given do not change." In step 3 of the build: "Ids and link targets are set again after a hook that writes sections or links." No version change: no message changes.
- [ ] **Step 5: Run** `mise exec -- nur ci` in both repos. Expected: success.
- [ ] **Step 6: Commit** in each: `feat: give ids to sections a hook adds`, `docs: ids are set after a hook that writes sections`

### Task 3: Heading levels follow the page (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc-plugin/src/domain.rs` (`replace_autos`, `Expansion::nodes`)
- Test: `crates/apidoc-plugin/src/tests/doc_headings.rs` (new, `mod` in `tests.rs`)

**Interfaces:** Produces: `fn nest(nodes: &mut [Node], level: u8)` in `domain.rs`: each `Section` in `nodes`, however deep in other nodes, has a title of level `level + 1`, sections inside it one more, at most 6; a `Heading` that is no section's title gets the level a section there would have. `replace_autos` carries the level of the innermost section around the placeholder (0 outside any) and calls `nest` on what it puts there. Nested placements are replaced inside out, so the outermost call sets the final levels.

- [ ] **Step 1: Write the failing tests** (the `Fake` language, Markdown doc comments):
  - `doc_headings_nest_below_the_page_heading`: page `# API\n\n## Shapes\n\n` + `auto-module pkg`, doc comment `# Helpers\n\nText.\n\n### Deeper\n\nText.\n`: levels 1, 2, then `Helpers` 3, `Deeper` 4.
  - `placed_inside_a_doc_heading_nests_below_it`: `pkg`'s comment has `# Helpers` around `auto-function helper`, whose own comment has `# Notes`: on a page `# API`, `Helpers` 2, `Notes` 3.
  - `levels_stop_at_six`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin doc_headings`. Expected: FAIL on the levels.
- [ ] **Step 3: Implement** `nest` and the level in `replace_autos`.
- [ ] **Step 4: Run** `cargo test -p lsdocs-apidoc-plugin`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: a doc comment's headings nest below the page's`

### Task 4: No style reads headings; the language sees parsed code (lsdocs-apidoc)

**Files:**
- Modify: `crates/apidoc/src/docstring.rs` (remove `DocStyle::Headings`, `headings`, `heading`, and `list_item`/`list_entries` if unused; keep `fence` and `closes`, which are public)
- Modify: `crates/apidoc-plugin/src/lib.rs` (`trait Language`), `render.rs` (`parse_docs`, `put`)
- Test: `docstring.rs`, `tests/doc_nodes.rs`, `tests/doc_syntax.rs`

**Interfaces:** Produces:
- `Language::code_block(&self, block: &mut CodeBlock) {}`, a provided method: called for every code block, at any depth, the markup parser made of a doc comment, before it is stored. Not for blocks a `DocNode` made.
- `put` replaces tokens in verbatim text by the recorded node's `original`: the `value` of `CodeBlock`, `InlineCode`, `Raw` and `Math`, and a `Directive`'s `argument`, string options and raw `content`.

- [ ] **Step 1: Write the failing tests**
  - `headings_is_not_a_style`: `doc_style = "headings"` fails with `invalid options`.
  - `language_adjusts_parsed_code_blocks`: `Fake::code_block` sets `language` to `fake` where it is `None`; a doc comment with an unlabelled fence, and one in a list item, come out as `fake`; one labelled `sh` does not change.
  - `tokens_in_verbatim_text_are_restored`: a recorded role with original `` [`Foo`] ``, its token in a fence, a code span and the raw content of an unknown directive: each shows `` [`Foo`] ``, and no text holds `\u{E000}`.
- [ ] **Step 2: Run** `cargo test --workspace`. Expected: those three FAIL (or do not compile for `code_block`).
- [ ] **Step 3: Implement.** Delete the tests of the `headings` style.
- [ ] **Step 4: Run** `mise exec -- nur ci`. Expected: success.
- [ ] **Step 5: Commit** `feat!: leave headings in doc comments to the markup parser`

---

## Tier 2: groups, and Rust

Two independent PRs: lsdocs-apidoc (tasks 5 to 8), lsdocs-apidoc-rust (task 9, on Tier 1's lsdocs-apidoc).

### Task 5: Read group tags and patterns (lsdocs-apidoc)

**Files:** Modify: `crates/apidoc/src/docstring.rs`, `lib.rs`; Create: `crates/apidoc/src/pattern.rs`; Modify: `crates/apidoc-plugin/src/render.rs` (`docs`, `origin`)

**Interfaces:** Produces:
- `pub fn take_groups(text: &str, style: DocStyle) -> (String, Vec<String>)`: the text with each tag line replaced by as many spaces as it has bytes (so offsets stay and the line reads as blank), and the names in order, without repeats. Lines inside a fence (`fence`/`closes`) are text. "Unindented" is relative to the comment's common indentation, as `dedent` finds it; a `tags` line may be indented, as other tags may.
- `pub struct Pattern`, `Pattern::parse(text: &str, separator: &str) -> Result<Pattern, String>` and `Pattern::matches(&self, path: &[String]) -> bool`. The pattern is split into characters, `separator`, `*` and `**`; the path is its parts' characters with a separator between parts, so a `::` within a part (`Box<std::string>`) is characters. `*` takes any run of characters, `**` any run of characters and separators, both possibly empty. Errors: an empty pattern, and three or more `*` in a row.
- `Renderer::docs` and `Renderer::origin` work on `take_groups(..).0`; `Renderer::groups(&self, item: &Item) -> Vec<String>`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn group_tags_by_style() {
    let names = |t: &str, s| take_groups(t, s).1;
    for style in [DocStyle::Plain, DocStyle::Sphinx, DocStyle::Google, DocStyle::Numpy] {
        assert_eq!(names("Text.\n\n:group: Unit helpers \n:group: io", style), ["Unit helpers", "io"]);
        assert!(names("Text.\n\n    :group: x\n\nSee :group: y", style).is_empty());
        assert!(names("@group x", style).is_empty());
    }
    let tags = DocStyle::Tags;
    assert_eq!(names("@group Unit helpers\n\\ingroup a b\n@ingroup a", tags), ["Unit helpers", "a", "b"]);
    assert!(names(":group: x\n@grouped y", tags).is_empty());
}
```

  - `tags_in_code_are_text`: a tag in a backtick fence is kept, for `plain` and `tags`.
  - `tag_without_a_name_is_removed`: `:group:` and `@group` give no name and a blank text.
  - `blanked_tags_keep_offsets`: `"One.\n\n:group: x\n\nTwo."` has the same length after; `locate` of the parsed body finds "Two." at its source line. A comment that is only a tag has no pieces, and shows nothing.
  - `fields_around_a_tag`: `:param a: A.\n:group: x\n:param b: B.` in `sphinx` gives both params and no section named `group`.
  - `patterns`: with `.`, `shapes.to_*` matches `shapes.to_px`, not `shapes.sub.to_px`; `shapes.io.**` matches `shapes.io.Reader.read`, not `shapes.io`; with `::`, `geo::*` matches `["geo", "Box<std::string>"]`, not `["geo", "Box", "size"]`; case differs, no match; `""` and `a.***` are errors.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc`. Expected: FAIL to compile.
- [ ] **Step 3: Implement**, and use both in `Renderer`.
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: PASS.
- [ ] **Step 5: Commit** `feat: read group tags and name patterns`

### Task 6: Which items are in which group (lsdocs-apidoc)

**Files:** Create: `crates/apidoc-plugin/src/groups.rs`; Modify: `lib.rs` (`FRAMEWORK_SETTINGS` gains `("groups", Kind::Table)`, `Options`, `State`, `Generate`), `vocabulary.rs`; Test: `tests/groups.rs` (new)

**Interfaces:** Consumes: `take_groups`, `Pattern`. Produces:
- `Options.groups: BTreeMap<String, Vec<String>>`.
- `Vocabulary::placeable(&self, item: &Item) -> bool`: whether its construct (by name; by kind if it has none) has an auto directive.
- `State.groups: Opaque<Groups>`; `Groups::paths(&self, domain: &str, name: &str) -> &[Vec<String>]`, in extraction order, each path once; the item is the one `State::item` gives for the path.
- `pub(crate) fn resolve(...) -> Result<(Groups, Vec<Diagnostic>), String>`, called in `Generate::run` after private items are dropped and `state.syntax` is filled.

- [ ] **Step 1: Write the failing tests** (through `build_run`, reading `State` from the index collection or the warnings):
  - `patterns_group_untagged_items_only`: `helper` tagged `io`, pattern `helpers = ["pkg.*"]`: `helpers` has `pkg.Greeter` and not `helper`.
  - `item_is_in_every_group_that_matches`.
  - `unmatched_pattern_warns_once`: message ``groups: `helpers`: no item matches `pkg.nope` ``, once for two domains of a family; a pattern matching only a tagged item does not warn.
  - `bad_pattern_is_a_settings_error`: the build fails with ``groups: `helpers`: `` before the matcher's message.
  - `tag_on_an_item_without_auto_directive_warns`: a `no_auto` construct tagged `io`: ``` `geo.h`: a header is not placed by a group (`io`) ```; a pattern passes over it silently.
  - `private_items_are_in_no_group` unless `private = true`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin groups`. Expected: FAIL.
- [ ] **Step 3: Implement.** For a family, each domain's patterns are parsed with its own separator, and a pattern warns only if no domain matches it.
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat: give items groups by tag or by settings`

### Task 7: `auto-group` places a group; a comment's members are shown once (lsdocs-apidoc)

**Files:** Create: `crates/apidoc-plugin/src/showing.rs`; Modify: `domain.rs`, `render.rs`, `lib.rs`; Test: `tests/groups.rs`, `tests/placed_directives.rs`

**Interfaces:** Consumes: `Groups::paths`. Produces:
- `Placement.group: bool` (then `name` is the group and `construct` is `"group"`) and `Placement.within: Option<Vec<String>>`, the item whose doc comment holds it, `None` on a page. `found_in` sets `within`. The `api-auto` placeholder carries the same two; `expand` takes `within` from the innermost placed `api-item`, of any domain.
- `showing::resolve(state, vocabulary, placement) -> Result<Vec<&Item>, AutoMiss>`: for a name, what `find_auto` gives; for a group, `Groups::paths` (with `within`, only those that are its direct members), leaving out, unless `:no-members:`, those `placed_items` of another of them holds. New `AutoMiss::EmptyGroup`.
- `State.laid_out: Opaque<Vec<((String, Vec<String>), Vec<Vec<String>>)>>`: per item, the direct members its own doc comment places (named or by group; only resolved ones, only of its own domain). Written by `generate`, which parses an item's comment before it looks at the item's members.
- `placed_items(item, members, laid_out)` and `Renderer::block` leave those members out of the list after the comment. A deeper item a comment names (a method, from its module's comment) is not left out of its class.
- `auto-group` in `syntax()` for every domain: one required argument, `final_argument_whitespace: true`, `ArgumentSyntax::Text`, option `no-members`, description "Places every {lang} item in a group.\n\nArgument: the group's name."

- [ ] **Step 1: Write the failing tests**
  - `group_on_a_page_places_its_items_in_order`: with prose around it, blocks in extraction order; a class and its method both tagged: the method only inside the class; with `:no-members:`, both.
  - `submodule_in_a_group_is_not_left_out` beside its parent module.
  - `group_in_a_doc_comment_lays_out_members`: the spec's example (`to_px` tagged, `other` not): one `to_px` block, inside the section "Helpers", then `other`; no diagnostics at all. Again with `:no-members:`: `to_px` and no `other`.
  - `group_in_a_doc_comment_takes_direct_members_only`: a tagged method of a class in the module is not placed.
  - `named_member_in_a_doc_comment_is_shown_once`: the same with `auto-function to_px`; no "already placed" warning.
  - `empty_group_warns`: at the directive's span, ``fk:auto-group: no item in group `helprs` ``; in a doc comment, ``fk:auto-group: no item in group `helprs` among the members of `pkg` ``, once.
  - `group_names_hold_spaces_and_case`.
  - `group_inside_its_own_item_ends`: a module tagged `all`, whose comment places the group `all`, on a page placing `all`.
  - `every_domain_has_auto_group` over a two-domain family; an alias prefix takes it too.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement.** `generate` and `place` both go through `showing::resolve` and `State.laid_out`, so they cannot disagree on what is shown. `showing` (the recursion guard) holds the item and what its list shows, without laid-out members.
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat: auto-group places a group's items`

### Task 8: One target for an item shown many times (lsdocs-apidoc)

**Files:** Modify: `showing.rs`, `lib.rs` (`Generate`'s loop, `Place`), `render.rs` (`api_item`); Test: `tests/groups.rs`

**Interfaces:** Produces:
- `struct Owner { page: String, grouped: bool, by_group: bool }`: the target's page; whether its rank is a group's; whether an `auto-group` made that showing. `State.owners: Opaque<Vec<((String, Vec<String>), Owner)>>`.
- `generate` runs two passes over the collected placements: named ones in document order, then groups on pages, by page source path (`str` order), then position. What a doc comment places goes to the front of the queue of its pass and has its rank. The first showing of an item owns it.
- A named placement of an item already owned warns as today, unless the owner is `by_group`; then the owner stays, and `by_group` becomes false (a third showing, named again, warns). `auto-group` never warns this. Whether or not it warned, members the showing adds that nothing owns yet are owned by it.
- What a comment describes is indexed only from the showing that owns its item.
- Each placed `api-item` has the attribute `target: bool` (its page and rank are the owner's) while `Place` runs. Then `showing::settle(document)`, once for all domains: walking in page order, the first `target` showing of an item keeps its ids; every other one loses its `object_target`s, `anchor`s and the explicit ids of sections, headings and figures in what is its own (not in a placed item inside it). The attribute is removed.

- [ ] **Step 1: Write the failing tests** (assert `link_targets(&out)` and the `ObjectTarget`s of each document):
  - `native_scope_wins_over_a_group_on_an_earlier_page`: `a.md` groups, `z.md` places the module: the target is `z.md`, and `a.md` has the block without an `ObjectTarget`.
  - `between_groups_the_source_path_wins`: groups on `b.md` and `B.md`, with `b.md` first in document order: `B.md`.
  - `comment_placements_rank_as_their_item`: a module placed by a group on `a.md`, its comment naming `helper`; `z.md` names `helper`: `z.md`.
  - `named_on_two_pages_still_warns`, and `group_showings_never_warn` (group then name, name then group, and a third showing by name).
  - `no_members_then_members`: `a.md` places the class with `:no-members:`, `b.md` with members: the method's target is `b.md`.
  - `shown_twice_on_one_page_has_one_target`: two groups on one page.
  - `second_showing_keeps_no_written_ids`: the item's comment has `(units)=` before a heading, and describes `extra` by hand: one `units`, one `fk.pkg.extra`.
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-plugin groups`. Expected: FAIL.
- [ ] **Step 3: Implement.** Keep the index entry's `also_in` handling as it is.
- [ ] **Step 4: Run** `mise exec -- nur ci`. Expected: success, the existing "already placed" tests unchanged.
- [ ] **Step 5: Commit** `feat: links to a grouped item go to one place`

### Task 9: Rust doc comments go to their parser whole (lsdocs-apidoc-rust)

**Files:** Modify: `crates/apidoc-rust/src/docs.rs` (`clean`, `Builder`), `src/lib.rs` (`doc_style`, module docs, `code_block`), `README.md`, `Cargo.lock` (bump to Tier 1's lsdocs-apidoc); Test: `src/docs.rs`, `src/tests.rs`

**Interfaces:** Consumes: `Language::code_block`. Produces:
- `clean` copies every line, and only replaces intra-doc links and drops link definitions rustdoc resolved. A fence whose info string starts with `{` is prose: its lines, and fences inside it, are scanned as any others. Any other fence is copied through its closing line.
- `code_block`: if the words of `language` and `info` together, split at commas and whitespace, satisfy `is_rust` (no words do), then `language = Some("rust")`, `info = None`, and `value` keeps the lines `shown_line` gives. Else unchanged.
- `doc_style()` returns `DocStyle::Plain`.

- [ ] **Step 1: Write the failing tests**
  - `fences_and_headings_are_kept_as_written`: `clean` returns a comment with `# Examples`, a ```` ```no_run ```` fence with a hidden line and an `{rs:auto-function}` fence unchanged, with no recorded node.
  - `links_in_directive_fences`: `` [`Foo`] `` in `{note}` is recorded; in a plain fence, and in a plain fence inside the `{note}`, it is not.
  - `code_blocks_are_rust_without_hidden_lines`: unlabelled, `no_run`, `rust,should_panic` and an indented block: `rust`, without `# use x;`, with `## y` as `# y`; `text`, `toml` and `sh` keep everything.
  - `rust_module_lays_out_its_members`: a module comment with `# Helpers` and `rs:auto-function` in it, run through the plugin: the function is inside the section "Helpers".
- [ ] **Step 2: Run** `cargo test -p lsdocs-apidoc-rust --lib`. Expected: FAIL.
- [ ] **Step 3: Implement.** Remove what nothing uses any more (`Builder::block`, `after_block`). The re-export note stays a recorded paragraph. Update the tests that expected sections and recorded code blocks.
- [ ] **Step 4: Run** `mise exec -- nur ci`. Expected: success.
- [ ] **Step 5: Commit** `feat!: leave headings and code fences to the markup parser`

---

## Tier 3: the language plugins

### Task 10: Groups in every language (lsdocs-apidoc-python, -typescript, -clang, -rust)

Four independent PRs, each a bump of lsdocs-apidoc with a test and docs.

**Files (each repo):** `Cargo.lock`; `src/tests.rs`; `README.md` (the tag in that language, `auto-group`, `groups`). In lsdocs-apidoc-clang also `examples/clang-sample/include/geo/*` and `api/content/index.md`.

- [ ] **Step 1: Write the test** `group_tag_is_read_and_removed`: extract a source with a function tagged as its language writes it (`:group: helpers` in Python and Rust, `@group helpers` in TypeScript, `\ingroup helpers` in C++), and place `auto-group helpers` with the plugin. Assert the function is there and no text holds `group`. In C++, also `\ingroup io` in an `@file` comment: the header warning of Task 6.
- [ ] **Step 2: Run it** before the bump. Expected: FAIL, unknown directive.
- [ ] **Step 3: Bump** with `mise exec -- nur bump lsdocs-apidoc-plugin` and `lsdocs-apidoc`. If a plugin rewrites the tag before the framework sees it, make it pass the line through as written.
- [ ] **Step 4 (clang):** tag the sample's items and write `api/content/index.md` with `cpp:auto-group` in place of one directive per item. Run `mise exec -- nur api`. Expected: no warnings, and every item that was on the page before still is (compare the `id="cpp.` and `id="c.` lists of both outputs).
- [ ] **Step 5: Run** `mise exec -- nur ci`. Expected: success.
- [ ] **Step 6: Commit** `feat: groups`

---

## Tier 4: lsdocs

### Task 11: End-to-end tests (lsdocs)

**Files:** `Cargo.lock` (bump the four plugins, lsdocs-apidoc, lsdocs-transform-toc); Create: `crates/cli/tests/api_groups.rs`

- [ ] **Step 1: Bump, then write the tests** with a helper like `small_site` in `build.rs`:
  - `same_layout_in_four_languages`: the spec's module in Python, TypeScript, C++ and Rust, each on its own page `# API` that places the module. For each: one `to_px` block, inside `<section id="helpers">`; its title is `<h2>`; the table of contents links `#helpers`; no warning in stderr; no text `:group:`, `@group` or `ingroup`. Gate the Rust case as the existing rustdoc tests are gated.
  - `new_grouped_function_appears_without_a_page_change`: build, add a tagged function to the source, build again with the cache: it is on the group's page.
  - `changed_groups_setting_regroups`: build, change `[groups]`, build again with the cache.
  - `role_leads_to_the_module_page`: `a.md` has the group, `z.md` the module, `m.md` a role: the link is `z.html#py.shapes.to_px`.
  - `no_duplicate_ids`: two groups sharing an item on one page: every `id="..."` in the page is unique.
- [ ] **Step 2: Run** `cargo test -p lsdocs --test api_groups`. Expected: PASS. A failure is a bug in the repo that owns it: fix it there, with a test there.
- [ ] **Step 3: Run** `mise exec -- nur ci`. Expected: success.
- [ ] **Step 4: Commit** `feat: group API items`

---

## Tier 5: docs

### Task 12: Document groups (lsdocs.github.io)

**Files:** `docs/content/plugins/index.md` ("API documentation", "apidoc-rust", "transform-toc")

- [ ] **Step 1: Write**, in "API documentation":
  - **Doc comments:** headings are sections of the page, nested below the heading the directive is under; directives work in them.
  - **Groups:** the tag per style, `groups` with the spec's TOML, `auto-group` on a page and in a doc comment with the spec's Python example, and where links go.
  - The settings table: `groups` added, `headings` out of `doc_style`, `plain` as Rust's default.
- [ ] **Step 2: Rewrite** the apidoc-rust paragraph: doc comments are Markdown read by the project's parser; intra-doc links become references; code blocks without a language are Rust, without hidden lines. In transform-toc: sections inside placed items are listed.
- [ ] **Step 3: Run** `mise exec -- nur ci`. Expected: success, no warnings in the docs build.
- [ ] **Step 4: Commit** `docs: groups of API items`

## Final checks

- [ ] In the scratchpad, build the four-language page used while designing with the merged binary: no warnings, each function under "Helpers".
- [ ] A fresh reviewer on the most capable model reviews each tier's branches before their PRs are opened, with this plan, the spec and Review Focus.
