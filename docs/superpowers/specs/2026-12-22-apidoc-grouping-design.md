# Apidoc grouping

## Intent

Authors decide how their API is presented. Some follow the source's own
structure (a module, a class); others tell a story that cuts across it.
Grouping gives them the second without giving up the first: items are
given a group's name, and a directive places the whole group wherever the
author writes it, in a page or in a module's or class's own doc comment.

Before this, a grouped page needs one auto directive per item, and
nothing says when a new item is missing from it.

## Goals

- An item is given groups by a tag in its doc comment, written the way
  its language writes tags, or by a pattern in the settings.
- `<domain>:auto-group:: name` places a group's items.
- A module or class can lay out its own members by group, in its own doc
  comment, under headings the author writes, in every language.
- A doc comment is read by its markup's parser and nothing else: a
  heading in it is a heading, a directive a directive.
- The same item may be shown in several places; links to it always go to
  the same, predictable one.
- Group tags are never shown as text.

## Non-goals

- Titles or descriptions on groups. A group is a name. Prose goes in the
  page or doc comment around the directive. (A title on the directive may
  come later, as an opt-in.)
- Groups defined in source: Doxygen's `\defgroup`, `\addtogroup` and
  `@{ ... @}` blocks. (Later.)
- Summary tables and generated pages (later designs, on top of groups).
- Links to a group itself, or a role for one.
- Completing group names in the editor.
- A button that shows a code sample's hidden lines, as mdBook has.
  (Later: until then they are left out of the page.)

## Anti-goals

- Templates. How a group looks is the page's business.
- Imitating another documentation tool's output. The API pages lsdocs
  builds stand in for docs.rs and the like; from rustdoc it takes the
  items and the links between them, not how its pages look.
- Headings the author did not write.
- A language's convention as a limit: conventions are defaults.

## Approaches

How an item gets its group:

- **A. A tag read by the shared code (chosen).** The code that splits a
  doc comment into parameters, returns and the rest reads the tag too,
  for every language. Nearly all the work is in lsdocs-apidoc.
