# Icons and custom admonitions

## Intent

A writer should be able to put an icon in a sentence, and a site to have
admonitions of its own, with the icons of the packs lsdocs/redist-icons
publishes or with SVG files of the project. The theme's own icons come from
the same packs by the same names. Today the theme has ten icons drawn for it
and four brand marks, a page can have none, and an admonition's icon and
color can be changed only by writing CSS.

This is the third design of the series on the renderers. It closes
lsdocs-extras#8, lsdocs-extras#9, lsdocs-render-html#13 and the icon half of
lsdocs-render-html#16.

## Goals

- A role `ii` that draws an icon of a pack, or an SVG file, in a line of
  text.
- Every icon a site uses is once in one stylesheet, as a CSS variable.
- Settings that add kinds of admonitions, each with a directive, and that
  change the title, icon and color of kinds that exist.
- Admonitions that fold, with the option `:collapsible:`.
- All of it in reStructuredText and in Markdown (MyST).
- What later formats (LaTeX, PDF) need is in collections, not only in CSS.

## Non-goals

- Emoji shortcodes (lsdocs-extras#10), the Lucide pack (redist-icons#166),
  other names of icons (redist-icons#160).
- Icons with more than one color. An icon is a shape in the color of the
  text; a logo in color is an image.
- Markup in an admonition's title, which is plain text today. It gets an
  issue in lsdocs-doctree.
- Completing icon names in editors. It gets an issue in lsdocs-extras.

## Anti-goals

- The same SVG many times in a page, or icons in the output that no page
  uses.
- A build that needs the network for an icon.
- A page that shows an icon's name in a title, the navigation, the table of
  contents or the search results.

## Approaches

How icons get into HTML:

- **A. One stylesheet (chosen).** Each icon used is one CSS variable; the
  role writes only the variable's name. Pages stay small, and admonitions
  use the same variables. An icon has one color.
- **B. The SVG at each use.** Keeps colors and needs no CSS, but pages grow
  and admonitions need other markup.
- **C. A, with files in several colors shown as images.** Two kinds of
  output, and a guess at which files need the second. It can be added later
  without a change to what writers type.

Chosen by the user: A; the role's name `ii` and its syntax; that a pack is
the first part of the name; that files are relative to `lsdocs.toml`; that a
kind which exists already is an error without `override = true`; the meaning
of `:collapsible:`. The rest is the designer's, theirs to change.

## Icon names

An icon is written the same way in the role, in the settings of admonitions
and in the theme's settings:

| Written | Is |
|---|---|
| `material/library` | Material Design Icons (`material-design-icons-pack`) |
| `octicons/git-branch-16` | Octicons (`octicons-pack`), size included |
| `fontawesome/solid/star` | Font Awesome Free (`fontawesome-free-pack`), its group (`solid`, `regular`, `brands`) included |
| `simple/github` | Simple Icons (`simple-icons-pack`) |
| `docs/images/logo.svg` | A file: anything that ends in `.svg` (in any case). Relative to the directory of `lsdocs.toml`; an absolute path is taken as it is. |

The first part is the pack, the rest the icon's slug in it.

- An unknown pack or icon, or a file that is missing or is no SVG, is a
  warning: at the role, in the page; for a setting, naming the settings file
  and the key. The role then shows its text; an admonition keeps the icon it
  would have without the setting.
- A changed SVG file rebuilds what uses it, in `lsdocs serve` as well.

### The lookup crate

A new library crate, `lsdocs-icons`, in lsdocs/lsdocs-extras:
`find("material/library")` gives the SVG, its width and height (from the
`viewBox`), a title for people (the brand's or the label where the pack has
one, else the slug's words), and the pack's name, license and address, and the
icon's own license where it has one. It depends on the packs from crates.io.
Each pack is a feature, all on by default. Files are not its business. The
extras plugin and lsdocs-render-html use it; in the `lsdocs` executable the
packs are there once.

It is not in redist-icons, whose crates have the versions of their npm
packages, and whose own license is the GPL.

All four packs add 13.5 MB to an executable (54 MB today) and about 4.5 MB to
its download (20 MB today). All are on in `lsdocs`, so that every icon works
offline.

### Licenses

- Font Awesome's icons are CC-BY-4.0: they may be passed on with credit. The
  credit is a comment in its SVG files, but redist-icons reads the icons from
  a metadata file that has none. Its generator adds the comment to each of
  the pack's SVGs. That pack can be published only with the next version of
  the npm package, whose version it has, so `lsdocs-icons` adds the comment
  where it is missing.
- Simple Icons is CC0-1.0, but some 200 brands have a license of their own,
  12 of them for non-commercial use only (Sass, Vue.js, Tauri, ...). All are
  included, as in the pack; whether a site may show one is for the site to
  judge, and the docs say so.
- The stylesheet names each pack it has icons of in a comment, with its
  license and address, and each icon that has a license of its own.
- `cargo deny` refuses CC-BY-4.0, OFL-1.1 and CC0-1.0 today. Each repository
  that depends on the packs gets exceptions for those crates only.

## The role (lsdocs-extras)

``:ii:`material/library` `` in reStructuredText, ``{ii}`material/library` ``
in Markdown.

- An icon is decoration: screen readers pass over it. With a title, as other
  roles have one, it is read as that and shows it on hover:
  ``:ii:`written in Rust <fontawesome/brands/rust>` ``.
- The role becomes a `custom:icon` node, inline and without children, with
  the attributes `name` (as written), `variable` (the CSS variable), `ratio`
  (its width over its height) and `title`. Without children it adds no text to a page's title, the
  navigation, the table of contents or the search index.
- A label on a heading keeps the heading's text for links to it, taken
  before hooks run. When extras replaces a role in a heading, it takes the
  icon's name out of that text too.
- An id made from a heading with an icon has the icon's name in it, since
  ids are made before hooks run. A heading can be given an id.

## The stylesheet (lsdocs-extras)

- While a page is built, extras notes each icon it uses, with its SVG, size
  and license, in the collection `icons`; the icons of admonitions are in it if a page has such
  an admonition. A project hook reads the collection and writes one file,
  listed in `html-assets`, which every page links already.
- Its name has a hash of its contents, `_assets/icons.<hash>.css`, so a
  browser never shows a new page with an old stylesheet. When the set of
  icons changes, pages are rendered again, but not parsed again.
- A site that uses no icon and sets no admonitions gets no file.

```css
:root {
  --lsd-ii-material-library: url("data:image/svg+xml,...");
}
.lsd-admonition[data-kind="reading-list"] {
  --lsd-kind: #2b9b46;
  --lsd-kind-icon: var(--lsd-ii-material-library);
}
```

- A variable is `--lsd-ii-` and the name with every character that is not a
  letter, digit or `-` as `-`; a file's is its stem and a hash of its path.
  Two names never share a variable.
- Its rules win over both themes': they are in no cascade layer, and the
  file is linked after the theme's. render-html links a site's `extra_css`
  after the files of `html-assets`, so that a site has the last word.

In HTML the role is

```html
<span class="lsd-ii" style="--lsd-ii: var(--lsd-ii-material-library); --lsd-ii-ratio: 1" aria-hidden="true"></span>
```

and with a title `role="img" aria-label="..." title="..."` in place of
`aria-hidden`. The element's look is in the theme's stylesheet: the variable
as a mask over the color of the text, as high as the text and as wide as the
ratio says (Font Awesome's icons differ in width; CSS cannot read it from the
SVG), and in forced colors the system's text color. A file without a
`viewBox` has the ratio of its `width` and `height`, else 1. Both built-in themes have it.

## Admonitions

### The node

`admonition` gets a field `collapsible`: `"open"`, `"closed"`, or none for
one that does not fold. It is a new optional field of the document tree, and
so a new patch version of the protocol. A plugin built before it that
rewrites a page drops the field: the admonition then does not fold. A renderer that does not fold
shows the content.

### `:collapsible:`

| Written | It folds, and starts |
|---|---|
| `:collapsible: open` | open |
| `:collapsible: closed`, any other value, or none | closed |

In Sphinx no value means open, and another value is an error. The docs say
so.

The option is on every directive that makes an admonition: those of the
parsers, those of sphinx-addons (`seealso`, `todo`, `versionadded` and its
like) and those of the settings below.

### What the parsers lack

- **Markdown.** `{note}` and the others are unknown directives in Markdown
  today; only alerts (`> [!NOTE]`) make admonitions. parser-myst builds in
  `attention`, `caution`, `danger`, `error`, `hint`, `important`, `note`,
  `tip`, `warning` and `admonition`, as reStructuredText does.
- **`admonition` with `:class:`.** Its class is dropped today. The first
  class becomes the node's `kind`, in both markups: `:class: tip` looks like
  a tip, as in Sphinx, with the title that was written. Without a class the
  kind stays `admonition`; the class docutils makes from the title does not
  count.

### Settings (lsdocs-extras)

```toml
# .config/lsdocs/extras/settings.toml
[admonitions.reading-list]
title = "Reading list"
icon = "material/library"
color = "#2b9b46"

[admonitions.note]
override = true
icon = "docs/images/pencil.svg"
```

| Key | Default | Meaning |
|---|---|---|
| `title` | the name, its words capitalized | The title of an admonition that is given none. |
| `icon` | the theme's | An icon's name or a file. |
| `color` | the theme's | A hex color, `rgb(...)`, or a CSS color name. It is checked, since other formats need to read it. |
| `override` | `false` | The kind exists already: change it. |

The table's name is the kind and the directive: lower-case letters, digits,
`-` and `_`. An empty table is enough for a kind the theme has colors for but
no directive makes, such as `bug` or `example`.

**Without `override`**, extras defines a directive of that name. If the name
is taken, by a parser or another plugin, the build fails at startup, as it
does today when two plugins define one directive. For the names of standard
and Sphinx admonitions extras says so itself, whichever parsers are used, and
names the setting: "admonition `note` exists already; set `override = true`
to change it". The directive takes an optional title as its argument, the
options `collapsible`, `class` and `name`, and content.

**With `override = true`**, extras defines no directive: the one that exists
keeps its syntax and its meaning (`note`'s first line stays content, `todo`
stays in the todo list), and every admonition of the kind gets the title,
icon and color, however it was written, alerts included. If nothing makes
that kind, the setting has no effect.

`title` applies where the author wrote none. The titles of `versionadded` and
its like hold the version, so `title` does nothing to them. sphinx-addons
leaves out the titles of `seealso` and `todo`, and apidoc those of the notes
and deprecations in doc comments that are only the kind's name; the renderer
gives them ("See also", "Todo"), so that a setting can.

The kinds that pages use are in a collection, `admonition-kinds` (`kind`,
`title`, the icon's variable, `color`), which the stylesheet is made from and later formats can read.

### In HTML

One that folds is `<details class="lsd-admonition" data-kind="...">`, with
`open` if it starts so, and its title a `<summary
class="lsd-admonition-title">`; others are as today. Folding needs no script.
The `default` theme shows a chevron at the end of the title, which turns.
Printed, all are open. The `plain` theme uses the browser's own marker, and
gets the settings' colors for its edge.

## The theme (lsdocs-render-html)

- Templates get a function `pack_icon(name)`, the SVG of an icon of a pack,
  in place: a theme's own icons are few, once per page, and known only when a
  page is drawn. Theme authors can use it; a file is
  `asset()`'s business.
- `social` takes the names above as `icon`: `{ icon = "simple/mastodon",
  link = "..." }`. The five generic names stay, as do paths and URLs of
  images. A new key `title` is what screen readers say and what shows on
  hover; without it, the icon's title ("Mastodon"). An unknown name with a pack's prefix is an error that names the
  setting.
- The four brand marks come from the pack. The theme's own line icons
  (menu, chevron, ...) and those of admonitions stay: they are one style.

## Docs

- `guide/writing.md`: icons, the admonition directives, `:collapsible:`.
- `plugins/index.md`: extras' settings; parser-myst's and sphinx-addons'
  directives.
- `guide/themes.md`: `social`, `pack_icon`.
- `reference/html-markup.md`, `reference/document-tree.md`: the icon's markup,
  `<details>`, `collapsible`.
- A page or section with the packs, their licenses and where to look icons
  up.

## Testing

- `lsdocs-icons`: a name of each pack, unknown packs and icons, features off.
  redist-icons: each Font Awesome SVG has its comment.
- extras, through both parsers: the role with and without a title; unknown
  names; a file, a missing file, one that is no SVG; two names that would
  make one variable; one icon on two pages is in the stylesheet once; no
  icons, no file; an unchanged build writes the same bytes.
- Settings: a new kind; a taken name without `override`; `override` for a
  parser's, a sphinx-addons', an alert's and a doc comment's admonition; a bad
  color.
- Parsers: each directive; `:class:`; every value of `:collapsible:`.
- render-html, by snapshot: icons, both forms of folding, `social`.
- End to end in lsdocs: an icon in a paragraph, a heading and a doc comment;
  the heading's title in the navigation, and in a reference to its label,
  without the icon's name; a changed
  SVG file in an incremental build.
- In a browser: light, dark and forced colors; widths of Font Awesome's
  icons; folding by keyboard; print. The size of lsdocs before and after.

## Order of the work

1. redist-icons (the comments); lsdocs-doctree (`collapsible`) and then
   lsdocs-protocol, whose schemas are made from it.
2. lsdocs-plugin-sdk: the new field, and hooks declared from a plugin's
   settings (lsdocs-plugin-sdk#47). A hook reads directives by name, and
   those of the settings are not known before.
3. lsdocs-rst and lsdocs-markdown; then lsdocs-sphinx-addons, lsdocs-apidoc
   (which does not compile with the new field as it is) and lsdocs-extras,
   with `lsdocs-icons`.
4. lsdocs-render-html, which uses `lsdocs-icons`.
5. lsdocs, then the docs.

## Left to the builder

- Which hooks and priorities extras uses, so that sphinx-addons' admonitions
  and doc comments are covered.
- How `lsdocs-icons` reads a `viewBox`, and how the SVG is escaped in CSS.
- Whether parser-rst or the reStructuredText crate below it adds
  `:collapsible:`, which docutils does not have.
