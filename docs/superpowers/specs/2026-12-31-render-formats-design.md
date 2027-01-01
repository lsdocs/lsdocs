# Render formats: HTML, LaTeX and PDF

## Intent

A project should come out as a website, as LaTeX and as a PDF, from one
configuration. Today the host runs the first renderer in the config, in its
first format, and no other. What a plugin adds to a page (tabs, buttons, highlighted code, API items) is drawn by code in
render-html that knows those nodes by name, and `only:: html` is settled as
true before anything is rendered.

This is the fifth design of the series on the renderers. It settles the
question of several renderers in lsdocs#32, and closes lsdocs-protocol#60
and the first half of lsdocs-sphinx-addons#45 (`only`).

## Goals

- `lsdocs build` makes the website, whatever renderers the config has.
  `lsdocs build --format pdf` makes the PDF instead, and
  `lsdocs build --format html,pdf` both, at the same time.
- Two renderers: `render-latex`, built into lsdocs, and `render-pdf`, a
  separate program in a repository of its own, lsdocs-render-pdf.
- A PDF and a LaTeX document are one book of the whole project, in the order
  of the navigation.
- A plugin draws its own nodes, in the formats it likes, through the host.
- Content for one format is in that format only: not in another one's
  contents, links or search.
- The HTML output does not change.

## Non-goals

