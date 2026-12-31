# Navigation menu: sliding tiers

## Intent

On a phone the menu is how a reader gets around: to another page, or to
another part of this one. Today it is one flat list with everything open,
the page's own contents are below all of it, and on tablets it is only as
high as what is in it. It should show one list at a time, start where the
reader is, and always say what a tap will do: go to a page, or show what
is below.

This is the second design of the series on the renderers, after the API
output (2026-12-31-apidoc-output-design.md). It closes
lsdocs-render-html#59.

## Goals

- The menu is as high as the screen at every width at which it is a menu.
- One tier at a time, sliding, opened and closed by hidden checkboxes: it
  works without JavaScript.
- A section with a page of its own and a group of pages that has only a
  title are told apart, and act differently.
- The captions of toctrees are titles of groups in the navigation.
- The page's contents are a tier of the menu on phones, and with a setting
  part of the navigation at every width.
- A setting to title the page's contents with the page's title.

## Non-goals

- Folding sections in the sidebar of wide screens. It stays as it is, all
  open.
- Navigation tabs (lsdocs-render-html#20), instant navigation
  (lsdocs-render-html#19).
- Titles of their own and web links of toctree entries in the navigation
  (lsdocs-sphinx-addons#52).
- Tiers in the `plain` theme. It shows the groups' titles, as it shows
  those of directories.

## Anti-goals

- A row whose tap does something other than it looks like. In
  sphinx-immaterial a caption and a landing page look the same.
- The page's contents twice in the HTML: an API page lists hundreds of
  items.
- A menu that opens at the top of the site when the reader is deep in it.

## Approaches

- **A. Sliding tiers (chosen).** One list fills the menu, with a bar to go
  back. Long lists of API items get the whole screen. One level is seen at
  a time.
- **B. A tree that folds in place.** Keeps the overview, but deep levels
  get narrow on a phone, and an API page's contents make the list very
  long.

Chosen by the user: A; hidden checkboxes; that a landing page's row goes
to the page, with a glyph like a chevron to show its siblings, and a
caption's row shows its pages; the page's contents in the menu, automatic
on phones and a setting on desktops; the page's title over the contents as
a setting. The rest is the designer's, theirs to change.

## The data

### Captions (lsdocs-transform-nav, lsdocs-sphinx-addons)

`nav_children` is a list of pages. An entry may now also be a group:

```yaml
nav_children:
  - intro.md
  - title: Guide
    children: [guide/install.md, guide/themes.md]
```

- `title` and `children` are both required; `children` takes the same
  entries, groups included. An entry that is neither a path nor such a
  group is ignored, as one that is no string is now.
- transform-nav makes a group an item with a `title` and `children` and no
  `source` or `url`, which is what a directory without an `index` page is
  already. Themes need nothing new to show it.
- A page is listed once, where it is first named, in a group or not. A
  group none of whose pages are listed is left out.
- A group has no place among the previous and next pages.
- sphinx-addons writes a group for each toctree with a `:caption:`, in the
  order of the toctrees, hidden ones included; the pages of one without a
  caption stay in the list itself. Two toctrees with the same caption are
  two groups. An empty caption is none.

As now, the navigation follows these lists only if the root `index` page
has one, and a page's own `nav_children` wins over its toctrees.

## The menu (lsdocs-render-html, `default` theme)

"The menu" is what the header's button opens: below 76.25em. Its width and
the button stay as they are.

### Rows

| The item | Its row |
|---|---|
| A page with nothing below it | A link to the page. |
| A section with a page (a landing page) | A link to the page, and at the end, apart from it, a button with a chevron, which opens the section's tier. |
| A group without a page (a caption, a directory without an `index`) | One button as wide as the row, its chevron at the end, which opens the group's tier. |
| The current page, if its contents are in the menu | As above, and a button with a list icon, which opens the page's contents. |

A chevron's button is at least 44 by 44 CSS pixels, with a line between it
and the link.

### Tiers

```
+----------------------+   +----------------------+   +----------------------+
| Project              |   | <-  Guide            |   | <-  On this page     |
+----------------------+   +----------------------+   +----------------------+
| Home                 |   | Install              |   | Choosing a theme     |
| Guide           | >  |   | Themes          | =  |   | Settings             |
| REFERENCE         >  |   | Versions             |   | Writing a theme      |
+----------------------+   +----------------------+   +----------------------+
  Guide has a page,          its arrow goes back,      the current page's
  Reference is a caption     "Guide" to the page       contents
```

- A tier has a bar with an arrow back and its title, then its list, which
  scrolls under the bar. The first tier's bar is the site's title.
- In the bar of a landing page's tier the title is a link to that page. In
  that of a group, and of the page's contents, the whole bar goes back.
- The menu opens at the tier that holds the current page. If the current
  page is a landing page, at its own tier: its title in the bar is marked
  as the current page, and the button for its contents is at the bar's end.
- If the current page is not in the navigation, the menu opens at the first
  tier, which has a row for the page before the others, if it has contents.
  If there is no navigation at all, the menu is the page's contents, as now.
- What is in a tier that is not shown cannot be reached by keyboard or
  screen reader.
- The menu opens as described when a page is loaded. On that page it then
  stays as the reader left it, closed and opened again or not. Only the
  tiers within the page's contents follow the reader, with JavaScript.
- Tiers slide as the menu does, and do not with reduced motion.

### Checkboxes

Each tier but the first has one hidden checkbox; the chevron or row that
opens it and the arrow that goes back are its labels. The checkbox is what
the keyboard reaches and a screen reader names, so its name is right in both
states: what it shows, checked while it does ("Pages in Guide"). While its
tier is shown it is still reachable, right before what is in the tier; those
of the tiers above are not. The focus stays on it as the tier opens and
closes, and is drawn around whichever label is to be seen. The template
checks those of the tiers the current page is in, so nothing needs a script.
Browsers that keep the state of forms over a reload must not keep these (`autocomplete="off"`).

Above 76.25em the checkboxes and buttons are hidden and take no focus, and
the sidebar shows every list whatever their state.

### With JavaScript

- Following a link to a part of the same page closes the menu. Now it stays
  open over it; without JavaScript it still does, and a tap beside the menu
  closes it.
- Escape closes the menu, and the focus returns to its button.
- A page the browser shows again as it was (its Back button) has its menu
  closed.

## The page's contents

### Items with members

(As built: any entry with API items directly below it, headings included, but
not the page's only entry.)

In the menu, API items follow the rule for pages: the row of an item with
others in it (a class) is a link to it, with a chevron that opens a tier of
its members. The menu so shows a module's classes and functions first, not
hundreds of names. Headings below headings stay in one list, indented.

- The template writes a checkbox for each such item. In the column and the
  sidebar of wide screens they and their chevrons are hidden, and the list
  is as it is today: the part being read is open with JavaScript, all of it
  without.
- With JavaScript, opening the menu shows the contents' tier that has the
  entry being read; without, the first.

### Where they are

The contents are in the HTML once. Where depends on the setting only, so
that CSS alone decides the rest:

| Width | `toc_integrate = false` (default) | `toc_integrate = true` |
|---|---|---|
| 76.25em and up | The column on the right | In the sidebar, below the current page |
| 60em to 76.25em | The column on the right; not in the menu | A tier of the menu |
| Below 60em | A tier of the menu | A tier of the menu |

With `toc_integrate`:

- The column on the right is gone and the article takes its space.
- In the sidebar the contents are below the current page's entry, indented,
  without a title of their own. A landing page's come before the pages
  below it, set apart by a line beside them.
- If the page is not in the navigation, the contents lead the sidebar,
  with their title.
- The list follows the reader as in the column, and what scrolls to keep
  the current entry in view is the sidebar.

`toc_title_is_page_title = false` (default) titles the contents "On this
page"; `true`, with the page's title, in the column and in the tier's bar.
The list's accessible name stays "On this page" and is not lost with it.

## Documentation (lsdocs.github.io)

- `guide/themes.md`: both settings; a template's `page.nav` items without a
  `source`.
- `guide/writing.md`: groups in `nav_children`.
- The plugins page: transform-nav and sphinx-addons' `toctree` captions.

## Testing

- transform-nav: groups, nested and empty; a page in a group and outside
  one; an entry that is neither; previous and next across a group; `open`
  on the group of the current page.
- sphinx-addons: toctrees with and without a caption, hidden, `:glob:`, two
  with one caption; a page's own `nav_children`.
- render-html, by snapshot and as functions: each kind of row; which boxes
  are checked for a page, a landing page, a page that is not in the
  navigation, no navigation; the contents once in the HTML with either
  setting; items with members, in headings and in other items; titles with
  `<` and `&`. The size of the plugin SDK's Rust page before and after.
- lsdocs, end to end: a project with captions, landing pages and an API
  page.
- By eye and by keyboard, in light and dark, at 375, 800, 1100 and 1400
  pixels, with and without JavaScript: the menu's height, each row, back,
  the contents, and following a link to a part of the page. The names a
  screen reader gets, from the accessibility tree. The user looks
  at it on a phone before the pull requests are merged.

## Order of work

1. lsdocs-transform-nav, lsdocs-sphinx-addons and lsdocs-render-html. None
   needs another to build or pass its tests.
2. lsdocs takes all three at once: a group that sphinx-addons writes is
   ignored by an older transform-nav.
3. lsdocs.github.io.

## Left to the builder

- The look of the bar, the chevron and the lines.
- Names of classes, ids and functions.
- How a tier is positioned, so that its list scrolls and the tiers in it
  are not cut off.
