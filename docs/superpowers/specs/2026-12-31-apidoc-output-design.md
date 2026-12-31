# API output: indentation, and items in the table of contents

## Intent

A reader of a long API page should see at a glance what belongs to what,
and get around by name. sphinx-immaterial does this well: a signature is a
bar across its scope, everything said about it is indented below, members
included, and the page's table of contents lists every item.

lsdocs' pages nest members already, but the signature is indented with its
documentation, so it does not stand out as the parent. The table of
contents lists headings only, and items have none: the plugin SDK's Rust
page shows 284 items and has no table of contents.

This is the first of a series on the renderers. The others get designs of
their own, in this order: the navigation drawer; icons (redist-icons,
inline icons, admonitions); Sass; choosing a render format, LaTeX and PDF;
social cards; a theme built like mdBook's output.

## Goals

- An item's documentation and members are indented below its signature, at
  every depth.
- Items are in the page's table of contents, nested, by name only, each
  with a small badge for its kind.
- With JavaScript, only the branch being read is open. Without it,
  everything is.
- Types in signatures link to their documentation. The links are in the
  document tree since December 2026; HTML pages do not draw them yet.
- The document tree says what an item's parts are, so that LaTeX, PDF and
  third-party renderers do not have to work it out.

## Non-goals

- The drawer (next design; lsdocs-render-html#59). On small screens the table of contents stays
  where it is now, below the navigation in the drawer.
- Parameters, "Returns" and the like in the table of contents.
- One parameter per line in long signatures: that needs each language's
  formatter (lsdocs-apidoc#108). They wrap instead.
- Search results that lead to items (lsdocs-render-html#60), tooltips
  (lsdocs-render-html#56), links to the source (lsdocs-apidoc#109).
- A setting that keeps items out of the table of contents.
- The inline table of contents (`inline = true`): headings only, as now.

## Anti-goals

- Headings for items. A heading in an API page is one the author wrote.
- Knowledge of any language in transform-toc, or of API items: it lists
  what is marked for it.
- A renderer guessing which code block is a signature.
- A changed table of contents on pages without API items.

## Approaches

- **A. Marked in the document tree (chosen).** apidoc marks each item's
  parts, name and kind; transform-toc and every renderer read them. Work
  in several repositories, but no protocol change, and LaTeX and PDF get
  the structure and their bookmarks from it.
- **B. In render-html only.** One repository, but it must guess which code
  blocks are signatures, wrongly for overloads with documentation of their
  own, and each later renderer repeats it.
- **C. Items as sections with a hidden heading.** transform-toc hardly
  changes, but headings end at level 6, items nest four deep already, and
  it undoes the decision that items have no headings.

Chosen by the user: A. Also theirs: the look of sphinx-immaterial, names
only in the table of contents, and that it follows the reader when there
is JavaScript. The rest below is the designer's, theirs to change.

## The document tree (lsdocs-apidoc)

An `api-item`, placed by an auto directive or described by hand
(`py:function`), holds, in order:

1. its `object_target`, if links go to this showing (as now);
2. one or more `api-signature`, each followed by an `api-body` if there is
   anything below it;

all `custom` nodes:

| Kind | Holds | Attributes |
|---|---|---|
| `api-item` | the above | `item_kind`, `scope` and `domain` as now; new: `name`, the qualified name as its language writes it (`geo::Point`) |
| `api-signature` | one `code_block`: one signature, or several that share the documentation below | `names`: byte ranges `[start, end)` of the item's own name in the code, one per signature it was found in |
| `api-body` | documentation, re-export line, summary, members' `api-item`s | |
| `api-field` | a titled part of the documentation: its title (the paragraph there is now), then its content | `name`: `parameters`, `type-parameters`, `returns`, `return-values`, `yields`, `raises`, `attributes`, `examples`, `see-also`, or `section` for one with a title of its own |

- What comes after the last signature's documentation (re-export line,
  summary, members) is in that signature's body. Overloads that each have
  documentation have a body each.
- Admonitions among the documentation (deprecated, note) are not fields.
  Headings a doc comment has stay sections, inside the body.
- `names`: the first whole-word occurrence of the last part of the item's
  path that is outside the signature's links. If there is none, no range.
  A language can override how it is found.
- The kinds are declared as overrides, as `api-item` is, so that several
  language plugins can be used together.

### The `toc` attribute

Any `custom` block node may ask to be listed:

```json
{ "toc": { "title": "Point", "name": "geo::Point", "kind": "struct" } }
```

`title` is required; `name` (the full name) and `kind` (what it is, for a
badge) are not. Its anchor is that of its first child, which must be an
`object_target` or `anchor`: the attribute holds no id, as that would be
a second copy to keep in step.

apidoc sets it on every `api-item` with an `object_target`, modules
included:

- `title` is what a summary calls the item (`Renderer::name_in`), relative
  to the item it is shown in: `push`, but `Stack<Square>::push` when that
  is listed under `Stack`, next to `Stack::push`. An item that is in no
  other on the page is named relative to its own parent: `Point`.
- A second showing of an item (`noindex`, or not the one links go to) has
  no target, so it is not listed; what it holds is, in its place.

## The table of contents (lsdocs-transform-toc)

`toc` metadata stays a tree of `{id, title, level, children}`. An entry
for a marked node has no `level`, and has `name` and `kind` if given.

- A marked node is listed where it is, among the sections beside it, in
  document order. Sections and marked nodes inside it are its children.
- A marked node without an anchor or a title is treated as any other
  custom node: what is in it is listed in its place.
- The hook also reads `object_target` and `anchor`: the host sends it only
  pages with a node kind it reads, and a page of items may have no
  heading. A marked node always has one of the two.
- `depth` is about headings only. A section too deep for it is left out,
  and the marked nodes in it are listed in its place. Today everything in
  such a section is left out; its subsections still are, being deeper yet.
- The rule for the page title (a first section of level 1 is left out)
  is unchanged. A marked node is never the page title.
- The inline list is built from sections only, as now: on a page without
  marked nodes both outputs are the same as before, byte for byte.

The Python, Node.js and Lua ports in lsdocs-plugin-sdk follow, with a
marked node in the page their tests compare.

## HTML (lsdocs-render-html)

```html
<div class="lsd-api-item" id="cpp.geo.Point" data-kind="struct" data-scope="geo::Point">
<div class="lsd-api-signature"><pre class="highlight"><code class="language-cpp">...<span class="lsd-api-name">Point</span>...</code></pre>
<a class="lsd-anchor" href="#cpp.geo.Point" aria-label="Link to this item">#</a></div>
<div class="lsd-api-body">
...
<div class="lsd-api-field" data-name="parameters">...</div>
<div class="lsd-api-item" ...>...</div>
</div>
</div>
```

- The id is on the item instead of an empty `span`, so `:target` can style
  it. Only the first signature gets the link to itself, and only if the
  item has an id.
- `data-scope` is documented but was never written: apidoc sends `scope`
  as a list, and the renderer expects text. It is now the item's `name`.
- A signature is no `figure.lsd-code` and has no copy button.
- An `api-item` whose signature is not marked (another plugin's) is drawn
  as its children, as now.

### Links in code

For every code block with `children`, signatures or not: if the text of
the children equals the text of the highlighted code, its links are put
into the highlighted HTML at their places. If not, the children are shown,
without highlighting. Names (`names`) are marked the same way. A link or
name that crosses the highlighter's spans closes and reopens them, so the
HTML stays well formed.

transform-highlight does not change: it keeps the code block as the child
of the node holding its HTML.

### Look (default theme)

- The signature is a bar as wide as its scope: the code background, name
  in bold, no border on the left. It wraps, further lines indented.
- The body is indented by one step (`--lsd-api-indent`, 1.5rem; 0.75rem
  below 60em, where four levels must still fit a phone).
- Every body is indented, a module's too: a page may show several modules
  in a row, and nothing else would say which one an item is in.
- A field's title is bold and its content is indented one step. A
  parameter's name is in code style, its description indented below it.
- The item a link led to has its signature bar marked in the accent color.
- Type links in signatures keep their token's color, and are underlined
  and in the accent color when hovered or focused.

The `plain` theme gets the indentation and the bar, nothing else.

### Table of contents (default theme)

- Each entry with a `kind` has a badge before its title: one letter in a
  small square, the kind as its `title` and accessible name. The link's
  `title` is the full `name`. The theme's template maps kinds to these, as
  sphinx-immaterial does, with its four color groups:

| Group | Kinds |
|---|---|
| data | class C, struct S, union U, interface I, trait T, enum E, variant e |
| procedure | function F, method M, constructor M, macro D |
| alias | field A, property P, constant V, variable V, type alias T |
| other | anything else, modules included: its first letter, in upper case |

- `<lsd-toc>` follows the reader. A nested list with API items in it is
  shown only if its entry is the current one or above the current one.
  Lists of headings alone are always shown, so other pages do not change.
  The top list is always shown. So is the list below its entry if it has
  only one: a page about one module starts with that module's items.
- The script adds the class that turns this on, so without it everything
  is shown.
- For an item, being read starts at its signature, as it does at the
  heading for a section.
- The current entry is kept in view by scrolling the sidebar itself, never
  the page.
- Following a link in the table of contents makes its entry the current
  one until the reader scrolls. Otherwise an item in the last screenful
  would lose to the rule that the last entry is current at the end of the
  page, which would close the branch just clicked.

The `plain` theme lists the items in its menu, all open, without badges.

## Documentation (lsdocs.github.io)

- `reference/html-markup.md`: "API items" rewritten to the markup above
  (its `lsd-api-kind` heading is gone); links in code.
- `reference/document-tree.md`: the custom nodes and the `toc` attribute,
  so that any plugin can have its nodes listed.
- `guide/themes.md`: `kind` and `name` in `page.toc`; `level` is missing
  for items.
- The two places that say HTML does not draw type links.
- transform-toc's settings: what `depth` does with items.

## Testing

- lsdocs-apidoc: the shape for one signature, shared overloads, overloads
  with documentation each, members, a hand-written item, a second
  showing, several modules, a member of a specialization; `names` with a type of the same name in a link.
- transform-toc: items below sections, sections inside items, an item in a
  section below `depth`, a node without an anchor. A page with items only is tested in
  lsdocs, through the host, which decides what the hook is sent.
- render-html: links and names across spans, unequal texts, escaping
  (`<`, `&`); snapshots of both themes; the following rule as a function
  tested with node, as `currentSection` is, with a followed link near the
  end of the page.
- lsdocs: the end-to-end snapshots.
- By eye, in light and dark, wide and phone width: the SDK's Python and
  Rust pages and lsdocs-apidoc-clang's C++ page.

## Order of work

One tier of pull requests at a time; the next after its upstreams merge.

1. lsdocs-apidoc, lsdocs-transform-toc and lsdocs-render-html: none needs
   another to build or pass its tests.
2. The language plugins (apidoc-clang, -lua, -python, -rust, -typescript)
   take the new lsdocs-apidoc; lsdocs-plugin-sdk ports the new
   transform-toc.
3. lsdocs takes them all at once, with new snapshots, so no build of
   lsdocs has half of it.
4. lsdocs.github.io.

## Left to the builder

- Exact colors, sizes and spacing of the badges and the bar.
- How the links are put into the highlighted HTML.
- How the ports share the new test page.
- Function and CSS class names not given here.
