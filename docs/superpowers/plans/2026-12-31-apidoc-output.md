# API Output Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** API pages show scope by indentation, list their items in the table of contents, and link the types in signatures.

**Architecture:** lsdocs-apidoc marks an item's parts with `custom` nodes and gives each listed item a `toc` attribute. transform-toc lists any custom node with that attribute. render-html draws the parts, puts links into highlighted code, and its default theme opens the branch of the table of contents being read.

**Tech Stack:** Rust 2024, lsdocs-plugin-sdk, minijinja, TypeScript (tsc, no bundler), node:test, insta, nur tasks (`mise exec -- nur ci`).

**Spec:** `docs/superpowers/specs/2026-12-31-apidoc-output-design.md` (lsdocs). Read it with this plan.

## Global Constraints

- No protocol change. No headings for items. transform-toc knows nothing of API items: it reads the `toc` attribute only.
- The inline list (`inline = true`), and the `toc` metadata of pages without marked nodes, stay the same byte for byte.
- Everything in the table of contents is shown without JavaScript.
- Node kinds: `api-item`, `api-signature`, `api-body`, `api-field`. Classes: the same with `lsd-`, and `lsd-api-name`. Body indent: `--lsd-api-indent`, 1.5rem; 0.75rem below 60em.
- Offsets are UTF-8 byte offsets, `[start, end)`.
- No migration guides; docs never mention superseded designs. "project" is the input, "output" anything rendered, "site" only HTML websites. Code comments and docs: ASCII only.
- No `unwrap`, `expect` or `panic!` outside tests.
- Branch `feat/api-output` in each repository, from up-to-date `main`. Unmerged upstreams with `nur link ../<repo>`, undone with `nur unlink <repo>`; don't commit the Cargo.lock changes a link causes.
- One tier of pull requests at a time; they wait for the user's review.
- Commits: Conventional Commits, ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Pull request bodies end with the Claude Code attribution line.
- Left out on purpose and tracked: lsdocs-render-html#60 (search), lsdocs-render-html#59 (drawer), lsdocs-render-html#56 (tooltips), lsdocs-apidoc#108 (a parameter per line), lsdocs-apidoc#109 (source links). A limitation found on the way gets an issue in the same round.

## Review Focus

- A signature with `<`, `&`, quotes or letters outside ASCII (`Vec<bool>&`, `gr\u00f6\u00dfe`): links and names land on the right text and the HTML stays escaped. Test: Task 5 `marks_count_bytes_of_the_text`.
- A reference in a signature that got other text when it was resolved: the signature is shown whole, with its links, without highlighting. Test: Task 5 `other_text_shows_the_children`.
- An item shown twice on a page: one id, one entry, and what only the second showing holds is still listed. Tests: Task 2 `a_second_showing_is_not_listed`, Task 4 `a_marked_node_without_an_anchor`.
- Another plugin's `toc` attribute that is not as described (a title that is a number, `toc: true`): no error, its contents are listed in its place. Test: Task 4 `a_toc_attribute_that_is_none`.
- Arriving by a link to an item near the end of a long page: its branch is open, not the last one's. Test: Task 7 `a_followed_link_wins_until_the_reader_scrolls`.

## Files

| Repo | File | Change |
|---|---|---|
| lsdocs-apidoc | `crates/apidoc-plugin/src/parts.rs` (new) | builds the parts: signature, body, field, `toc` attribute |
| | `render.rs`, `domain.rs`, `showing.rs`, `summary.rs`, `names.rs`, `lib.rs`; `src/tests/parts.rs` (new) | use them |
| lsdocs-transform-toc | `crates/transform-toc/src/lib.rs`, `README.md` | marked nodes |
| lsdocs-render-html | `crates/render-html/src/code.rs` (new) | links and names in highlighted code |
| | `src/body.rs`, `src/lib.rs` (module docs) | markup |
| | `themes/default/{templates/partials/toc.html,assets/content.css,assets/theme.css,src/toc.ts}`, `themes/plain/assets/plain.css` | look, following |
| lsdocs-plugin-sdk | `bindings/{python,node,lua}/examples/transform*toc*`, `tests/toc/items.json` (new) | ports |
| five language plugins | `Cargo.lock`, tests | take lsdocs-apidoc |
| lsdocs | `Cargo.lock`, `crates/cli/tests/` | take all, end to end |
| lsdocs.github.io | four pages | docs |

