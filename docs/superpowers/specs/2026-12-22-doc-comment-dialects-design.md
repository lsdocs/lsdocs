# Doxygen and JSDoc doc comments

## Intent

C, C++, TypeScript and JavaScript projects already have doc comments,
written for Doxygen, JSDoc or TSDoc. lsdocs should read them as their
authors meant them. Today both go through one style, `tags`, which knows
a common set of tags, and through plain MyST. What neither knows shows as
raw text, or worse: an unknown tag is taken into the section before it
(`@retval 0 Fine.` after `@param a` becomes part of `a`'s description).

Two dialects, `doxygen` and `jsdoc`, each a `doc_style` (its section
tags) and a `doc_format` (its markup within text, a preset of
parser-myst). They share their machinery, not their meaning: a tag both
have may behave differently in each.

## Today

- `doc_style = "tags"` (`docstring::tags`, lsdocs-apidoc) splits a comment
  into sections at tags from one list for all dialects. A tag runs until
  the next known tag. It is the default of apidoc-clang and
  apidoc-typescript.
- `doc_format` is a file extension: the framework sends each piece of a
  doc comment to the host as a block fragment (`host/parse`) naming it,
  and the host picks the parser that takes it. The parser is **not** told
  the extension: `ParseParams.source` is the page the comment is placed on.
- apidoc-clang reads some of Doxygen's markup itself, before the split,
  and records it as nodes: `\code`, `\verbatim`, `\c`, `\p`, `\b`, `\e`,
  `\em`, `\a`; and the references `\ref`, `\link`, `#name`.
- apidoc-typescript records `{@link}`, `{@linkcode}`, `{@linkplain}` as
  nodes the same way.

Also, a reference in a place the framework renders itself is not put back:
`@throws {@link E}` (the form TSDoc recommends) and `@see {@link x}`.

Built from a comment of each kind, the output today has these faults:

| Dialect | Fault |
|---|---|
| Doxygen | `@retval`, `@pre`, `@todo`, `@par` are raw text inside the section before them; `@li`, `-#` and `@f$` are raw text; a paragraph after `@note` and a blank line belongs to the note |
| JSDoc | `@defaultValue`, `@todo`, `@author` are raw text inside the section before them; `[name=x]` is a parameter named `name=x`; an example without a fence is a paragraph; `<caption>` is raw HTML |

## Goals

- Every tag in the tables below is read as its dialect defines it.
- An unknown tag never disappears into another section unnoticed.
- The markup rules are markdown-it rules in parser-myst, so code spans,
  fences, nesting and source positions are the parser's, not a second
  scanner's.
- C and C++ default to `doxygen` for both settings, TypeScript and
  JavaScript to `jsdoc`. Any language may choose either, and either may
  be mixed with another (`doc_style = "doxygen"`, `doc_format = "rst"`).

## Non-goals

- `{@inheritDoc}`, `\copydoc` and the like: they need another item's
  comment (a later change).
- Doxygen's pages and structure: `\defgroup`, `\page`, `\section`,
  `\subsection`, `\addtogroup`, `\{`, `\}`, and commands naming what they
  document (`\fn`, `\class`, `\var`).
- Doxygen's diagrams, images, includes, conditions and output-specific
  blocks (`\dot`, `\image`, `\include`, `\if`, `\htmlonly`), LaTeX
  environments (`\f{align}{...\f}`), its automatic links and its XML
  commands (`<summary>`).
- Signatures from JSDoc types in plain JavaScript (an open TODO of
  apidoc-typescript).
- JavaDoc as a dialect of its own.

## Anti-goals

- Anything about doc comments in the doctree or the host.
- One list of tags with exceptions per dialect: that is what failed.
- The parser guessing the dialect from the text.

## Approaches

1. **Split by job (chosen by the user).** Section tags in the framework's
   styles, markup in parser-myst presets, references in the language
   plugins, which know the domain a name belongs to. It follows the two
   settings that exist.
2. **All in the parser.** The presets read whole comments. The framework
   would have to take parameters, group tags and references back out of
   the parsed nodes.
3. **All in the API plugins.** The smallest change, but a second markup
   scanner beside the Markdown parser.

## Design

### Telling the parser its format

`ParseParams` gains an optional field, `extension`: the extension
`host/parse` was asked for. The host sets it for `host/parse` only; for a
file, the parser reads it off `source`, as it can today.

This is a protocol change, though a small one: by the wire spec's version
rules a new optional field is a patch (`0.9.1`), and a parser that ignores
it works as before. A host too old to send it makes the parser read a doc
comment as the page's format. Without it, one parser plugin
cannot offer two formats to fragments, whatever they are. The alternative
needing no protocol change is a parser plugin per dialect (builtins
`parser-doxygen` and `parser-jsdoc`, from the same crate). Then every
project documenting C++ or TypeScript must list a second parser, or each
of its doc comments fails to parse. **For the user to decide;** the rest of
the design is the same either way.

### parser-myst

It takes two more extensions, `doxygen` and `jsdoc`, and chooses its rules
by `extension` (else by `source`'s). Both presets are MyST (directives,
roles, tables, `eval-rst` work in doc comments, as now) plus the rules
below. One module holds what they share: reading a command (`\name`, or `@name`
not inside a word, so `me@example.com` is text) or an inline tag
(`{@name ...}`, its braces balanced), with the end of its argument. The
rules come before markdown-it's own backslash escape, which would take the
`\` of any command. Each preset is then a table
of commands over it. (My call.)

**`doxygen`:**

| Written | Becomes |
|---|---|
| `\c w`, `\p w` | inline code |
| `\b w` | strong |
| `\e w`, `\em w`, `\a w` | emphasis |
| `\f$...\f$`, `\f(...\f)` | inline math |
| `\f[...\f]` | display math |
| `\n` | a line break |
| `-# text` | a numbered list, nested by indentation |
| `\li text`, `\arg text` | a bullet list item, up to a blank line or the next one |
| `\code ... \endcode`, `\code{.py}` | a code block |
| `\verbatim ... \endverbatim` | a code block of plain text |
| `\::`, `\--`, `\---` | the characters (Markdown reads the other escapes, `\@`, `\#`, already) |

`w` is one word without its trailing punctuation, as apidoc-clang reads it
today. A command not in the table is left as written. `\code` and
`\verbatim` may interrupt a paragraph; `\code{cpp}` works without the dot.

**`jsdoc`:**

| Written | Becomes |
|---|---|
| `{@code text}` | inline code |
| `{@literal text}` | the text, no markup read in it |
| `{@label NAME}` | nothing |

`{@code}` and `{@literal}` are Javadoc's, common in JSDoc comments all the
same. The preset is short because JSDoc's and TSDoc's text is Markdown: most of what is
wrong today is in the section tags. Any other inline tag is left as
written.

A `\code` block without a language has none after parsing; the framework
passes it to `Language::code_block`, and apidoc-clang gives it the
header's language (C or C++). `\verbatim` is marked as text, so it keeps
it. A fence without a language gets the header's too, which is new.
(My call: a fence and `\code` mean the same.)

### Styles

`doc_style` gains `doxygen` and `jsdoc` and loses `tags`. A style is a
table: what each tag is, and where its text ends.

Where they differ:

| | `doxygen` | `jsdoc` |
|---|---|---|
| Tags start with | `\` or `@` | `@` |
| A tag's text ends | at a blank line, or the next section tag; what follows is body text again | at the next tag |
| An unknown tag starting a line | text, left to the parser | a section titled with its name |
| `@example` | text (in Doxygen it names a file) | an example |

A blank line inside a fence, `\code` or `\verbatim` ends nothing.

`doxygen`'s section tags:

| Tag | Section |
|---|---|
| `param` (`[in]`, `[out]`, `[in,out]`; `a,b` is one entry for both), `tparam` | parameters, type parameters; a direction is shown after the name |
| `return`, `returns`, `result` | the return value |
| `retval value text` | a list "Return values" |
| `throw`, `throws`, `exception` | exceptions |
| `brief`, `short`, `details` | body text, in place |
| `note`, `warning`, `attention`, `remark`, `remarks`, `pre`, `post`, `invariant`, `todo`, `bug`, `test`, `author`, `authors`, `version`, `date`, `copyright` | a section of that title |
| `par title` | a section of the given title; without a title, a new paragraph where it is, ending nothing |
| `since`, `deprecated`, `see`, `sa` | as now |

`jsdoc`'s:

| Tag | Section |
|---|---|
| `param`, `arg`, `argument` | parameters; `[name]` is optional, `[name=x]` has the default `x` |
| `typeParam`, `template` | type parameters |
| `property`, `prop` | attributes |
| `returns`, `return`, `yields`, `yield`, `throws`, `exception` | as now |
| `description`, `desc`, `summary`, `classdesc`, `file`, `fileoverview` | body text, in place |
| `example` | an example, see below |
| `remarks`, `todo`, `author`, `version`, `license`, `copyright` | a section of that title |
| `defaultValue`, `defaultvalue`, `default` | a line "Default:"; nothing when empty |
| `since`, `deprecated`, `see` | as now |
| `privateRemarks` | nothing: TSDoc leaves it out |
| `public`, `protected`, `private`, `internal`, `package`, `hidden`, `ignore`, `access`, `alpha`, `beta`, `experimental`, `readonly`, `override`, `virtual`, `sealed`, `abstract`, `static`, `async`, `generator`, `eventProperty`, `decorator`, `function`, `func`, `method`, `class`, `constructor`, `interface`, `enum`, `namespace`, `module`, `packageDocumentation`, `constant`, `const`, `member`, `var`, `type`, `typedef`, `callback`, `name`, `memberof`, `exports`, `global`, `inner`, `instance`, `kind` | nothing: they say what the item is, which its signature shows (`@internal`, `@private`, `@hidden` and `@ignore` still hide it) |

JSDoc says an example is code; TSDoc says it is Markdown. An example
holding a fence is Markdown, and text on the tag's own line is its title
(TSDoc's rule). One without a fence is code in the source's language, all
of it. A `<caption>` is the title in both. (My call.) An unfenced example
with a line starting with a decorator (`@Injectable`) ends there: a
documented limit.

A `jsdoc` tag's name is followed by a space, `{` or the end of the line, so
a line starting with `@angular/core` is text.

Tags in code are text, for both: fences, and for `doxygen` also `\code`
and `\verbatim`, whose ends the style looks for since it runs before the
parser. Group tags (`@group`, `\ingroup`) work in both, as now, and follow
the same rule.

`Docs` gains the return values, and `Entry` a direction, an optional mark
and a default. Types in braces and `[name=a b]` are read with
balanced brackets (`{{a: string}}` ends too soon today). The renderer shows
them in the entry's term:
`name (string, optional, default: x)`, `buf (in, out)`.

References the extractors recorded are put back wherever the framework
renders a tag's text itself: exception types, "See also" and examples made
code (there, as written).

**Source positions.** The framework finds a section's text in the comment
again to place problems found in it (`docstring::locate`), which needs its
lines to be consecutive. Body text on both sides of a section is not. So
each style returns, with each piece of text, the ranges of the comment it
came from, and the positions follow from those. (My call.)

### Language plugins

- **apidoc-clang** stops reading markup and keeps the references (`\ref`,
  `\link`, `#name`), which need its domains. It still skips code
  (`\code`, `\verbatim`, fences), where `#include` is no reference. Defaults: `doxygen`,
  `doxygen`.
- **apidoc-typescript** keeps `{@link}` and its variants. Defaults:
  `jsdoc`, `jsdoc`.
- Python and Rust change nothing; both dialects are open to them.

One thing is lost: Doxygen's markup (`\c`, `\e`, `\code`) in a C++ project
with `doc_format = "rst"` or `"md"`, where apidoc-clang reads it today
whatever the format. The format is what says which markup is read, so such
a project writes that format's own; references and section tags keep
working. (My call.)

### Failures

- Files named `*.doxygen` or `*.jsdoc` in the source directory become
  pages in that format, as any extension a parser takes.
- `doc_format = "doxygen"` with no parser taking it is reported as today
  ("no parser takes `.doxygen` files"), once per comment. The framework
  reports it once per format instead, saying to add `parser-myst`, as this
  is now what a project using only another Markdown parser meets by
  default.
- An unclosed `\code`, `\f$` or `{@code` is left as text, except `\code`
  and `\verbatim`, which run to the end of the piece, as today.

## Testing

- parser-myst: each row of the two tables, its closers missing, inside a
  code span and a fence, in a list, and with the source positions; that
  `md` is unchanged; that no rule is quadratic on repeated unclosed
  openers (as `math.rs` guards against).
- lsdocs-apidoc: each tag of each style, and each difference in the table
  above.
- lsdocs: one page from a C++ and a TypeScript comment holding every
  fault listed under Today.

## Order

One tier of PRs at a time, each after the one before merges:

1. lsdocs-protocol (`extension`, with the wire spec, schema and fixtures).
2. lsdocs-plugin-sdk (its `host/parse` test harness passes it on).
3. lsdocs (the host sends it), lsdocs-markdown (the presets).
4. lsdocs-apidoc (styles, rendering).
5. lsdocs-apidoc-clang, lsdocs-apidoc-typescript (defaults, markup out).
6. lsdocs (update, end-to-end test), then lsdocs.github.io.

`tags` goes in tier 4, which breaks a project naming it in its settings.
