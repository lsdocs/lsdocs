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
a full option; versions can be updated automatically; a path names a
stylesheet with `@font-face` rules, not a folder whose files lsdocs has to
understand. The rest is the designer's, theirs to change.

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
fontsource.org. A line without a version is an error that has the line to
write, with the newest version if the network says which that is:

```text
.config/lsdocs/html/settings.toml: font_text: `fontsource:Inter` needs a
version: write `fontsource:Inter@6.0.3`, or run `lsdocs fonts update`
```

An empty setting is an error that names `system`.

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
4. Link it in every page, where the stylesheets of plugins go
   (`<!--lsd-plugin-css-->`): after the theme's, and before `extra_css`.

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
   files, and for many fonts (Inter, Lato) the CDN has none. So the library
   makes the `ttf` from the `woff2`, with the crate `wuff`. For Roboto the
   result has the size and the outlines of the file that the CDN still has.
   This is not needed for HTML, but it mends the library's CI and
   lsdocs/img-gen.
2. **No `@latest` for variable fonts.** They come from `:vf@latest` today,
   whatever version the metadata is of. The version in the metadata is used.
3. **Cached means offline.** Metadata expires and is then fetched again, so a
   build without a network fails though it has every file. When the request
   fails, the expired copy is used.
4. **A call for a whole font at a fixed version**, the one that lsdocs uses.

The new call takes a family and a version and returns a directory,
`<cache root>/<id>@<version>/`, which has:

- `<id>.css`: the package's stylesheets in one, upright and italic
  (`index.css` and, for an axis `wght`, `wght-italic.css`);
- `files/`: the `woff2` files that it names;
- `LICENSE`.

It takes them from that version's npm package on jsDelivr
(`npm/@fontsource-variable/inter@6.0.3/`), which is served as immutable. So
the directory is kept for good, and a font that is there needs no request at
all, not for metadata either. The stylesheet is written last, so a download
that was stopped is not taken for a font, and the next one goes on from there.
The library's other calls keep the cache they have.

A family without a variable font (Lato) is taken from its static package:
weights 400 (or the one that it has) and 700, upright and italic. A family without italics has none,
and the browser slants the letters. The library tells the cases apart by the
list of versions that jsDelivr has for the variable package
(`data.jsdelivr.com/v1/packages/npm/...`): no such package means a static
family, and a package without this version is an error, never a static font
in place of a variable one.

lsdocs' cache root is `.lsdocs-cache/fonts/` in the project. A directory in it
is a whole font in the second form: an author who wants no downloads copies it
into the project and names its stylesheet. `--no-cache` does not download
fonts again, as with the inventories of `ext-ref`: a version never changes, so
there is nothing to refresh. The docs say so, and the option's help, which
says today that plugins' caches are included, is corrected.

A download that fails is an error, not a warning, since the site would look
different without a word:

```text
.config/lsdocs/html/settings.toml: font_text: cannot download Inter 6.0.3
from Fontsource (timed out). To build without a network, keep the font in the
project: https://lsdocs.github.io/guide/themes.html#fonts
```

Other errors name the line to fix: a family that Fontsource does not have, and
a version that the family does not have, each with the newest version.

## New versions

A version in the settings stays until someone changes it, so two things change
it for the author. Neither is part of a build.

**A command.** render-html offers the command `fonts`, through the same
interface as the commands of other plugins:

```text
$ lsdocs fonts
font_text  Inter 6.0.3        6.1.0 is out
font_code  Roboto Mono 6.0.1  shipped with the theme
$ lsdocs fonts update
.config/lsdocs/html/settings.toml: Inter 6.0.3 -> 6.1.0
```

`update` changes the versions in the text of the settings file and nothing
else: comments, order and quotes stay. It also writes the version into a line
that has none. It leaves the theme's defaults alone, which come with lsdocs.

**Renovate.** lsdocs has a preset for it, and a project's `renovate.json`
names that:

```json
{ "extends": ["config:recommended", "github>lsdocs/lsdocs//renovate/fonts"] }
```

It finds `fontsource:<family>@<version>` in the settings files below
`.config/lsdocs/`, asks Fontsource's API for the newest version, which it has
for families without a variable font too (`npmVersion` of
`api.fontsource.org/v1/fonts/<id>`), and opens a pull request. Dependabot has
no such rules; who uses that runs the command on a schedule.

## The shipped fonts

Roboto and Roboto Mono, weight axis, upright and italic, every subset: 34
files, 790 KB in the plugin. A page in English loads about 80 KB, and about
86 KB more if it has italics in both.

They are npm packages in the theme's `package.json`, and `nur gen theme`
copies their files into the theme's assets, in the same layout as the cache
(`assets/fonts/<id>@<version>/`), as it does for the compiled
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
render-html in the place for plugins' stylesheets, which every theme has, so a
theme writes no code for them. A theme may ship fonts under
`assets/fonts/<id>@<version>/`; like `default`'s, they are in the output only
if a setting names them.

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
3. lsdocs: the update, with its snapshots, and the preset for Renovate.
4. lsdocs.github.io: the "Fonts" section of the themes guide.

## Left to the builder

- Which TLS backend goes with the library. lsdocs has `ureq` with `rustls`
  already, and the library uses `reqwest`. In a trial the library added 3.6 MiB
  to a program that has `ureq`, so lsdocs (70.8 MiB) gets to about 75 MiB.
- How `@font-face` rules are read. The renderer already rewrites `url(...)`
  in the theme's stylesheets.
- Names of functions and types.