---

## Tier 1: lsdocs-apidoc, lsdocs-transform-toc, lsdocs-render-html

Three pull requests that do not need each other. Tasks 1 to 3, Task 4 and Tasks 5 to 7 can run at the same time.

### Task 1: An item's parts (lsdocs-apidoc)

**Interfaces:** Produces, in `parts.rs`:
- `fn signature(code: CodeBlock, names: Vec<[u32; 2]>) -> Node` (`api-signature`; no `names` attribute if empty)
- `fn body(children: Vec<Node>) -> Option<Node>` (`api-body`; `None` if empty)
- `fn field(name: &str, children: Vec<Node>) -> Node` (`api-field`, attribute `name`; its title is the first child)
- `api_item` (render.rs) gains the attribute `name`: the written path joined with `Language::separator()`; its signature becomes `api_item(language, item, children)`.
- In `lib.rs`: `const PARTS: &[&str] = &["api-signature", "api-body", "api-field"]`, declared in `defines` as overrides after `NODES`. `NODES`, what `apply` reads, stays.

- [ ] **Step 1:** Tests in `src/tests/parts.rs`, with a helper `shape(&Node) -> String` that writes an item's parts as `item(signature body(field:parameters item(signature)))`, leaving out other nodes:
  - `an_item_has_a_signature_and_a_body`: a class with a documented method.
  - `an_item_without_documentation_has_no_body`: `item(signature)`.
  - `overloads_with_a_comment_each`: `item(signature body signature body)`; a member of it, a re-export line and a summary are in the last body.
  - `overloads_sharing_a_comment`: `item(signature body)`, two lines of code in the signature.
  - `an_item_described_by_hand`: `fk:function` with content and a nested `fk:method` has the same shape, and one with an empty body has none.
  - `each_titled_part_is_a_field`: names, in order, for a comment with every part: `parameters`, `type-parameters`, `returns`, `return-values`, `yields`, `raises`, `attributes`, `examples`, `section`, `see-also`; the first child of each is its title. A `note` section stays an admonition.
  - `the_item_has_its_full_name`: `attrs["name"] == "pkg.Greeter.greet"`.
- [ ] **Step 2:** `mise exec -- cargo test -p lsdocs-apidoc-plugin parts`. Expected: FAIL to compile, no module `parts`.
- [ ] **Step 3:** Implement. In `Renderer::auto`, documentation goes in the body after its signature, and what comes after all signatures joins the last body. The temporary `api-overload` wrapper goes inside the body, so `settle` still unwraps it. `expand` in `domain.rs` builds the same for described items.
- [ ] **Step 4:** Update `capabilities` in `tests.rs` (three more `defines.nodes`, each `"override": true`) and the tests that index an item's children, changing how they reach a node and not what they check. `mise exec -- cargo test --workspace`. Expected: PASS.
- [ ] **Step 5:** Commit `feat: mark the parts of an API item`.

### Task 2: The `toc` attribute (lsdocs-apidoc)

**Interfaces:**
- Produces on `api-item`: `toc: {"title", "name", "kind"}`, `kind` being `item.kind.label()`.
- `names::name_in(path: &[String], parent: &[String], separator: &str) -> String`, moved from `Renderer::name_in`, which `summary.rs` now calls.
- `Block` gains `within: Option<Vec<String>>`: the path of the item it is shown in, from `Placement::within` for a directive in a doc comment.

- [ ] **Step 1:** Tests in `parts.rs`:
  - `listed_items_have_a_title`: `pkg.Greeter` has `{"title": "Greeter", "name": "pkg.Greeter", "kind": "class"}`; its `greet` has the title `greet`; the module has `pkg`, kind `module`.
  - `a_member_of_a_specialization`: `Stack<Square>::push` listed under `Stack` has the title `Stack<Square>::push`; under `Stack<Square>`, `push`.
  - `a_second_showing_is_not_listed`: the same class placed twice: the second has no `toc` and no `object_target`, nor do its members. A described item with `:noindex:` has no `toc`.
  - `placed_in_a_doc_comment`: a member its class's comment places has the title it has when listed.
