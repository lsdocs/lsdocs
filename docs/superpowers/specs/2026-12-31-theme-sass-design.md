# Sass for the built-in HTML themes

Status: approved 2026-12-31.

## Why

The stylesheets of `default` are two files of 26 KB each. Two breakpoints are
typed in every media query, since CSS variables do not work there. The themes
`default` and `plain` each have a copy of the admonition icons and of the
workarounds for icons in print and forced colors. Sass gives us small files,
names for such values, and one place for what both themes share.

## Scope

- Only the built-in themes in lsdocs-render-html, and only for those who
  develop them.
- Nothing in the plugin, lsdocs or its executable compiles Sass. No setting, no
  new dependency of a crate. Building lsdocs needs no Sass and no Node.js.
- Other theme authors give lsdocs CSS, made in whatever way they like.
- The names and the public parts stay: `content.css`, `theme.css`,
  `plain.css`, the `lsd-` classes, the `--lsd-` properties, the cascade
  layers. Overrides and `extra_css` of sites work as before.

## Approaches

1. **Compile while developing, commit the CSS (chosen by the user).** As the
   TypeScript of `default` is.
2. Compile in the renderer, for every theme. Rejected by the user: Sass is for
   our themes only.
3. Compile in `build.rs`. Every build of lsdocs would run the compiler, and a
   change of its output would not show in a diff.

The compiler is `sasso`, chosen by the user; `grass` is hardly maintained.
Tried 2026-12-31 (0.23.4, against Dart Sass 2.3.0): `theme.css` is the same byte
for byte; `content.css` and `plain.css` differ only in spaces around `/`.
Partials, `@use ... with`, mixins and variables in media queries work. Its
JavaScript API does not find partials on Windows, so we use its command line.
It is young and has one maintainer. That costs us little: our sources are
standard Sass, so another compiler can take its place, and the CSS is committed.

## Design

**Tool.** The npm package `sasso`, pinned in `themes/default/src/package.json`
beside TypeScript, with Renovate updating it. It is WebAssembly with no required
dependencies and no install scripts, the same on every platform.

**Sources.** `themes/<theme>/styles/`, next to `assets/`. `build.rs` embeds only
`theme.toml`, `templates/` and `assets/`, so they are not shipped.

```text
themes/
  shared/styles/      _icons.scss (shapes, the kind of each), _mask.scss
  default/styles/     content.scss, theme.scss, _breakpoints.scss,
                      content/_admonitions.scss, _code.scss, _api.scss, ...
                      theme/_header.scss, _search.scss, _nav.scss, _menu.scss, ...
  plain/styles/       plain.scss
```

`build.rs` takes each directory of `themes/` for a theme, so it skips those
without a `theme.toml`.

**Output.** `assets/content.css`, `assets/theme.css` and `assets/plain.css`,
committed, in the expanded style, without source maps. Each starts with a
comment that says what it is made from. Making output smaller stays
lsdocs-render-html#43. Comments for developers become `//` and stay in the
sources.

**Commands.** `nur gen theme` writes the CSS as well as the scripts.
`nur test theme`, a part of `nur ci`, fails if the committed CSS is stale.

**What is Sass and what is a CSS variable.** Colors, fonts and sizes that a
site, the color scheme or a setting changes stay `--lsd-` properties. Sass
variables are for what is fixed when we compile: breakpoints and lists.
Mixins are for repeated rules.

## Risk: nesting

Browsers and Sass resolve nested rules a little differently: for a parent with
several selectors, CSS gives all of them the highest specificity among them, and
Sass does not. Two rules of ours are of that kind, both for the bar of the
phone's menu. So the first pull request changes no rule on purpose, and has to
show that pages look the same: the computed styles of every element and of its
`::before` and `::after`, before and after, on pages with every construct, in
both themes, light and dark, at three widths, and in print.

Compiled CSS has no nested rules, so browsers need not know CSS nesting any
more: "Themes" in the documentation names it as a requirement.

## Pull requests

1. lsdocs-render-html: the tool, the commands, and the three files as `.scss`,
   unchanged otherwise.
2. lsdocs-render-html: split into parts, breakpoints, and what the themes share.
   The compiled CSS may change only in order, comments and repeated rules; the
   same comparison of pages.
3. lsdocs (the update and this design), then lsdocs.github.io (the browser
   requirement).