- Books of a part of the project, or several books.
- A Typst parser. `render-pdf` is a first step towards it.
- A directive that shows markup and its result (lsdocs-extras#37). Nothing
  here stands in its way: it can give the markup and the result as nodes.
- `\image <format>` of Doxygen, the second half of lsdocs-sphinx-addons#45.
- EPUB, man pages. They need nothing more from the host than a renderer.
- A button for the PDF in the HTML theme's header. A page can link to it.
- Turning raw HTML in Markdown into other formats.

## Anti-goals

- A build of the website that is slower, or bigger to install, because there
  are other formats.
- A PDF renderer that reaches the network, or runs a program of the system.
- Plugins that wait for each other.

## Approaches

**The PDF.** From our LaTeX with a TeX tool: one layout for print, but the
reader has to install TeX. By printing the HTML in a browser: little work, but
weak for books. With Typst (chosen): a second layout to keep, nothing to
install, and quick (a book of 74 pages took 0.4 s). A program with Typst and
its fonts is 51 MB, so it is not built into lsdocs.

**A plugin's nodes.** Templates that a plugin gives at startup: quick, but too
little for nodes that need logic. Renderers that know the nodes: what we have,
and no help to other people's plugins. A request (chosen): the renderer asks
the host, which asks the plugins. The plugin does not ask for its node's
children to be drawn: it gives them back as nodes, and the renderer draws
them. So no plugin waits for another while it holds a request.

The host could do this without being asked, just before `render`. But a
renderer knows things that the host does not, such as a theme that draws a
node itself.

**Which formats a build makes.** Every one there is a renderer for: a project
with a PDF renderer would wait for a PDF at each build. The one that the
command names, or else `html` (chosen).

Several that the command names could be made one after the other, with no
change to the protocol, but the processor would be idle whenever one format
waits. Or each with plugins of its own, which costs their start and memory
again, and work that is the same would be done twice. At the same time, with
the same plugins (chosen): requests say which format they are for, and what
formats have in common is done once.

**Content for one format.** A node that keeps its condition until rendering:
each hook that collects titles, links or headings would have to know about
it. The build knows its format from the start (chosen): `only` is settled as
early as today, and everything after it sees only what the format has.

## Formats in the host

- `--format <names>` on `lsdocs build`, and on `lsdocs build version`: one name
  or several with commas between them (`html,pdf`); `html` if it is not given.
  A format comes from the first plugin in the config that
  renders it; a second one is not used, as today.
- A name that no plugin renders is an error that lists those there are, and
  says what to install for `pdf` and `latex`. All names are checked before
  anything is built.
- Several formats are made at the same time, with the plugins started once (see
  "Several formats at once"). One that fails does not stop the others: each
  format's result is shown, in the order given, and the command fails at the
  end if one of them did. So `lsdocs build -W --format html,pdf` tells that a
  project is right in both. A diagnostic that is the same in several is shown
  once; one that is not in all of them says its format.
- A format's files: those of `html` and `pdf` go to the output directory, so
  a website can offer its PDF. Those of `latex` go to `<output_dir>-latex`,
  so that they are not published by accident. A renderer says so with
  `separate`. The list of files that the last build wrote is kept for each
  format, so building one does not delete another one's files.
- The cache keeps what the last build of each format used. Today it deletes
  what the last build did not use, so a PDF would empty it for the website. A
  format that no plugin in the config renders any more is forgotten.
- A book is only its renderer's own files. Copied source files, and what other
  plugins add to `files`, are written for a format with pages, such as
  `html`, and not for a book, whose renderer can use them (below).

### The protocol

`RenderCapability.formats` becomes a list of:

| Field | Meaning |
|---|---|
| `name` | The format, as `--format` takes it: `pdf`. |
| `markup` | What its text is written in: `typst`. Defaults to `name`. |
| `separate` | Whether its files go to a directory of their own. |
| `pages` | Whether each document becomes a file. `false` for a book: what `render` gives goes only to collections. |

- `HookDecl.formats`: the formats a hook is for; empty for all. The `files`
  hooks of render-html, ext-ref (`objects.inv`) and versions, and the icon
  stylesheet of extras, are for `html`. A hook that is not for the build's
  format does not run, and its collections do not count as unread. ext-ref
  reports an inventory it cannot load from that hook today; `targets` does it
  instead, so that a build of a PDF tells too.
- `Data::Format`, a new item for `reads`: the hook is given the name and the
  markup of the build's format. Only such a hook has the format in its cache
  key, so a build for another format has the other hooks' results from the
  cache where their input is the same.
- An `index` hook may read `files`: the entries that hooks wrote before
  render. Today nothing may. A book gets the images of other plugins so, such
  as those of doc comments.

### Several formats at once

Documents are parsed once. Then each format has a run of its own through the
hooks, its renderer and its `index` and `audit` hooks. The runs wait for each
other only for a result they share, so a PDF can be drawn while the website's
links are checked.

- The requests `hook/document`, `hook/project` and `collection` get `format`, as
  `render` has. The SDK keeps the collections by format and name, and a
  handler gets those of its own request, so plugins do not change. The
  bindings for Python, Node.js and Lua are built on the SDK and get this from
  it. What a plugin itself keeps between its hooks is for all formats, unless it
  keeps it by the format's name, which the context has. Ours keep only what is
  the same for all: settings, inventories, and apidoc's reading of the sources.
- A result is shared by its cache key, which has no format unless the hook
  reads it. If a run needs a result that another is making, it waits for that
  one. So what does not depend on the format, such as apidoc's reading of the
  sources, is done once. This holds with `--no-cache` too, where results are
  kept until the build ends. A plugin that cannot be cached does the work for
  each format.
- A plugin's `max_concurrency` is its limit for all formats together, so more
  formats do not start more work at once than one does.
- Two formats that write the same path are an error, as two plugins are today.
  The first in the order given has the file, whichever was ready first.

### Without output

A build without output (`lint`, the language server) needs no renderer. Its
format is `html`.

### Conditions

For a format, these tags are true in `only`: its name and its markup, and both
with `format_` and `builder_` before them; and `print` for `latex` and `pdf`.
So `only:: latex` is not in a PDF, and `only:: print` is in both. The guide
says so, as in Sphinx a PDF is made of LaTeX.

## A plugin's own nodes: `host/render`

`NodeDefinition` gets `draws`: the markups in which the plugin draws the node,
such as `["html", "latex", "typst"]`.

1. The host gives a renderer, with `initialized`, the kinds that plugins draw
   in its markup.
2. A renderer with such nodes in a document sends one `host/render` request:
   the format, the document's source path, and the nodes, in order. The SDK
   does it for a renderer, before it draws, and leaves out the kinds the
   renderer says it draws itself.
3. The host sends each plugin its nodes, in one `draw` request. For each node
   the plugin gives a list of nodes: `raw` nodes in the markup for what it
   draws, and around or between them the nodes it wants drawn, usually the
   children. It may also give core nodes only. An answer can have files
   (a path and the bytes) that its `image` nodes or its text name: an icon's
   SVG, say. The renderer puts them where its format needs them.
4. If there are nodes in the answer that a plugin draws, the host asks again,
   for all of them together. So a plugin gets one request for each level of
   nesting, and the renderer waits for one answer.
5. `draw` requests do not count for `max_concurrency`. So a plugin that renders
   and also draws does not wait for itself.
6. After 32 levels the host stops, with an error that names the kind.

An answer with the wrong number of lists, or a plugin that fails, is an error
of that document. `null` for a node means that the plugin does not draw this
one.

A node that nothing draws is its children, as today (in HTML within a `div`
or a `span`). Nothing is lost without a word: a node with neither children nor
a drawing is a warning that names its kind and the format, once for each.

The cache key of a rendered document covers the plugins that draw in its
markup (version, settings, and cache key).

In the SDK a plugin has `.draw(kind, markups, handler)`, and so have the
bindings for Python and Node.js. The handler gets the node, the format and the
page, and there are helpers for `raw`. What render-html knows about links (the
`href` from one page to another) moves to the SDK, as a plugin that draws a
button in HTML needs it. In print, a button gives back a core `link`.

### Who draws what

| Nodes | Drawn by |
|---|---|
| Core nodes; `highlight`, `api-*`, `toc` | Each renderer. They are in every project, and need the renderer's own code: links within highlighted code, badges, numbering. Their attributes are documented. |
| `tab-set`, `tab-item`, `button`, `icon` | extras |
| Other nodes of sphinx-addons and transform-links (`productionlist`, `backlinks`) | The plugin, in print, where their children are not enough. In HTML they stay as they are: an element with the node's attributes, which any plugin's node gets. |

The code for the second row moves from render-html to extras, and the HTML
stays the same to the byte. The plugins define the kinds that they do not
define yet, such as `tab-set`. A theme draws a kind itself with a template
`nodes/<kind>.html`, which has the node's attributes and its children as HTML.

In print, tabs are one after the other, each under its label; an admonition
that folds is open; a button is a link; `toc` and backlinks are left out, as
the book has its own contents.

## Highlighted code

`highlight` has HTML in its attribute `html`. Instead it gets `tokens`, a tree:
a text, or `[scope, [tokens]]` for what a scope covers
(`["comment.line", [["punctuation.definition.comment", ["//"]], " text"]]`).
It has the same structure as the spans of today, so render-html makes the same
HTML of it. The other two color it with
the light colors of the default theme, which are in one place in the SDK.

## The book

The order and the depth are those of transform-nav's tree (collection
`nav-tree`); without transform-nav, the source paths in order, `index` first.