- [ ] **Step 2:** Run them. Expected: FAIL, no `toc`.
- [ ] **Step 3:** Implement. An item in no other is named within its own path without the last part. `auto` sets `toc` where it adds the `object_target`; `settle_in` removes it where it strips the target.
- [ ] **Step 4:** Run the workspace's tests. Expected: PASS. Commit `feat: API items ask to be in the table of contents`.

### Task 3: The item's own name in its signature (lsdocs-apidoc)

**Interfaces:** Produces `Language::signature_name(&self, item: &Item) -> Option<[u32; 2]>`, by default `parts::own_name(&self.signature(item), last_part, &self.signature_links(item))`, and `fn own_name(signature: &str, name: &str, links: &[SignatureLink]) -> Option<[u32; 2]>`.

- [ ] **Step 1:** Test `the_own_name_is_found`, on `own_name`:

| Signature | Name | Links | Range covers |
|---|---|---|---|
| `class Greeter(Base)` | `Greeter` | | `Greeter` |
| `fn x(x: X)` | `x` | | the first `x` |
| `Color Color()` | `Color` | the first | the second |
| `max_len(max)` | `max` | | the one in parentheses |
| `bool operator==(const A&)` | `operator==` | | `operator==` |
| `~Shape()` | `~Shape` | | `~Shape` |
| `fn gr\u00f6\u00dfe()` | `gr\u00f6\u00dfe` | | bytes 3 to 10 |
| `Self(int)` | `Shape` | | none |

  and `names_of_overloads_count_from_the_code`: two overloads in one signature node have two ranges, the second counted from the start of the whole code.
- [ ] **Step 2:** Run. Expected: FAIL to compile.
- [ ] **Step 3:** Implement. A match counts if the characters around it are no identifier characters (alphanumeric, `_`, `$`), checked only at an end of the name that is one itself. `Renderer::signature` shifts each range by its overload's start.
- [ ] **Step 4:** Add the node kinds and attributes to the crate docs in `lib.rs` and to README.md. `mise exec -- nur ci`. Expected: exit 0. Commit `feat: mark an item's name in its signature`. The pull request for Tasks 1 to 3 waits for Task 7's review.

### Task 4: Marked nodes in the table of contents (lsdocs-transform-toc)

**Interfaces:**
- Consumes: a block `custom` node with `attrs.toc = {title, name?, kind?}` whose first child is an `object_target` or `anchor`.
- Produces: entries `{id, title, children}` with `name` and `kind` if given, and no `level`. `fn entries(nodes: &[Node], depth: u64, marked: bool) -> Vec<Value>`; `marked: false` gives today's result.

- [ ] **Step 1:** Tests:
  - `marked_nodes_are_listed`: a level 2 section "API" holding a marked class, holding a marked method and a level 3 section: `API[Class[method Section]]`, the class's entry exactly `{"id": "py.C", "title": "C", "name": "pkg.C", "kind": "class", "children": [...]}`.
  - `items_in_a_section_too_deep`: with `depth: 2`, a marked node in a level 3 section is listed in that section's place, and a level 4 section beside it is not.
  - `a_marked_node_without_an_anchor`: its marked children are listed in its place.
  - `a_toc_attribute_that_is_none`: `toc: true`, `toc: {}`, `toc: {"title": 3}`: the same.
  - `a_page_of_items_only`: `toc` metadata without any section.
  - `an_item_before_the_title`: an item, then a level 1 section with a level 2 one: the item, then the level 2 section.
  - `the_inline_list_has_no_items`: `inline: true` on the first test's page: the list has "API" and the level 3 section.
