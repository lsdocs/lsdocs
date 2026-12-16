# Doctree cell spans, image sizing, sub/superscript Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The doctree carries table cell spans and stub cells, image and figure size and alignment, and sub/superscript; render-html draws them and parser-rst fills them in.

**Architecture:** New optional fields and two new core kinds in lsdocs-doctree; protocol regenerates schemas and fixtures; plugin-sdk picks up the new protocol; render-html and parser-rst build against it (`nur link` while the upstream PRs are open). One PR per repository, merged in dependency order.

**Tech Stack:** Rust, serde, nushell `nur` tasks.

**Spec:** `docs/superpowers/specs/2026-12-16-doctree-tables-images-inlines-design.md`

## Global Constraints

- Wire rules (lsdocs-protocol `spec/wire.md`): `snake_case` fields, optional fields omitted when empty/default, nodes tagged by `type`.
- Breaking wire changes are allowed (nothing published since v0.1.0).
- Comments and docs ASCII only; LF line endings; `nur ci` before each commit.
- Repositories depend on each other through git `main`: while a dependency's PR is open, build against it with `nur link ../<repo>`; after it merges, `nur bump` and drop the link before pushing (`check-git-deps` rejects a committed `[patch]`).

## Review Focus

- A cell spanning rows pushes later rows' cells right: column alignment and stub detection must count cells occupied from earlier rows (render-html test `alignment_skips_cells_spanned_from_above`; parser-rst test `stub_column_after_rowspan`).
- Image `:width:` with no unit (`200`) is pixels; `50%` stays a percentage; `:scale: 50` with `:width: 200px` gives `100px`, with `:width: 50%` gives `25%` (parser-rst test `image_size_and_scale`).
- `:scale:` without width or height: dropped (documented limitation), not an error.
- Figure `:align:` and image `:align:` take different sets (figure: left/center/right; image adds top/middle/bottom); a figure's alignment is not its image's.
- Documents without any new field serialize exactly as before (doctree test `defaults_are_omitted`).

---

### Task 1: lsdocs-doctree types

**Files:**
- Modify: `lsdocs-doctree/crates/doctree/src/lib.rs`, `lsdocs-doctree/README.md` (drop the three TODO items), `CHANGELOG` untouched (release-plz).

**Interfaces:**
- Produces:
  - `TableCell { span, colspan: u32 /*default 1, omitted when 1*/, rowspan: u32 /*same*/, header: bool /*omitted when false*/, children }`
  - `Image { span, url, alt, title, width: Option<String>, height: Option<String>, align: Option<ImageAlign> }`
  - `enum ImageAlign { Left, Center, Right, Top, Middle, Bottom }` (snake_case)
  - `Figure { span, id, width: Option<String>, align: Option<Align>, children }` (`Align::None` never written: `None` instead)
  - `Node::Subscript(Subscript { span, children })`, `Node::Superscript(Superscript { span, children })`, kind names `subscript`, `superscript`, in `kind()`, `span()`, `span_mut()`, `children()`, `children_mut()`, the `de` decoder and `plain_text`.

