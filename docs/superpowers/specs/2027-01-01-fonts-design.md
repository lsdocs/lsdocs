# Fonts

## Intent

A site should look right out of the box, with fonts that come with the theme:
no network during a default build, and no reader fetching a font from someone
else's server. Another font is one line of settings that says where it comes
from, a variable font by default, and it does not change until the author
changes the line. When Fontsource has a problem, or an author manages fonts
themselves, a stylesheet of their own does the same job.

Today `font_text` and `font_code` are names only, and the author has to load
the font with `extra_css`. This design is about lsdocs-render-html#75.

## Goals

- The `default` theme ships Roboto and Roboto Mono as variable fonts.
- `font_text` and `font_code` say where a font comes from, and only one of
  the forms ever uses the network.
- A version is pinned. What a build fetched once, it never fetches again.
- Fonts that lsdocs knows nothing about work as well as those it does.
- The same forms can serve LaTeX and PDF later.

## Non-goals

- Fonts for LaTeX and PDF. They come with the PDF renderer; "Later" says what
  is settled for them.
- Choosing weights, styles, subsets or axes. A variable font has every
  weight, and a browser fetches only the files whose characters a page uses.
  Who needs more has a stylesheet.
- Reading font files to find out what is in them.
- Fonts for headings alone, or a third font. CSS can do that today.
- Fonts in the `plain` theme. It keeps the reader's.

## Anti-goals

- A build that uses the network without a setting that says so.
- A font that changes between two builds of the same project.
- A setting whose meaning depends on what is installed or cached.

## Approaches

How a font that is not shipped gets into the site:

- **A. Fetched by the build, at a fixed version, and cached (chosen).** The
  least work for authors. A fresh machine without the cache downloads once.
- **B. A command that saves the files in the project.** The build never uses
  the network, but every project carries font files. Copying the cache into
  the project gives the same result for those who want it.
- **C. Only files of the project.** The simplest for lsdocs, and work for
  every author.

Decided by the user: default fonts ship with the theme; variable fonts are
the default; a default build needs no network; fonts of the author's own are
a full option; a path names a stylesheet with `@font-face` rules, not a
folder whose files lsdocs has to understand. The rest is the designer's,
theirs to change.

## The settings

```toml
# .config/lsdocs/html/settings.toml
[theme_settings]
font_text = "fontsource:Inter@6.0.3"   # lsdocs downloads it, at this version
font_code = "fonts/company-mono.css"   # your stylesheet, in the project
```

| Written | Is | Network |
|---|---|---|
| `fontsource:<family>@<version>` | That family, in that version of its Fontsource package | once, then cached |
| a path that ends in `.css` | A stylesheet of the project, relative to `lsdocs.toml`, with `@font-face` rules | no |
| `system` | The reader's system fonts | no |
| any other text | The name of a font that the reader has, or that `extra_css` loads | no |

The defaults are written in the first form, in the theme's `theme.toml`:

```toml
font_text = "fontsource:Roboto@6.0.1"
font_code = "fontsource:Roboto Mono@6.0.1"
```

The theme ships those two versions, and a font that the theme ships is taken
from there, never from the network. So an author who copies the default line
still builds without a network. After an update of lsdocs that ships a newer
Roboto, that line keeps the old one, which is then downloaded.

The family is written as Fontsource shows it, or as its id (`roboto-mono`).
The version is that of the npm package, as on the family's page at
fontsource.org. Without a version the build uses the newest one and warns
with the whole line to write. An empty setting is an error that names
`system`.

In every case the system's fonts come after the named one, for characters
that it lacks.

## Every font is a stylesheet

A Fontsource package has stylesheets with `@font-face` rules and the files
they name. So both forms with files end in the same place:

1. Find the stylesheet: the shipped one, the cached one, or the author's.
2. Read its `@font-face` rules. The `font-family` they declare is the font's
   name in the page (`Roboto Variable`), so the author does not repeat it.
3. Copy the files that its relative `url(...)` name to `_lsdocs/fonts/`, with
   a hash in each name like the theme's other assets, and write the
   stylesheet with the new names.
4. Link it in every page, before the theme's own stylesheets.

Only the fonts that a site uses are in its output. With `font_text` and
`font_code` set to others, no Roboto is written. Two settings that name the
same font share one copy.

The page also preloads one file of the text font, the upright one with the
basic Latin letters, so that text seldom changes its look while a page loads.
Fontsource's stylesheets say `font-display: swap`, which is kept; what an
author's stylesheet says is kept too.

The author's stylesheet may have static fonts, any number of files, and any
format that browsers read.

