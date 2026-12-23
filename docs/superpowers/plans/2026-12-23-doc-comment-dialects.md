# Doxygen and JSDoc doc comments: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Doc comments written for Doxygen, JSDoc or TSDoc are read as their dialect defines them: section tags by `doc_style`, markup in the text by a preset of parser-myst.

**Architecture:** `Fragment.dialect_preset` names the preset; the host passes fragments on as they are. parser-myst has one module of shared rules (commands, inline tags) with a table per preset. lsdocs-apidoc replaces the style `tags` with `doxygen` and `jsdoc`, each a table of tags over one splitter, and sends the style's preset name with every doc comment. apidoc-clang and apidoc-typescript keep only references.

**Tech Stack:** Rust 2024, markdown-it-rs 0.7, lsdocs-protocol, lsdocs-plugin-sdk, nur tasks (`mise exec -- nur ci`).

**Spec:** `docs/superpowers/specs/2026-12-22-doc-comment-dialects-design.md` (lsdocs). Its tables are the tests' source: every row is tested.

## Global Constraints

- The field is `dialect_preset` (wire and Rust), an optional string. Presets: `doxygen`, `jsdoc`. An unknown name is ignored. The protocol becomes `0.9.1`.
- `DocStyle::Tags` is removed: `tags` is an unknown style, a settings error. No alias.
- `doc_format` keeps its meaning and its default (`md`).
- Every plugin accepts every `doc_style`; conventions are defaults.
- Nothing about doc comments in the doctree, the protocol's text beyond the field, or the host.
- No migration guides; docs never mention superseded designs. Breaking changes go in PR bodies.
- "project" is the input, "output" anything rendered, "site" only HTML websites. Comments and docs: ASCII only.
- Branch `feat/doc-comment-dialects` in each repo, from up-to-date `main`. Unmerged upstreams with `nur link ../<repo>`, undone with `nur unlink <repo>` (never bare). Don't commit Cargo.lock changes a link causes.
- One tier of PRs at a time; feature PRs wait for the user's review.
- No `expect()`; `panic!` and `unwrap()` in tests only. Commits: Conventional Commits, ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. PR bodies end with the Claude Code attribution line.

## Review Focus

- A Windows path, a regular expression or LaTeX in a Doxygen comment (`C:\code\bin`, `\d+`, `\frac`): commands the preset does not know, and known ones inside a word, stay as written. Test: Task 4 `backslashes_in_text_stay`.
- A comment of thousands of unclosed `\f$`, `{@code` or `\code`: linear time. Test: Task 5 `unclosed_openers_are_linear`.
- An email address, an npm scope or a decorator in a JSDoc comment (`me@example.com`, `@angular/core`, `@Injectable()` in a fence): text. Test: Task 7 `at_signs_that_are_no_tags`.
- A lint finding in body text after a `\param`: it still points at its line in the source. Test: Task 8 `body_after_a_section_is_located`.
- A doc comment in a project whose Markdown parser is parser-pulldown-cmark: it builds, reading plain Markdown. Test: Task 13 `dialects_without_their_parser`.

## Files

| Repo | File | Change |
|---|---|---|
| lsdocs-protocol | `crates/protocol/src/lib.rs`, `spec/wire.md`, `tools/gen/src/examples.rs`, generated schema and fixtures | the field |
| lsdocs-plugin-sdk | `crates/plugin-sdk/src/fragment.rs` | builds with it |
| lsdocs-rst | `crates/parser-rst/src/foreign.rs` | builds with it |
| lsdocs-markdown | `crates/parser-myst/src/plugins/dialect/{mod,doxygen,jsdoc}.rs` (new), `md.rs`, `lib.rs`, `convert.rs` | the presets |
| lsdocs-apidoc | `crates/apidoc/src/docstring/{mod,tags}.rs` (`docstring.rs` split: `tags.rs` holds the two tag styles) | the styles |
| lsdocs-apidoc | `crates/apidoc-plugin/src/{render,syntax,lib}.rs` | preset sent, new parts shown |
| lsdocs-apidoc-clang | `crates/apidoc-clang/src/{text,lib}.rs` | markup out |
| lsdocs-apidoc-typescript | `crates/apidoc-typescript/src/lib.rs` | default style |
| lsdocs | `crates/cli/tests/api_dialects.rs` (new) | end-to-end tests |
| lsdocs.github.io | `docs/content/plugins/index.md` | the docs |

---

## Tier 1: lsdocs-protocol

### Task 1: The fragment names a preset

**Interfaces:** Produces `Fragment { context: FragmentContext, dialect_preset: Option<String> }`, skipped when `None`; `PROTOCOL_VERSION = "0.9.1"`.