- The home page comes first, as an introduction without a number. A page in
  the tree is a chapter, those below it are its sections, and so on; the
  headings of a page follow on from its depth. A group is a part. Below the
  sixth level headings are bold lines.
- A page that is not in the tree comes at the end, with a warning unless the
  page asked not to be in the navigation (`nav_exclude`), as a generated index
  does.
- A link to a page or an anchor is a link in the book. One to another site is
  a link; one to a file that is not a page is its text, or goes to
  `site.base_url` if there is one.
- Footnotes are at the bottom of the page.
- Images are read from the source directory, or from what plugins add to
  `files`. One that is missing, remote, or of a type the format cannot have
  is its alternative text, with a warning. Nothing is fetched.
- Raw text is used if its format is the markup, else left out. Raw HTML that
  is left out is one warning for each document, which a setting turns off.

Both renderers take `title` (default: the site's), `author`, `file` (default:
the title as a file name), `paper` (default `a4`), `contents_depth` (default
3), `numbering` (default true) and `preamble`, a file of the project that is
put before the text, to change fonts and layout.

`render` gives each document's text to a collection of the renderer, so an
unchanged page comes from the cache. An `index` hook of the renderer makes the
book of them.

### LaTeX

- `<file>.tex`, one file in `pages/` for each document, `lsdocs.sty` with what
  we draw (admonitions, code, API items), and `images/`.
- For XeLaTeX and LuaLaTeX, not pdfLaTeX. The packages are those of TinyTeX
  and a short list, which the documentation has.
- Math is as written. SVG images become PDF with `svg2pdf`.
- lsdocs does not run TeX. The guide has the command for `latexmk`.
- Tests: snapshots, and in CI on each system a job that compiles the sample
  site with TinyTeX, in both engines. An error, an undefined reference or a
  missing character fails it. `nur test latex` does the same locally, with
  the TeX on PATH.

### PDF

- Each document becomes Typst markup, in which every text is a string
  literal, so nothing in a document can be read as Typst. Typst then runs in
  the program, with its own fonts and those of the system that `preamble`
  names.
- Typst sees only the images the renderer gives it. Packages are an error.
- LaTeX math becomes Typst math with `mitex`. A formula it cannot read is
  shown as written, with a warning at its place. `mitex` has had no release
  of its crate since June 2024, so the first step of the plan is to typeset a
  list of formulas with it, among them all of our documentation's. If that
  is not good enough, we stop and choose again.
- The PDF has bookmarks, its title, author and language, and is tagged for
  screen readers.
- `render-pdf` adds its file to `static-files`, so that a link to it is not
  reported as broken in a build of the website, which does not make the PDF:
  a project that links to it builds both
  (`--format html,pdf`).
- It is built for the systems of our other programs, and released as they
  are: PyPI, npm, cargo-binstall and mise. lsdocs knows its name, so the
  message for `--format pdf` and that for a config that names it without it
  being installed both say how to install it.

## Order of the work

Each is one or more pull requests, and each leaves everything working.

1. Formats in the protocol, SDK and host, and `--format` with one name or
   several. A build without it does the same as before. Tests in the host make
   two formats with test renderers: that their collections do not mix, that
   work in common is done once, and that the output is the same as from two
   builds.
2. `only` for each format.
3. `host/render`, `draw` and the SDK; then the nodes move from render-html to
   their plugins.
4. Tokens of highlighted code.
5. `render-latex`, with the sample site compiled in CI.
6. `render-pdf`, after the trial of `mitex`.
7. Documentation: a guide for formats, one for drawing nodes, and the
   reference.

## Calls made here

These were not discussed; say so if one is wrong.

- A result that several formats need is made once, and the others wait for it.
- `serve` and `lint` are for HTML only.
- LaTeX goes to `<output_dir>-latex`.
- API items, highlighted code and `toc` stay in the renderers.
- Pages outside the navigation are at the end of the book.
- lsdocs writes LaTeX but never runs TeX.
- A theme can still draw a node with a template.
- `only:: latex` does not hold for a PDF; `only:: print` holds for both.
- The protocol changes without keeping the old form of `formats`.
