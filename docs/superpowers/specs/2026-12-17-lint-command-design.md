# `lsdocs lint` design

Phase 2 of the reStructuredText linter
(lsdocs-rst `docs/superpowers/specs/2026-12-16-rst-linter-design.md`).

## Intent

Lint findings are only a one-line summary in a build today, and that
summary ends with "`lsdocs lint` lists them", which points nowhere.
`lsdocs lint` lists a project's lint findings at their own severity,
fixes the safe ones, and works as a CI check. CI is the second use the
linter spec names, after the language server (phase 3, lsdocs#16).

## Goals

- List every lint finding a build would produce, including findings in
  doc comments, each at its configured severity.
- `--fix` applies safe fixes to the project's own files.
- An exit code a CI job can gate on.
- Keep doc comment linting working when apidoc plugins move from
  generated pages to explicit directives (auto-module, auto-summary). Lint
  must reach whatever parsing hooks do, not just the parse stage.

## Non-goals

- The language server (phase 3).
- A format command and project-wide rules (phase 4).
- Fixes for findings in doc comments (lsdocs-apidoc#29). They are listed
  without fixes.
- Linting Markdown: there is no Markdown linter. Whatever parser reports
  `lint: true` diagnostics is covered, with no lint-side change.

## Anti-goals

- Writing to the output folder. Lint never renders or writes output.
- Reporting problems from after parsing (broken links and the like).
  Those are `lsdocs build`'s. Problems a parser reports are in scope (see
  "What is reported").
- Applying a fix that changes meaning (`list-in-paragraph`) without being
  asked.

## Approaches

Linting comes from parsing: each parser returns `lint: true` diagnostics
for what it parses, and since lsdocs-apidoc#28 doc comment findings point
into their source files.

- **A. Parse only.** Load the plugins with `lsdocs-runtime`, parse each
  source file and keep the findings. Fastest, with no host change. It
  never sees doc comments, because hooks don't run, and would have to be
  rebuilt as B for the move to directives.
- **B. The build pipeline without the output steps (chosen).** A host
  option runs parse and every hook, then stops before render. Doc comment
  findings arrive today (apidoc's generate stage) and after the move to
  directives (expanded in hooks), with no lint-side change. It costs the
  hooks' time; the cache keeps parsing cheap, since cached parse results
  replay their diagnostics.
- **C. A full build into a throwaway folder.** No host change, but it
  renders and writes output nobody reads, again on every `--fix` pass.

The user picked B: it matches how they envisioned it, and it is the only
approach that keeps doc comments in reach.

## Design

### Command

```
lsdocs lint [PATHS...] [--fix] [--format text|json] [--level error|warning|info|hint]
```

It takes the flags `build` shares with its subcommands (`--config`,
`--source-dir`, `--no-cache`), as `lsdocs build` does. `--output-dir`,
`--base-url`, `-W` and `--graph` don't apply.

- `PATHS` (files or directories, relative to the current directory)
  limit which findings are printed and fixed. The whole project is still
  built, because hooks need it. A finding's file is its diagnostic's
  `source` resolved as the build resolves it: a document's source is
  relative to the source directory, and a doc comment's is absolute.
  Default: every finding.
- What is printed is set out under "What is reported".

### What is reported

The user's call, for parity with `rst-linter` (which reports docutils
messages as rule `parser` and fails on them at warning or error): a CI
job running `lsdocs lint` must fail on a file whose markup is broken.

- Lint findings: every `lint: true` diagnostic, from wherever it came
  (parse stage or a hook's parsing, doc comments included).
- Parser problems: every non-lint diagnostic produced while parsing a
  document in the parse stage (a parser's syntax errors, unknown roles
  and directives, a file that is not valid UTF-8), at its own severity.
  They count for `--level` and the exit code like findings. In JSON a
  problem without a `code` gets rule `parser`.
- Not reported: diagnostics from hooks, render or later (broken links,
  missing link targets, duplicate ids). Those are `lsdocs build`'s.

The host must say which diagnostics came from the parse stage: the
report keeps them apart, or each carries its stage (the builder's
choice). Parse results replayed from the cache keep their diagnostics,
so the split must hold for cached documents too.

### Host: stop before render

`BuildOptions` gains a field (name left to the builder, e.g. `output:
bool`, default true). When false, the pipeline runs to the end of the
last hook stage and returns its report without render, post-render, or
any write to the output folder (written and deleted files both empty).
Its parse results go into the cache as usual. Nothing else in a build
changes.

### Output

- **Text (default):** one line per finding, in the build's format:
  `warning[trailing-whitespace]: docs/guide.rst:12:7: trailing
  whitespace: remove it`. This is `BuildReport::format_diagnostic` at
  the finding's own severity, not downgraded to info as the build does.
  Lines go to stdout, sorted by file, then position, then rule.
- **JSON (`--format json`):** an array with one object per finding,
  exactly as `rst-linter --format json` writes it: `path`, `line` and
  `column` (from 1, the column in characters), `severity`, `rule`,
  `message`, and `fixes` (each with `message`, `safe` and `edits` as
  `{start, end, text}` byte offsets). Author's call: one shape for both
  tools' consumers.
- A summary line goes to stderr at info ("12 findings in 4 files, 9
  fixable with --fix"), not shown with `-q`.

### Exit codes

The same as the `rst-linter` binary:

- 1 when any printed finding or parser problem is at or above `--level`
  (default warning).
- 0 otherwise.
- 2 when the pipeline fails: bad config, a plugin crash, or a build error
  that stops the pipeline. The error is printed as `lsdocs build` prints
  it.

### `--fix`

1. Run the pipeline and collect the findings, filtered by `PATHS`.
2. For each file, apply the first safe fix of each finding. Apply edits
   back to front and skip any fix that overlaps an earlier one (it is
   tried again on the next pass). Write the file only if its text
   changed.
3. Repeat from 1, at most 5 passes in all (as `rst-linter --fix`), until
   a pass changes nothing.
4. Print the findings that remain, and exit as above on them.

Fixes apply only to files that are the project's own documents. A
finding whose `source` is outside the source directory is never edited,
and doc comment findings carry no fixes anyway.

### Protocol: safe fixes

rst-linter marks each fix `safe` or not, but `Fix` in the protocol has
no such field, so parser-rst drops it when it converts a finding.
`lsdocs lint --fix` needs it. This is the author's call, needed to
deliver what was agreed:

- lsdocs-protocol: `Fix` gains `safe: bool`, omitted when false. An
  absent field means not safe, so a fix is applied automatically only
  when its parser says so. Spec text in `spec/wire.md`.
- lsdocs-plugin-sdk: the Node binding's type gains `safe`.
- lsdocs-rst (parser-rst): pass `safe` through.

### Phase 1 loose end

The build summary's pointer, "`lsdocs lint` lists them", becomes valid.
The phase-1 spec's phasing note says so; no build wording changes.

## Constraints

- Cross-repo order, one tier at a time: protocol, then sdk and rst, then
  lsdocs. Each tier merges before the next opens.
- No migration notes in docs. Breaking changes go in PR bodies.
- "Project" means the input. Say "output" (folder), not "site", except
  for HTML.
- lsdocs-rst: ASCII-only comments and docs, and no `unwrap`/`expect`/
  `panic` outside tests (the lsdocs workspace has the same lint).

## Left to the builder

- The `BuildOptions` field's name, and where in the pipeline the early
  return sits.
- Module layout in `crates/cli` (a `lint.rs` beside `diagnostics.rs`).
- How fix application is shared with phase 3, which will need it for
  code actions.
- Tests: an end-to-end CLI test on a small project (rst file with a
  trailing-whitespace finding: listed, exit 1; `--fix` rewrites it, exit
  0), an unsafe fix that is listed but not applied, `PATHS` filtering,
  JSON output, and a host test that the option writes nothing.
- A paragraph in lsdocs.github.io's getting-started page on
  `lsdocs lint`, and the CLI reference if it is generated.