- [ ] **Step 2:** `mise exec -- nur test`. Expected: FAIL.
- [ ] **Step 3:** Implement. From a section too deep, only entries without a `level` are taken. The title rule applies to the first entry that has a `level`: at level 1 its children take its place. The hook also reads `Kind::ObjectTarget` and `Kind::Anchor`; update `declares_hooks`.
- [ ] **Step 4:** Describe the attribute and what `depth` does in the crate docs and README.md. `mise exec -- nur ci`. Expected: exit 0, the existing tests unchanged but for `declares_hooks`. Commit `feat: list the nodes that ask for it`. The pull request waits for Task 7's review.

### Task 5: Links and names in highlighted code (lsdocs-render-html)

**Interfaces:** Produces, in `code.rs`:
- `struct Mark { range: Range<usize>, open: String, close: &'static str }`
- `fn text(html: &str) -> String`: without tags, character references decoded.
- `fn mark(html: &str, marks: &[Mark]) -> String`: `marks` sorted, not overlapping, by bytes of `text(html)`.

- [ ] **Step 1:** Tests on `mark`, each also checking that `text` of the result is unchanged:
  - `a_mark_in_one_token`: `<span class="a">Foo</span> x`, `0..3` as `<a href="u">`: `<span class="a"><a href="u">Foo</a></span> x`.
  - `a_mark_across_tokens`: `<span class="a">st</span><span class="b">d</span>`, `0..3`: well formed (every close tag matches the last open one), one pair of `a` per token at most.
  - `a_mark_over_part_of_a_token`: `<span class="a">std::Vec</span>`, `5..8`.
  - `marks_count_bytes_of_the_text`: `Vec&lt;T&gt;&amp; gr&#246;&#223;e` and the same with the letters as they are.
  - `no_marks_change_nothing`.
- [ ] **Step 2:** Run. Expected: FAIL to compile. Implement `mark` as one pass over the HTML that counts text bytes; when a mark is open at a tag, it is closed before the tag and opened again after it, and an empty pair is not written. Run. Expected: PASS.
- [ ] **Step 3:** Tests in `body.rs`, for a `custom:highlight` and for a code block without highlighting:
  - `links_are_drawn_in_code`: a code block with `children` text, link, text gives `<a href>` in the `<code>`, inside the highlighter's spans.
  - `other_text_shows_the_children`: children whose text is not the code's give `<pre><code class="language-cpp">` with the children and no `hl-` classes.
- [ ] **Step 4:** Implement in `code_figure`: links at any depth of `children` are marks, their `href` by `link_href`; the texts are compared without trailing line breaks. Run. Expected: PASS. Commit `feat: draw the links in code`.

### Task 6: The markup and look of an item (lsdocs-render-html)

**Interfaces:** Consumes the node kinds of Tasks 1 to 3 as written there; tests build them by hand. Produces the markup in the design's "HTML" section.

- [ ] **Step 1:** Tests in `body.rs`:
  - `an_api_item`: an item with target, signature (with `names`), body, field and a nested item gives the design's markup exactly: the id on the `div` and no `span` for it, `data-scope` from `name`, one `lsd-anchor`, `lsd-api-name` around the name, no `figure` and no `lsd-copy` in the signature.
  - `an_item_with_two_signatures`: the anchor is on the first only.
  - `an_item_without_a_target`: no id, no anchor.
  - `an_item_whose_signature_is_not_marked`: its children as they are.
- [ ] **Step 2:** Run. Expected: FAIL. Implement; the anchor's label is the text "Link to this item". Run. Expected: PASS.
- [ ] **Step 3:** CSS as the design's "Look" says. `content.css`: replace the `.lsd-api-item` and `.lsd-api-kind` rules. The body has `padding-left: var(--lsd-api-indent)` whatever its item's kind. The signature: `white-space: pre-wrap` with a hanging indent, `:target > .lsd-api-signature` with an accent mark. `plain.css`: the indent and the background.
- [ ] **Step 4:** Add an API page to `tests/site.rs`, built by hand in `pages()`: a class with two methods, one with parameters, and a linked type. Its `toc` metadata has the entries Task 4 describes. `INSTA_UPDATE=always cargo test --test site`; read the four new or changed snapshots. Commit `feat: API items show their scope by indentation`.

### Task 7: Items in the theme's table of contents (lsdocs-render-html)

