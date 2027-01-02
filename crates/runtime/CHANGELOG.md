# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0](https://github.com/lsdocs/lsdocs/releases/tag/lsdocs-runtime/v0.1.0) - 2027-01-02

### Added

- several output formats, and plugins that draw their nodes ([#144](https://github.com/lsdocs/lsdocs/pull/144))
- [**breaking**] read Doxygen and JSDoc doc comments ([#93](https://github.com/lsdocs/lsdocs/pull/93))
- [**breaking**] plugin commands: lsdocs <name> and lsdocs commands ([#69](https://github.com/lsdocs/lsdocs/pull/69))
- lsdocs lsp, a language server ([#68](https://github.com/lsdocs/lsdocs/pull/68))
- lint findings never fail a build; summarize them in a terminal ([#60](https://github.com/lsdocs/lsdocs/pull/60))
- versioned docs: lsdocs build version and the versions builtin ([#57](https://github.com/lsdocs/lsdocs/pull/57))
- [**breaking**] protocol 1.0-rc.5: hooks ordered by stage and priority ([#56](https://github.com/lsdocs/lsdocs/pull/56))
- [**breaking**] stages as labeled barriers ([#53](https://github.com/lsdocs/lsdocs/pull/53))
- *(host)* [**breaking**] collections, typed syntax nodes and parser built-ins ([#52](https://github.com/lsdocs/lsdocs/pull/52))
- *(host)* [**breaking**] schedule builds from the hook graph ([#45](https://github.com/lsdocs/lsdocs/pull/45))
- tell plugins the project's name and version ([#41](https://github.com/lsdocs/lsdocs/pull/41))
- *(host)* [**breaking**] lsdocs-runtime crate and plugin restart policy ([#31](https://github.com/lsdocs/lsdocs/pull/31))

### Fixed

- do not name a PDF plugin that does not exist ([#151](https://github.com/lsdocs/lsdocs/pull/151))
- plugin commands: the built-in's stash, and Ctrl+C waits for the plugin ([#75](https://github.com/lsdocs/lsdocs/pull/75))

### Other

- lint, format and type-check the Python code ([#126](https://github.com/lsdocs/lsdocs/pull/126))
- *(runtime)* put start_all's doc comment back on start_all ([#58](https://github.com/lsdocs/lsdocs/pull/58))
- say "project" and "output" instead of a generic "site" ([#37](https://github.com/lsdocs/lsdocs/pull/37))