| Found in an author's stylesheet | What happens |
|---|---|
| No `@font-face` rule | An error |
| Rules for more than one family | An error that lists them: one file for each font |
| A relative file that does not exist | An error that names it |
| A `url(...)` of another site | It stays, with a warning: readers would fetch it from there. `extra_css` is for a stylesheet that is meant to |
| Rules other than `@font-face` | They stay |

`lsdocs serve` builds again when the stylesheet or a file it names changes.

## Fontsource

`lsdocs/fontsource-downloader` does the downloading. It needs four changes,
which are useful without lsdocs too:

1. **`ttf` again** (fontsource-downloader#68). The API stopped listing `ttf`
   files, but they still answer at the address with a version
   (`fontsource/fonts/roboto@6.0.1/latin-400-normal.ttf`). Seen for Roboto;
   DejaVu Mono's `extra` subset was a 502. This is not needed for HTML, but it
   mends the library's CI and lsdocs/img-gen.
2. **A version in the query.** Variable fonts come from `:vf@latest` today,
   whatever version the metadata is of.
3. **A cache that knows versions.** Files are cached by family alone, so two
   versions would mix.
4. **Cached means offline.** Metadata expires and is then fetched again, so a
   build without a network fails though it has every file.

For a query with a version, the library takes everything from that version's
npm package on jsDelivr (`npm/@fontsource-variable/inter@6.0.3/index.css`,
`wght-italic.css` and `files/`). jsDelivr serves these as immutable, so they
are cached for good, and the API is not asked at all. A query without a
version works as it does today.

A family without a variable font (Lato) is taken from its static package:
weights 400 and 700, upright and italic. A family without italics has none,
and the browser slants the letters.

The cache is `.lsdocs-cache/fonts/<id>@<version>/` in the project: the
stylesheet, the files and the license. It is a whole font in the second form.
An author who wants no downloads copies that directory into the project and
names its stylesheet.

A download that fails is an error, not a warning, since the site would look
different without a word:

```text
.config/lsdocs/html/settings.toml: font_text: cannot download Inter 6.0.3
from Fontsource (timed out). To build without a network, keep the font in the
project: https://lsdocs.github.io/guide/themes.html#fonts
```

Other errors name the line to fix: a family that Fontsource does not have, and
a version that the family does not have, each with the newest version.

## The shipped fonts

Roboto and Roboto Mono, weight axis, upright and italic, every subset: 34
files, 790 KB in the plugin. A page in English loads about 80 KB, and about
86 KB more if it has italics in both.

They are npm packages in the theme's `package.json`, and `nur gen theme`
copies their files into the theme's assets, as it does for the compiled
scripts and styles. Renovate proposes each new version as a pull request, so
a change of Roboto is seen before anyone gets it. The snapshots of the sample
site show the new version's names.

Both are under the SIL Open Font License, whose text goes wherever the files
go: in the plugin, in the cache and in the output.

## Themes

`theme.toml` can say which settings are fonts, so themes other than `default`
have the same forms:

```toml
fonts = ["font_text", "font_code"]
```

For such a setting, templates see the name to put in `font-family`, or an
empty text for `system`. The stylesheets and the preload are added by
render-html where the theme puts its plugins' stylesheets, so a theme writes
no code for them. A theme may ship fonts under `assets/fonts/<id>@<version>/`.

## Testing

- No test uses the network. fontsource-downloader has a mock server already;
  render-html's tests fill the cache first.
- render-html: each form; every row of the two tables; a default build and a
  cached one with downloads made to fail.
- Output: only the fonts in use are there, and every `url(...)` in a font's
  stylesheet is a file of the output.
- In a browser: the shipped fonts are used for text, code, bold and italics,
  and the page asks no other site for anything.
- One test that does use the network, run by hand and weekly in
  fontsource-downloader, so that a change at Fontsource is found by us first.

## Later

LaTeX and PDF get `font_text` and `font_code` with the same forms, in their
own settings, since a book seldom has the fonts of a website. TeX cannot read
`woff2` and needs static `ttf` or `otf` files, so the Fontsource form asks for
those, and a stylesheet has to name such files. Whether Typst takes variable
fonts is for the PDF renderer's plan to try. The code that finds a font and
reads its stylesheet moves from render-html to the plugin SDK then, when it
has a second user.

## Order of work

1. fontsource-downloader: the four changes and a release.
2. lsdocs-render-html: the forms, the shipped fonts, the theme.
3. lsdocs: the update, with its snapshots.
4. lsdocs.github.io: the "Fonts" section of the themes guide.

## Left to the builder

- Which TLS backend goes with the library, and what it adds to the size of
  lsdocs (70.8 MiB now, 80 MB at most). lsdocs has `ureq` with `rustls`
  already, and the library uses `reqwest`.
- How `@font-face` rules are read. The renderer already rewrites `url(...)`
  in the theme's stylesheets.
- Names of functions and types.