**Interfaces:** Produces in `toc.ts`:
- `currentEntry(sections: readonly SectionTop[], fold: number, atEnd: boolean, followed: string | null): string | null`, replacing the choice now made in `update`. `currentSection` stays.
- `openBranches(parents: ReadonlyMap<string, string | null>, current: string | null): Set<string>`: `current` and every entry above it.
- `scrollToShow(top: number, bottom: number, height: number, scrollTop: number): number`: the sidebar's new `scrollTop`, the same if the entry (in the list's coordinates) is in view.
- Template: `ul.lsd-toc-items` for a list with an entry without `level`, unless it is the list of the page's only top entry. `span.lsd-toc-badge` with `data-group`, `title` and `aria-label`; the link's `title` is `name`.

- [ ] **Step 1:** Tests in `test/components.test.mjs`:
  - `a_followed_link_wins_until_the_reader_scrolls`: `currentEntry` with `atEnd` gives the last id; with `followed: "b"`, `"b"`; with a `followed` that is no section, the last.
  - `only_the_branch_being_read_is_open`: parents `{m: null, c: "m", f: "c", d: "m"}`: `"f"` gives `{f, c, m}`; `null` gives none.
  - `the_entry_is_kept_in_view`: in view, above, below.

  And in `lib.rs`: `the_toc_lists_items`: badges `C` in group `data`, `M` in `procedure`, `T` for a `type alias` in `alias`, `M` for a module and `R` for `re-export` in `other`; a page without items has no `lsd-toc-items` and no badge; a page with a single top entry has its list open.
- [ ] **Step 2:** `mise exec -- nur test theme` and `mise exec -- nur test`. Expected: both FAIL.
- [ ] **Step 3:** Template and `theme.css`: the kinds and groups of the design's table as a map in `toc.html`, any other kind its first letter in upper case. A list is hidden by `lsd-toc[data-follow] .lsd-toc-items:not([data-open])`, so only with the script.
- [ ] **Step 4:** `toc.ts`:
  - The element sets `data-follow` on itself when it starts, and `data-open` on the lists of `openBranches`. Both go when it is removed.
  - The place of an item is its `.lsd-api-signature`, as a section's is its heading.
  - `followed` is set by a click on an entry, by `hashchange`, and from the address when the page opens. It is cleared by `wheel`, `touchmove`, a `pointerdown` on the scroll bar (its target is the `html` element) and the keys that scroll (arrows, Page Up and Down, Home, End, space).
  - `scrollToShow` applies to `.lsd-toc-sidebar`, only where that scrolls itself.
- [ ] **Step 5:** `mise exec -- nur gen theme`, then `mise exec -- nur ci`. Expected: exit 0. Snapshots of pages without items differ in nothing but the scripts' hashes. Update README.md and the module docs in `lib.rs` (`page.toc`). Commit `feat: the table of contents follows the reader through API items`.
- [ ] **Step 6:** By eye, before the pull request for Tasks 5 to 7. In a scratch clone of lsdocs with `nur link` to the three branches (and to the language plugins, themselves linked to lsdocs-apidoc), build `lsdocs-plugin-sdk/api` and `lsdocs-apidoc-clang/api` with `--no-cache` into the scratch folder. Look at the Python, Rust and C++ pages in light and dark, 1400 and 375 wide, and with JavaScript off. Click an entry in the last screenful of the Rust page: its branch opens and stays. Attach screenshots for the user.
- [ ] **Step 7:** Before any pull request of this tier is opened: a fresh reviewer, on the most capable model, reviews the three branches together against the design and this plan. Act on its findings.

## Tier 2: the language plugins and the SDK's ports

After tier 1 is merged. Six pull requests, independent.

### Task 8: The language plugins take lsdocs-apidoc

- [ ] **Step 1:** In lsdocs-apidoc-clang, -lua, -python, -rust and -typescript: `mise exec -- nur bump`, then `mise exec -- nur test`. Expected: FAIL only where a test lists the declared nodes (apidoc-rust `tests.rs`, near line 849) or indexes an item's children.
- [ ] **Step 2:** Fix those as in Task 1. In each, one test `the_own_name_is_marked` on a method's or function's signature of that language: the range covers its name. Where the default finds the wrong word, override `signature_name`.
- [ ] **Step 3:** `mise exec -- nur ci` in each; apidoc-clang's tests also with libclang 10. Expected: exit 0. Commit `feat: mark the parts of an API item`; pull requests.

