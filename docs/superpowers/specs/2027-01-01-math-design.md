# Formulas in HTML

2027-01-01. For lsdocs-render-html#84.

## Intent

A formula in a page is read as a formula, without a script and without
anything to set up. Today the page has its LaTeX between `\(` and `\)`, for
KaTeX or MathJax, which no built-in theme loads, so readers see the source.

## Goals

- The build turns the LaTeX of a formula into MathML, which browsers show by
  themselves: Firefox and Safari for long, Chrome and Edge since 109 (2023).
- Our own converter, in Rust, with no new dependency.
- At least as many real formulas as the best that we have tried: 1,438 of the
  1,457 that we took from the documentation of scikit-learn, PyTorch, SciPy
  and OpenCV.
- The `default` theme ships a font for math.
- What cannot be converted is a warning at its place, and shown as written.

## Non-goals

- TeX. Macros take arguments, but there is no `\if`, `\let`, catcode or
  counter.
- Typesetting equal to TeX's. The browser lays out the formula.
- Chemistry (`\ce`) and units (`\SI`, `\qty`). Each is a language of its own.
- LaTeX output, which gives formulas to TeX as they are.
- Breaking long formulas into lines. They scroll, as today.

## Anti-goals

- A formula that looks right and says something else. An unknown command is an
  error, never left out.
- A formula that stops a build, whatever is in it.

## Approaches

- **A. Our own converter (chosen by the user).** A parser for the math part of
  LaTeX and a writer of MathML.
- **B. `mitex` and Typst.** Tried: it works, but adds tens of MB to lsdocs,
  and `mitex` needs our own corrections.
- **C. A crate for LaTeX to MathML.** None was tried. We would depend on its
  choice of commands and errors, as with `mitex`.
- **D. KaTeX or MathJax with the theme.** A script of hundreds of KB for each
  reader, and nothing without JavaScript.

Where it lives: a module of render-html that knows nothing of lsdocs (text in,
text or error out). It can become a crate of its own when something else needs
it; until then there is no further package to publish.

## What the page has

```html
<span class="lsd-math lsd-math-display">
<math display="block"><semantics>
  <msup><mi>x</mi><mn>2</mn></msup>
  <annotation encoding="application/x-tex">x^2</annotation>
</semantics></math>
<span class="lsd-math-number">(1)</span></span>
```

- The classes stay. The annotation is not shown; it keeps the LaTeX for
  scripts and for those who copy from the page.
- `\tag{1}`, which the `math` directive writes for a labelled formula, becomes
  the number at the right.
- Letters are written as Unicode has them for math (`\mathbb{R}` is U+211D,
  `x` stays `x`, which browsers slant), so a formula does not need our font.

## What is understood

- **Structure:** fractions, binomials, roots, scripts and limits, `\left` to
  `\right` with `\middle`, the sizes from `\big` to `\Bigg`, accents, braces
  and lines above and below, arrows with text, `\overset`, `\underset`,
  `\stackrel`, `\substack`, `\cancel`, `\boxed`, `\phantom`, `\not`, `\color`
  and `\textcolor`, spaces.
- **Text:** `\text`, `\mbox`, `\textbf` and the like, with formulas inside.
- **Letters:** `\mathbb`, `\mathcal`, `\mathfrak`, `\mathbf`, `\boldsymbol`,
  `\mathsf`, `\mathtt`, `\mathrm`, `\mathit`, `\operatorname`,
  `\DeclareMathOperator`, and the old `\bf` and `\rm`.
- **Environments:** `matrix` and its kinds, `smallmatrix`, `array` with its
  alignment and lines, `cases`, `dcases`, `rcases`, `aligned`, `align`,
  `alignat`, `flalign`, `gather`, `split`, `multline`, `eqnarray`, `equation`.
  Lines without an environment (`a \\ b`, `a &= b`) are as in `aligned`, as
  Sphinx does.
- **Symbols:** those of LaTeX and of `amssymb`.
- **Macros:** `\newcommand`, `\renewcommand` and `\def` in a formula, and the
  project's own, for all pages:

```toml
# .config/lsdocs/html/settings.toml
[math_macros]
"\\R" = "\\mathbb{R}"
"\\norm" = "\\left\\| #1 \\right\\|"
```

  The number of arguments is the highest `#n`. 18 of the 19 real formulas that
  failed use macros of their project, so a project could give them here.

## When it cannot

```text
guide/model.md:12:1: warning: formula not typeset: unknown command `\ce`
```

The page shows the LaTeX as code. Every error names what is wrong: the
command, the brace or `\right` that is missing, the environment that is not
closed, `^` twice. There is a limit for how deep a formula nests, and for how
much macros may expand, so `\def\x{\x\x}` is an error too.

## The setting

`math = "mathml"` (the default), or `"source"`, which writes the spans of
today, for sites that load KaTeX or MathJax. It is a setting of render-html,
not of a theme, so that every theme has formulas.

## The font

Without a font made for math, braces and roots do not grow with what is in
them. Windows and macOS have one; Android and many Linux systems may not.

| Font | License | Size | Characters that the formulas need | Tables for math |
|---|---|---|---|---|
| **Noto Sans Math 6.0.0** | OFL 1.1 | 262 KB | all | yes |
| STIX Two Math 6.0.0 | OFL 1.1 | 392 KB | all | yes |
| Fira Math 6.0.1 | OFL 1.1 | 93 KB | 30 missing, script letters among them | yes |
| Libertinus Math 6.0.0 | OFL 1.1 | 330 KB | all but the check mark | none in Fontsource's file |

**Noto Sans Math** is the default: it is the smallest that has everything,
and its letters go with Roboto, which is what a formula in a sentence needs.
STIX looks like a printed paper, and is one line away:

```toml
[theme_settings]
font_math = "fontsource:STIX Two Math@6.0.0"
```

`font_math` has the forms of `font_text` and `font_code`, and `lsdocs fonts
update` knows it. Shipping it adds 262 KB to lsdocs and to each site. A reader
loads it only on a page with a formula, and it is not preloaded. The `plain`
theme keeps the reader's own fonts, as for text.

## Testing

- Tables of LaTeX and MathML for each command, and for each error.
- The 184 formulas that we wrote for the trial are in the repository, with
  their MathML as snapshots. The 1,457 real ones are run by hand, beside the
  MathML that Typst made, and the differences are looked at.
- Random input: no panic, no endless loop, well-formed output, and every error
  has a text.
- In Chrome and Firefox, on a computer and a phone: what MathML Core lacks
  (`\cancel`, lines and alignment in tables) is made with CSS and is looked at
  in both.

## Left alone, with issues

- Formulas are left out of search and of plain text, such as a page's title in
  the navigation (lsdocs-doctree#29).

## Order of work

1. lsdocs-render-html: the converter, the setting, the font.
2. lsdocs: the update, with its snapshots.
3. lsdocs.github.io: formulas in the writing guide, `font_math`, the markup
   reference.

`font_text` and `font_code` for LaTeX (lsdocs-render-latex#8) have a design
already and go beside it: the code that finds fonts moves to
lsdocs-plugin-sdk, which render-html then uses too.

## The designer's calls

Yours to change: a module instead of a crate, MathML as the default,
`math_macros`, Noto Sans Math, shown-as-code for what fails.