- [ ] **Step 1: Failing tests** in the `tests` module: `defaults_are_omitted` (a `TableCell`, `Image`, `Figure` with defaults serialize to the same JSON as before: no `colspan`, `rowspan`, `header`, `width`, `height`, `align`); `spans_and_sizes_round_trip` (`{"type":"table_cell","colspan":2,"rowspan":3,"header":true,"children":[]}`, `{"type":"image","url":"a.png","alt":"","width":"200px","height":"50%","align":"middle"}`, `{"type":"figure","width":"60%","align":"center","children":[]}` decode and re-encode unchanged); `sub_and_superscript` (`{"type":"subscript","children":[{"type":"text","value":"2"}]}` decodes, `kind()` is `subscript`, `plain_text` is `2`; likewise `superscript`).
- [ ] **Step 2:** `cargo test -p lsdocs-doctree` fails (unknown fields/variants).
- [ ] **Step 3:** Implement the fields and kinds above with `node_struct!`; `colspan`/`rowspan` use a `fn one() -> u32` default and `skip_serializing_if = "is_one"`.
- [ ] **Step 4:** `nur ci` passes.
- [ ] **Step 5:** Commit `feat!: table cell spans and header cells, image and figure size and alignment, sub/superscript` (closes doctree#8, #9, #10), push, PR.

### Task 2: lsdocs-protocol schemas and fixtures

**Files:** `lsdocs-protocol/schema/doctree/*`, `fixtures/doctree/*` (generated), the fixture source that lists sample nodes if `nur gen` takes them from one (add a cell with spans, a sized image, a figure with width, a subscript).

- [ ] **Step 1:** From a fresh branch off `main`: `nur link ../lsdocs-doctree`, `nur gen`.
- [ ] **Step 2:** Review the schema diff: new properties and the two kinds, nothing else.
- [ ] **Step 3:** `nur ci` passes (fixtures decode with nushell's reader).
- [ ] **Step 4:** Commit `feat!: doctree cell spans, image sizing, sub/superscript`, PR noting it depends on the doctree PR.

### Task 3: lsdocs-plugin-sdk bump

- [ ] **Step 1:** `nur link ../lsdocs-protocol`; `cargo build` and `nur ci` (exhaustive matches over `Node` fail to compile here if any: add the two kinds where they list kinds).
- [ ] **Step 2:** Commit only if code changed; otherwise the bump lands after Task 2 merges (`nur bump`).

### Task 4: render-html

**Files:** `lsdocs-render-html/crates/render-html/src/body.rs`, `search.rs`, the theme CSS that styles alignment classes.

**Interfaces:** consumes Task 1's types.

- [ ] **Step 1: Failing tests** in `body.rs` tests: `cell_spans` (cell with `colspan: 2`, `rowspan: 2` renders `<td colspan="2" rowspan="2">`); `alignment_skips_cells_spanned_from_above` (table `align: [left, center, right]`, row 1 cell 1 `rowspan: 2`; row 2's first cell gets `text-align: center`); `stub_cells` (body cell `header: true` renders `<th scope="row">`); `image_size_and_align` (`width: "200px"`, `align: center` renders `<img ... style="width: 200px" class="align-center">`); `figure_width_and_align` (`<figure class="align-right" style="width: 60%">`); `sub_and_sup` (`<sub>2</sub>`, `<sup>n</sup>`); `inline_custom_classes` (custom inline `classes: ["red"]` renders `class="lsd-inline red"`).
- [ ] **Step 2:** Run, expect failures.
- [ ] **Step 3:** Implement: a column cursor per row that skips columns still occupied by earlier rowspans; `classes` attribute (array of strings) appended in the inline custom branch; `search.rs` takes the text of `subscript`/`superscript`; theme CSS for `align-left|center|right` (float/centre) and `align-top|middle|bottom` (vertical-align).
- [ ] **Step 4:** `nur ci` (with `nur link ../lsdocs-plugin-sdk` until the chain merges).
- [ ] **Step 5:** Commit `feat: cell spans, stub cells, image and figure sizing, sub/superscript`, PR.

### Task 5: parser-rst

**Files:** `lsdocs-rst/crates/parser-rst/src/convert.rs`, `src/tests.rs`, `lsdocs-rst/README.md`.

- [ ] **Step 1: Failing tests** in `tests.rs`: `table_spans` (a grid table with a cell spanning two columns and one spanning two rows gives `colspan: 2` / `rowspan: 2`); `stub_column_after_rowspan` (`list-table` with `:stub-columns: 1` whose first column cell spans two rows: both rows' first occupied cell is the stub, the second row's first cell is not `header`); `image_size_and_scale` (values in Review Focus; `:align: middle` gives `ImageAlign::Middle`); `figure_width_and_align` (`:figwidth: 60%`, `:align: right`); `inline_semantics` (`:sub:`, `:sup:` give the core kinds; `:abbreviation:` and `:acronym:` give custom inline `abbreviation`/`acronym` with `html_tag: abbr`; `:title-reference:` gives custom `title_reference` with `html_tag: cite`; a custom role with `:class: red` gives custom `inline` with `classes: ["red"]`, `html_tag: span`).
- [ ] **Step 2:** Run, expect failures.
- [ ] **Step 3:** Implement in `convert.rs`: `table()` keeps per-tgroup `colspec` `stub` flags and an occupancy grid (`morecols`/`morerows` from entry attrs, `colspan = morecols + 1`); `image()` reads `width`/`height` (bare number + `px`), applies `scale` to both (number times scale/100, unit kept, rounded as docutils' writer: integer when whole), `align`; `figure()` reads `width`, `align`; `inline()` maps `Subscript`/`Superscript` to core kinds and the others to inline customs (stop mapping `TitleReference` to emphasis).
- [ ] **Step 4:** README: drop the parser-rst TODO items for inline semantics, cell spans and image sizing; add under limitations "`:scale:` without `:width:` or `:height:` is dropped (the image's size is not read)"; drop the `TargetNotes` upstream item (rst#24 closed as not planned).
- [ ] **Step 5:** `nur ci` (with links), commit `feat(parser-rst): keep cell spans, image sizing and inline semantics` closing rst#25, #26, #27, PR.

### Task 6: docs site and follow-up

- [ ] **Step 1:** `lsdocs.github.io/docs/content/reference/document-tree.md`: `table_cell` gains `colspan`, `rowspan`, `header`; `image` gains `width`, `height`, `align`; `figure` gains `width`, `align`; new inline rows `subscript`, `superscript`; under custom nodes, the inline customs parser-rst writes. Branch off `origin/main`, PR.
- [ ] **Step 2:** Open an issue in lsdocs-markdown: "parser-myst: image and figure size and alignment; sub/superscript", listing MyST `{image}`/`{figure}` `:width:`, `:height:`, `:scale:`, `:align:`, `{sub}`/`{sup}` roles, and Markdown `~x~`/`^x^` (pulldown-cmark's superscript/subscript options), each now with a place in the doctree.