### Task 9: The ports of transform-toc (lsdocs-plugin-sdk)

**Interfaces:** Consumes Task 4's rules. The ports' `entries` gains the same third parameter, `marked`.

- [ ] **Step 1:** `tests/toc/items.json`: a list of cases `{"name", "depth", "children", "toc"}`, one for each of Task 4's tests on metadata, `toc` being what the Rust plugin writes (print it from Task 4's tests, don't write it by hand).
- [ ] **Step 2:** In each binding a test that runs the port's hook on every case and compares the metadata: `bindings/python/tests/test_toc_items.py`, `bindings/node/test/toc-items.test.js`, and in `bindings/lua/spec/plugin_spec.lua`. They need no `lsdocs` binary. Run `nur test python`, `nur test node` and `nur test lua`, at the same time. Expected: FAIL.
- [ ] **Step 3:** Implement in the three examples, their hooks reading `object_target` and `anchor` too. Rules the Rust plugin settled: a section without an id or a heading is left out as one too deep is, so the marked nodes in it are listed in its place, as are those in any other node (an admonition, a quote); a `name` or `kind` that is no string is left out; an empty `title` is a title. Add a case for each. Run again, and `nur test ports`. Expected: PASS; the sites are still the same byte for byte.
- [ ] **Step 4:** `mise exec -- nur ci`. Expected: exit 0. Commit `feat: the ports of transform-toc list marked nodes`; pull request.

## Tier 3: lsdocs

### Task 10: Everything together

- [ ] **Step 1:** `mise exec -- nur bump`. New test file `crates/cli/tests/api_output.rs`, gated on the plugins' features as `api_dialects.rs` is, on a project with a small Python package:
  - `a_page_of_items_only`: a page with one `py:function` and no heading has it in its table of contents.
  - `items_are_nested_in_the_toc`: `auto-module` with a class and a method: the entries nested, and each `href` the id of an `lsd-api-item` on the page.
  - `an_item_shown_twice`: one element with its id, one entry.
  - `types_in_signatures_link`: the `href` of a parameter's class in the signature, inside `lsd-api-signature`.
- [ ] **Step 2:** Run it. Expected: PASS. A failure is a gap in tier 1 or 2: fix it there first.
- [ ] **Step 3:** `mise exec -- nur test`. In `api_dialects.rs`, `api_groups.rs` and `build.rs`, change how an item is found (`<span id="` to the id on its `div`), not what is checked. `nur snapshots`; read every changed snapshot: only API items and the table of contents may differ.
- [ ] **Step 4:** `mise exec -- nur ci`. Expected: exit 0. Commit `feat: API pages show scope and list their items`; pull request with screenshots.
- [ ] **Step 5:** A fresh reviewer, on the most capable model, reviews what tiers 2 and 3 changed against the design and this plan. Act on its findings.

## Tier 4: lsdocs.github.io

### Task 11: The docs

- [ ] **Step 1:** `reference/html-markup.md`: "API items" with the design's markup, no `lsd-api-kind`; links in code blocks. `reference/document-tree.md`: the four node kinds with their attributes, and the `toc` attribute with an example for a plugin's own node. `guide/themes.md`: `name` and `kind` in `page.toc`, `level` only for headings. The plugins page: `depth` counts headings, items are listed whatever it is.
- [ ] **Step 2:** `grep -rn -i "signature" docs/content`: change both places that say HTML does not draw the links of types.
- [ ] **Step 3:** `mise exec -- nur ci`. Expected: exit 0, no warnings. Look at the changed pages in a browser. Commit `docs: the markup of API items, and nodes in the table of contents`; pull request.
- [ ] **Step 4:** Check lsdocs-render-html#59 and #60 and lsdocs-apidoc#108 and #109 against what was built, and correct their text where it no longer fits.
