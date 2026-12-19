# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/lsdocs/lsdocs/compare/lsdocs/v0.1.0...lsdocs/v0.2.0) - 2026-12-19

### Added

- [**breaking**] apidoc-clang builtin replaces apidoc-c and apidoc-cpp ([#79](https://github.com/lsdocs/lsdocs/pull/79))
- [**breaking**] plugin commands: lsdocs <name> and lsdocs commands ([#69](https://github.com/lsdocs/lsdocs/pull/69))
- lsdocs lsp, a language server ([#68](https://github.com/lsdocs/lsdocs/pull/68))
- lsdocs lint ([#62](https://github.com/lsdocs/lsdocs/pull/62))
- locate diagnostics in doc comment source files ([#61](https://github.com/lsdocs/lsdocs/pull/61))
- lint findings never fail a build; summarize them in a terminal ([#60](https://github.com/lsdocs/lsdocs/pull/60))
- versioned docs: lsdocs build version and the versions builtin ([#57](https://github.com/lsdocs/lsdocs/pull/57))
- [**breaking**] protocol 1.0-rc.5: hooks ordered by stage and priority ([#56](https://github.com/lsdocs/lsdocs/pull/56))
- [**breaking**] stages as labeled barriers ([#53](https://github.com/lsdocs/lsdocs/pull/53))
- *(host)* [**breaking**] collections, typed syntax nodes and parser built-ins ([#52](https://github.com/lsdocs/lsdocs/pull/52))
- *(host)* [**breaking**] schedule builds from the hook graph ([#45](https://github.com/lsdocs/lsdocs/pull/45))
- *(cli)* add ext-ref and ext-links builtins ([#42](https://github.com/lsdocs/lsdocs/pull/42))
- tell plugins the project's name and version ([#41](https://github.com/lsdocs/lsdocs/pull/41))
- *(host)* report unresolved references; add build -W ([#38](https://github.com/lsdocs/lsdocs/pull/38))
- *(host)* [**breaking**] lsdocs-runtime crate and plugin restart policy ([#31](https://github.com/lsdocs/lsdocs/pull/31))
- *(host)* [**breaking**] protocol 1.0-rc.1: project info and named host/parse ([#28](https://github.com/lsdocs/lsdocs/pull/28))
- *(serve)* restart the plugins when their settings files change ([#25](https://github.com/lsdocs/lsdocs/pull/25))
- *(host)* prune what earlier builds wrote, across sessions ([#24](https://github.com/lsdocs/lsdocs/pull/24))
- *(cli)* [**breaking**] a builtin per Markdown dialect (parser-pulldown-cmark, parser-myst) ([#21](https://github.com/lsdocs/lsdocs/pull/21))
- *(cli)* log build progress and add key commands to serve ([#22](https://github.com/lsdocs/lsdocs/pull/22))

### Fixed

- plugin commands: the built-in's stash, and Ctrl+C waits for the plugin ([#75](https://github.com/lsdocs/lsdocs/pull/75))
- lint follow-ups: cache in --fix passes, sample site lints clean ([#65](https://github.com/lsdocs/lsdocs/pull/65))
- *(host)* renderer's render/transform/all first; untitled misses keep text ([#43](https://github.com/lsdocs/lsdocs/pull/43))

### Other

- only pkg-url in the cargo-binstall metadata ([#72](https://github.com/lsdocs/lsdocs/pull/72))
- say "project" and "output" instead of a generic "site" ([#37](https://github.com/lsdocs/lsdocs/pull/37))
- *(cli)* parsers hand text to each other (eval-rst, include :parser:) ([#29](https://github.com/lsdocs/lsdocs/pull/29))

### Added

- `lsdocs build version VERSION`, and the `versions` builtin: versioned
  docs, each version in its own folder of the output folder

## [0.1.0](https://github.com/lsdocs/lsdocs/releases/tag/lsdocs/v0.1.0) - 2026-11-23

### Added

- release automation ([#3](https://github.com/lsdocs/lsdocs/pull/3))
- tests/site, two CI jobs, ROADMAP after the split, README, AGENTS.md
- *(extras)* a plugin for lsdocs' own content features
- *(render-html)* search
- *(host)* mark generated documents
- *(render-html)* the default theme
- *(render-html)* themes, their settings and assets
- *(transform-toc)* the toc as page data
- *(render-html)* the lsd- markup contract
- *(host)* plugin settings in .config/ (Phase 13)
- *(apidoc-clang)* C and C++ API documentation with libclang (Phase 12c)
- *(apidoc-rust)* Rust API documentation from rustdoc's JSON (Phase 12c)
- *(apidoc-typescript)* TypeScript API documentation (Phase 12c)
- *(apidoc-python)* Python API documentation (Phase 12c)
- *(host)* result dependencies and site/parse (Phase 12a)
- *(sphinx-addons)* index page, toctree navigation and numbering, rubric (Phase 11)
- *(sphinx-addons)* syntax extensions and Sphinx's directives and roles (Phase 11)
- protocol 1.0-rc.0, finalized spec and docs site (Phase 9)
- *(parser-rst)* reStructuredText parser plugin (Phase 8e)
- lsdocs serve with incremental rebuilds and live reload (Phase 7c)
- content-hash build cache (Phase 7b)
- adopt the shared document shape in plugins (Phase 6d-3 to 6d-5)
- highlight code blocks with transform-highlight (Phase 6c)
- add site navigation and a sitemap (Phase 6b)
- check links, fill cross-references and add backlinks (Phase 6a)
- render a real site from CommonMark with templates (Phase 4)
- add plugin SDK, host pipeline and CLI (Phase 3)

### Fixed

- *(render-html)* theme fixes from review
- *(render-html)* group footnotes inside sections
- settings of the wrong kind are errors; stale options wording
- *(transform-links)* count label links as backlinks

### Other

- rename sdk-dynamic, built-ins behind features
- *(protocol)* rename pipeline methods (Phase 13)
- per-crate MSRV
- deny unwrap, expect and panic outside tests
- License lsdocs under Apache-2.0 OR MIT
- Scaffold the lsdocs workspace (roadmap Phase 0)