- [ ] **Step 1:** Extend the test `fragment_fields_are_optional`: a fragment `{}` has `dialect_preset == None`; `Fragment { dialect_preset: Some("doxygen".into()), ..Default::default() }` serializes to `{"context": "block", "dialect_preset": "doxygen"}`; one without it serializes without the key. Change `compatible_follows_the_caret_rule` to expect `"0.9.1"`.
- [ ] **Step 2:** `mise exec -- cargo test -p lsdocs-protocol`. Expected: FAIL to compile, no field `dialect_preset`.
- [ ] **Step 3:** Add the field, documented: "The preset of the parser's rules the text is written for, by a name the sender and the parser agree on (`doxygen`). A parser without it ignores it." Set the version. In `spec/wire.md`: the version at the top and in Versions (a line saying what 0.9.1 added), and the field under Fragments. Set it in the `host_parse_params` example of `tools/gen`.
- [ ] **Step 4:** `mise exec -- nur gen`, then `mise exec -- nur ci`. Expected: exit 0; the diff of `schema/` and `fixtures/` is the field and the version only.
- [ ] **Step 5:** Commit `feat: a fragment names a dialect preset (protocol 0.9.1)`; PR; wait for the merge.

## Tier 2: lsdocs-plugin-sdk

### Task 2: The SDK carries it