- **B. A tag read by each language plugin.** Covers constructs only one
  language has (Doxygen's blocks), but does the same work four times.
- **C. Settings only.** No source changes, but a group is defined far
  from the code it names, and a rename breaks it quietly.

Chosen by the user: A, with C's patterns for items that have no tag, as
sphinx-immaterial's Python API extension has a field and default groups.

## Doc comments are read by their parser

Laying out a module in its doc comment needs headings and directives
there to work as they do on a page. Today they do not:

- In every language, a heading in a doc comment makes a section without
  an id, at its own level (an `h1` below the page's `h1`).
- In every language, a member placed by its module's doc comment is shown
  only in the member list, with an "already placed" warning (see The
  directive for what replaces this).
- In Rust, headings are cut out of the text before it is parsed: known
  ones (`# Examples`, `# Arguments`) move to fixed places, others become
  bold paragraphs. Every code fence becomes a code block, so a directive
  written as one is shown as code.

Instead:

- **Headings are sections of the page.** A doc comment's headings nest
  below the heading its auto directive is under, keeping their order of
  levels among themselves, and get ids as a page's sections do, unique on
  the page. They are in the page's table of contents, and links reach
  them. This holds for every language and markup, at every placement.
- **Rust doc comments go to their parser whole.** apidoc-rust leaves
  headings and fences as written. It still turns intra-doc links into
  references, which no Markdown parser knows.
- **The `headings` style is removed**, and Rust's default `doc_style` is
  `plain`. `# Examples` and `# Arguments` are headings with text below,
  where the author put them. (My call: with the style kept, a heading
  would be something else depending on its words.)
- **Rust code samples.** Once the parser has made a code block, one with
  no language, or only the words Rust's documentation tests use
  (`no_run`, `should_panic`, `ignore`, ...), is `rust`, and its hidden
  lines (`# use dr::to_px;`) are left out. (My call: `cargo test` gives
  these their meaning, so authors write them whatever builds the pages,
  and they are not meant to be read.)

## Tags

The doc comment's style (`doc_style`, per path as today) decides how a
tag is written:

| Style | Tag |
|---|---|
| `plain`, `sphinx`, `google`, `numpy` | `:group: helpers`, alone on an unindented line |
| `tags` | `@group helpers` or `\group helpers`; `@ingroup a b` or `\ingroup a b` |

- A tag names one group: the rest of its line, trimmed. Names may hold
  spaces and are case-sensitive. `ingroup` is the exception: it is
  Doxygen's, and takes several names separated by spaces.
- An item in several groups repeats the tag.
- A tag belongs to the item whose doc comment holds it, not to the item's
  members.
- The tag is removed from what is shown, whether or not a directive
  places its group. One in a code block is text, not a tag. A tag without
  a name is removed and names no group.

## Settings

A `groups` setting, taken by every apidoc plugin: a table from a group's
name to patterns of qualified names.

```toml
# .config/lsdocs/python/settings.toml
paths = ["src/shapes"]

[groups]
helpers = ["shapes.to_*", "shapes.from_*"]
"File formats" = ["shapes.io.**"]
```

- A pattern matches an item's whole qualified name, as the language
  writes it (`shapes.to_px`, `geo::Circle`). `*` matches any characters
  within one part of the name, `**` across parts.
- Patterns apply only to items with no tag. An item with a tag has its
  tags' groups and no others.
- An item is in every group with a pattern matching it.
- In a plugin of several languages, the patterns apply to every domain's
  items.
- A pattern that cannot be read is a settings error. One that matches
  nothing is a warning, once per build, naming the group and the pattern.

## The directive

`<domain>:auto-group` (`py:auto-group`, `cpp:auto-group`, ...) in every
domain, whatever its constructs. Its argument is a group's name, whole
(spaces included). It has the auto directives' `:no-members:` option,
which applies to each item placed.

**On a page** it places every item of the domain in the group.

**In a doc comment** it places only the direct members of the item the
comment documents: a module's functions, not the methods of its classes.

In both:

- Items are placed in the order they were extracted (source order within
  a file), each as its own auto directive would place it.
- An item is left out where the same directive already shows it, inside
  an item it places with its members: the class already shows the method.
  A submodule is not left out, since its module does not show it.
- A construct with no auto directive (a C or C++ header) is never placed
  by a group: a page has no other way to place one. Patterns pass over
  it, and a tag on one (`\ingroup` in an `@file` comment) is a warning
  saying so. Its declarations take their own tags. (My call: placing the
  header would pull in the whole file.)
- Private items are placed only with `private = true`, as everywhere.
- No heading is added.
- A directive that places nothing because no item fits is a warning at
  the directive: "no item in group ...". In a doc comment it says whose
  members it looked at.
- A tag naming a group no directive places is no problem and gets no
  warning.

**The module or class that lays out its members.** When an item is placed
with its members, a member that the item's own doc comment places is not
shown again in the member list after it; the rest follow as today. This
holds for a member placed by `auto-group` or by any other auto directive.
(My call: the user described it for groups; one rule for both is simpler
to explain.)

```python
"""Draw shapes.

Helpers
-------

These convert between units.

.. py:auto-group:: helpers
"""

def to_px(mm):
    """Convert to pixels.

    :group: helpers
    """
```

`py:auto-module:: shapes` shows the text, `to_px` under "Helpers", then
the members in no placed group. With `:no-members:`, the doc comment and
what it places are shown, and nothing after.

## Where links go

An item may be shown any number of times. One showing is its target: it
has the anchor, and references, the index and other projects'
inventories lead there. The others are complete, and have no anchor.

1. **The language's own scope wins.** A showing placed by naming the item
   or something it is inside of (`auto-function`, `auto-class`,
   `auto-module`) comes before any placed by a group on a page, wherever
   the pages are.
2. Among those, the first page in document order, as today.
3. **Between groups**, the page whose source path comes first, compared
   as text, case-sensitive.
4. On one page, the first showing in the page.

What a doc comment places, by a group or by name, is ranked as the item
whose comment it is: under a module placed by name it counts as named,
under a module a group placed on a page it counts as the group's. (My
call.) So an item's comment never sends links to a page its item's own
links do not go to, unless the other showing is the only one.

A showing that comes from `auto-group`, directly or through the doc
comment of an item a group placed, never causes the "already placed"
warning, on itself or on another directive. Naming an item twice still
does.

What a doc comment describes (an object directive written in it) follows
its item: it is a target only at the item's own.

## Success

- The clang sample's pages can be written with a few group directives in
  place of one directive per item.
- Adding a tagged function to the source puts it on the group's page with
  no page changed, cached build included.
- Changing `groups` in the settings regroups without a clean build.
- A page with a module and a page with a group holding one of its
  functions both show it; a role leads to the module's page, whichever
  page sorts first.
- No duplicate ids, with an item shown twice on one page.
- No tag in any output, in all four languages.
- The example under The directive, written in each of the four languages,
  gives the same page: `to_px` once, below a "Helpers" section one level
  under the page's heading, linked from the table of contents, without a
  warning.

## Left to the builder

- Where an item's groups are kept, and when they are worked out (`place`
  needs them; so does whatever decides targets).
- How `place` learns which showing is the target.
- The pattern matcher, and whether it needs a dependency.
- Where section levels and ids are set for what a doc comment brings, and
  how the ids stay unique with other pieces of the page.
- How a language plugin adjusts a code block the parser made (Rust's
  samples).
- Which language plugins must change: apidoc-rust does; apidoc-clang and
  apidoc-typescript pass tags through as text today.
- The order of the PRs. Reading doc comments by their parser stands on
  its own and comes first, groups after it. In each, lsdocs-apidoc comes
  first; then the language
  plugins' and lsdocs' bumps with end-to-end tests, then the docs
  (lsdocs.github.io, "API documentation"). The clang sample's site is a
  good one to rewrite with groups.

## As built

Where the result differs from the text above, or adds to it:

- Two fields of `Item` in lsdocs-apidoc, `deprecated` and `sections`, hold
  what an extractor knows besides the doc comment: Rust's `#[deprecated]`
  note, and the lists of trait implementations and implementors. They are
  shown under bold titles or as an admonition, not as headings: the words
  are the plugin's, not the author's.
- The macros of a C or C++ header are placed before its other items, not in
  source order.
- In Rust doc comments, directives are best written with colons (`:::`).
  rustdoc takes a backtick fence for code: it warns about the `{name}` and
  does not read the links inside.
- An id a doc comment's author wrote that repeats on a page is a warning. It
  is not renamed, as the author may link to it.
- Known gaps: a tag after a code fence opened on a list item's own line is
  not read, and a tag on a second overload is ignored when the first one has
  a doc comment.
