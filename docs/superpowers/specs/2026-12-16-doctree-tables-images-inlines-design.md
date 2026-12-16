# Doctree: cell spans, image sizing, sub/superscript

Issues: lsdocs-doctree#8, #9, #10; lsdocs-rst#26, #27, #25.

## Intent

parser-rst drops what docutils keeps: table cell spans and stub columns,
image and figure size and alignment, and inline semantics (subscript,
superscript, abbreviations, title references, classed spans). The
document tree gains what it needs to carry them, render-html draws them,
and parser-rst fills them in.

## Goals, non-goals

- Goals: the fields and kinds below in lsdocs-doctree; protocol schemas
  and fixtures regenerated; render-html renders them; parser-rst sets
  them (closing lsdocs-rst#25-27).
- Non-goals: MyST's `{image}` / `{figure}` sizing and alignment and
  Markdown sub/superscript syntax (follow-up issue in lsdocs-markdown);
  other renderers.
- Breaking wire changes are fine: nothing is published since v0.1.0.

## Approaches (for #10)

- Core `subscript` / `superscript` kinds, the rest as inline `custom`
  nodes (pandoc's split). **Picked**: sub/sup exist in nearly every
  format; the rest is styling.
- Everything through the inline `custom` convention: no wire change,
  but every non-HTML renderer must read `html_tag`.

## Design

- `TableCell`: `colspan`, `rowspan` (`u32`, omitted when 1), `header:
  bool` (omitted when false; a header cell outside a header row, i.e. a
  stub column, drawn `th`).
- `Image`: `width`, `height` (CSS lengths as strings; parser-rst writes
  a bare number as `px`), `align` (new `ImageAlign`: `left`, `center`,
  `right`, `top`, `middle`, `bottom`). parser-rst folds `:scale:` into
  width and height (as docutils' HTML writer does).
- `Figure`: `width` (from `figwidth`), `align` (`Align`: left, center,
  right).
- New core kinds `subscript`, `superscript` (`children`).
- Inline custom nodes from parser-rst (`inline: true`): `abbreviation`
  and `acronym` (`html_tag: abbr`), `title_reference` (`cite`), `inline`
  with classes (`span`, `classes` attribute).
- render-html: `colspan`/`rowspan` attributes; column alignment by
  column position (counting spans and cells spanned from earlier rows);
  stub cells as `th scope="row"`; image `width`/`height` as style,
  `align` as a class; figure width as style and align as class;
  `sub`/`sup`; inline custom `classes` added to the class attribute.

## Left to the builder

Exact class names, rendering of alignment classes in themes' CSS, how
render-html's search text treats the new kinds (their text).