- [ ] **Step 1:** `cargo update -p lsdocs-protocol`. In `fragment.rs`'s tests add `finish_ignores_the_preset`: an inline fragment with `dialect_preset: Some("x".into())` still gives its one paragraph's children.
- [ ] **Step 2:** `cargo test -p lsdocs-plugin-sdk fragment`. Expected: FAIL to compile (the pattern in `finish` and the test's literal lack the field).
- [ ] **Step 3:** Match `Some(Fragment { context: FragmentContext::Inline, .. })` by reference; complete the literals. Look for a typed `Fragment` in `bindings/` and add the field where there is one.
- [ ] **Step 4:** `mise exec -- nur ci`, exit 0. Commit `feat: fragments with a dialect preset`; PR; wait.

## Tier 3: lsdocs-rst, lsdocs-markdown

Two PRs, independent of each other.

### Task 3: lsdocs-rst builds with the field

- [ ] **Step 1:** `cargo update -p lsdocs-protocol -p lsdocs-plugin-sdk`; add `..Fragment::default()` where `Fragment` is built.
- [ ] **Step 2:** Test `an_unknown_preset_changes_nothing`: a fragment parsed with `dialect_preset: Some("doxygen".into())` equals the same without.
- [ ] **Step 3:** `mise exec -- nur ci`, exit 0. Commit `chore: update lsdocs-protocol and lsdocs-plugin-sdk`; PR.

### Task 4: The presets, and Doxygen's inline commands (lsdocs-markdown)

**Interfaces:**
- Produces `dialect::Preset { Doxygen, Jsdoc }`, `Preset::named(&str) -> Option<Preset>`, `dialect::add(md: &mut MarkdownIt, preset: Preset)`; `md::parser(syntax: &Syntax, front_matter: bool, preset: Option<Preset>)`; `parse_text` gains the same last parameter, read from `params.fragment`.
- Produces for Tasks 5 and 6, in `dialect/mod.rs`: `command(text: &str, before: Option<char>) -> Option<(&str, usize)>` (the name after `\` or `@`, and where its argument starts; `@` not after a word character), `word(text: &str) -> &str` (one word without trailing punctuation, by apidoc-clang's `split_punct` rules), `inline_tag(text: &str) -> Option<(&str, &str, usize)>` (name, body, length; balanced braces).
- Node types where markdown-it-rs has none that fits; otherwise its own (`CodeInline`, `Em`, `Strong`, `Hardbreak`, `plugins::math::Math`), so `convert.rs` changes little.

- [ ] **Step 1:** Tests, through `parse_text` with `Some(Preset::Doxygen)`, asserting nodes and spans: `doxygen_inline_commands` (every inline row of the design's table, with `\` and with `@`; `Use \c foo, now` gives `Use `, code `foo`, `, now`), `doxygen_math` (`\f$x^2\f$`, `\f(x\f)` inline, `\f[y\f]` display), `doxygen_line_break` (`one\n two`, the two characters `\n` directly after a word: a line break; `\new` is no command), `backslashes_in_text_stay` (`C:\code\bin`, `\d+`, `\frac`, `me@example.com` unchanged), `commands_in_code_stay` (in a code span and in a fence), `no_preset_reads_no_commands` (each input above without a preset equals today's result).
- [ ] **Step 2:** `cargo test -p lsdocs-parser-myst dialect`. Expected: FAIL to compile, no `Preset`.
- [ ] **Step 3:** Implement. Two inline rules, markers `\` and `@`, registered `.before::<EscapeScanner>()`. A `\` command is not read after a word character, except `\n` and the closers and openers of `\f`, which follow text directly. An unclosed `\f$` is text.
- [ ] **Step 4:** Run the crate's tests. Expected: PASS. Commit `feat: a preset for Doxygen's inline commands`.

### Task 5: Doxygen's blocks

**Interfaces:** Consumes Task 4's `command`.

- [ ] **Step 1:** Tests: `doxygen_code_blocks` (`\code`, `\code{.py}`, `\code{cpp}`: languages none, `py`, `cpp`; `\verbatim`: `text`; directly after a paragraph line; blank lines and `\param` inside kept; unclosed runs to the end), `doxygen_numbered_lists` (`-# a`, `-# b`, an indented `-#` nested, a list item of two lines), `doxygen_li` (`\li a`, `\li b` is one bullet list; a blank line ends it; `\arg` the same), `unclosed_openers_are_linear` (20,000 of each of `\f$ `, `\f[ `, `\code\n` parse in under 2 seconds in a debug build).
- [ ] **Step 2:** Run; expected: FAIL, paragraphs where blocks are wanted.
- [ ] **Step 3:** Block rules before the paragraph rule, allowed to interrupt one, making markdown-it's `CodeFence`, `OrderedList` and `BulletList`. Unclosed inline openers are remembered as `math.rs` does with `NoCloser`.
- [ ] **Step 4:** Run; expected: PASS. Commit `feat: Doxygen's code blocks and lists`.

### Task 6: The JSDoc preset

- [ ] **Step 1:** Tests: `jsdoc_inline_tags` (`{@code a{b}c}` gives code `a{b}c`; `{@literal *x*}` the text `*x*`; `{@label X}` nothing; `{@other x}` as written; unclosed as written), `jsdoc_reads_no_doxygen` (`\c x` and `@param` unchanged), `roles_still_work` (`` {ref}`x` `` in both presets).
- [ ] **Step 2:** Run; expected: FAIL. Implement as an inline rule on `{` over `inline_tag`. Run; expected: PASS.
- [ ] **Step 3:** Document the presets in the crate's module docs. `mise exec -- nur ci`, exit 0. Commit `feat: a preset for JSDoc's inline tags`; PR (Tasks 4 to 6).

## Tier 4: lsdocs-apidoc

After both of tier 3: its tests build with lsdocs-parser-rst and lsdocs-parser-markdown.

### Task 7: The two styles

**Interfaces:** Produces
- `DocStyle::{Doxygen, Jsdoc}` (`"doxygen"`, `"jsdoc"`), `DocStyle::dialect_preset(self) -> Option<&'static str>`, and no `DocStyle::Tags`.
- `Docs.return_values: Vec<Entry>`, `Docs.default: Option<String>`, `Docs.body_parts: Vec<String>` (the body's consecutive parts, in order; empty when it is one); `Entry.direction: Option<String>` (`in`, `out`, `in, out`), `Entry.optional: bool`, `Entry.default: Option<String>`; `Docs.examples: Vec<Example>` with `Example { title: Option<String>, text: String, code: bool }`.

- [ ] **Step 1:** Split `docstring.rs`, tests with it, with no change in behavior. Run the tests, expected: PASS. Commit `refactor: docstring styles by file`.
- [ ] **Step 2:** Tests in `tags.rs`: `doxygen_tags` and `jsdoc_tags` (one case per row of the design's two tables, aliases included), and the differences: `where_a_tags_text_ends` (`note a`, blank, `b`: in `doxygen` the body is `b`, in `jsdoc` the note is both), `unknown_tags` (`\foo x` after a `\param` is that parameter's text; `@foo x` after a `@param` is a section `foo`), `blank_lines_in_code_end_nothing` (fence, `\code`, `\verbatim`), `tags_in_code_are_text` (sections and group tags), `par_without_a_title`, `examples` (fenced with a title line, fenced with `<caption>`, unfenced as code), `parameters` (`[in,out] buf`, `a,b`, `[name=a b]`, `{{a: string}} o`), `at_signs_that_are_no_tags`.
- [ ] **Step 3:** Run; expected: FAIL to compile. Implement: one splitter taking a table (`fn known(name) -> Option<Tag>`, whether a blank line ends a tag, which prefixes start one, what an unknown tag does). `take_groups` treats `\code` and `\verbatim` as code for `Doxygen`.
- [ ] **Step 4:** Run; expected: PASS. Commit `feat!: doc styles for Doxygen and JSDoc`.

### Task 8: Rendering them

**Interfaces:** Consumes Task 7's types. `PieceKey` gains the preset name, so the same text in two styles is parsed twice.

- [ ] **Step 1:** Tests in the plugin crate: `the_preset_is_sent` (the `host/parse` request has `fragment.dialect_preset` `doxygen`, `jsdoc`, and none for `google`), `new_parts_render` (terms `name (string, optional, default: x)` and `buf (in, out)`; "Return values" after "Returns"; "Default:"; an example's title; an unfenced example is a code block in `Language::code_language`), `references_in_types_and_see_also` (`@throws {@link E}` and `@see {@link x}` are roles with the text shown, no placeholder character in the output), `references_in_example_code_are_as_written`, `body_after_a_section_is_located` (a diagnostic in body text after a `\param` has that line's source span), `tags_is_no_style` (a settings error listing the styles).
- [ ] **Step 2:** Run; expected: FAIL. Implement: `origin` for the body locates each of `body_parts` and shifts the spans by the part's offset in the body; `entry_list` and "See also" pass tokens through `split_text`, example code through `as_written`; a parser error for a format is reported once.
- [ ] **Step 3:** Update the crate docs' settings table. `mise exec -- nur ci`, exit 0. Commit `feat: show what the dialects add`; PR (Tasks 7 and 8), its body naming the removed style.

## Tier 5: the language plugins

Two PRs.

### Task 9: apidoc-clang keeps references only

- [ ] **Step 1:** Change the tests of `convert` to the new contract: `\c`, `\p`, `\b`, `\e`, `\em`, `\a`, `\code` and `\verbatim` are left as written; `\ref`, `\link` and `#name` are nodes, except in `\code`, `\verbatim`, fences and code spans (`#include` in `\code` is text). Add `code_blocks_default_to_the_headers_language`: `Language::code_block` gives a block without a language `c` or `cpp` by domain, and leaves `text`.
- [ ] **Step 2:** Run; expected: FAIL. Implement; the default style is `DocStyle::Doxygen`. Remove `Builder::block` and what only it used.
- [ ] **Step 3:** README and crate docs; `mise exec -- nur ci` and, with `LSDOCS_BIN` built against the links, `nur api` with a clean result. Commit `feat!: leave Doxygen's markup to the parser`; PR.

### Task 10: apidoc-typescript defaults to `jsdoc`

- [ ] **Step 1:** Test: the default style is `DocStyle::Jsdoc`; an item whose comment has `@internal` is private still. Expected: FAIL on the first. Implement.
- [ ] **Step 2:** README and crate docs; `mise exec -- nur ci`, exit 0. Commit `feat!: read doc comments as JSDoc`; PR.

## Tier 6: lsdocs

### Task 11: Update everything

- [ ] **Step 1:** `cargo update` for lsdocs-protocol, lsdocs-plugin-sdk, lsdocs-rst's, lsdocs-markdown's and the apidoc crates. Complete the `Fragment` literals in `crates/runtime`. Extend the runtime's fragment test: `dialect_preset` reaches the parser.
- [ ] **Step 2:** `mise exec -- cargo test -p lsdocs-runtime`, PASS. Commit `chore: update the plugins`.

### Task 12: End to end

- [ ] **Step 1:** `crates/cli/tests/api_dialects.rs`, projects as in `api_groups.rs`: `doxygen_comment` and `jsdoc_comment`, each a page placing one function whose comment holds every fault the design lists under Today. Assert no `@`, no `\` and no placeholder character is left in the item's text; the parameter's description ends where it should; the list, the math, the default value and the example are elements of their own.
- [ ] **Step 2:** Check each fails with `main`'s Cargo.lock, and passes with the new one. Commit `test: Doxygen and JSDoc comments end to end`.

### Task 13: Without the parser

- [ ] **Step 1:** `dialects_without_their_parser`: the C++ project with `parser-pulldown-cmark` for `parser-myst` builds without a warning, and shows the section tags as sections. Expected: PASS at once (the parser ignores the field); if not, fix in the owning repo.
- [ ] **Step 2:** `mise exec -- nur ci`, exit 0. One fresh review of the whole change across repos (opus). Fix Critical and Important findings test-first. PR.

## Tier 7: lsdocs.github.io

### Task 14: The docs

- [ ] **Step 1:** In `docs/content/plugins/index.md`: the `doc_style` values and their tags (a table each, from the design), where a tag's text ends in each, the markup each preset reads and that parser-myst reads it, the group tags' styles, the defaults of the C/C++ and TypeScript plugins. In the parser-myst section: the presets. State the limits: an unfenced example with a line starting with a decorator; `{@inheritDoc}` is not read.
- [ ] **Step 2:** `nur ci` with `LSDOCS_BIN`, exit 0. Commit `docs: Doxygen and JSDoc doc comments`; PR after lsdocs merges.
