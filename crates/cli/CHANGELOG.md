# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/lsdocs/lsdocs/compare/lsdocs/v0.1.0...lsdocs/v0.2.0) - 2027-01-02

### Added

- formulas as MathML ([#152](https://github.com/lsdocs/lsdocs/pull/152))
- fonts ([#147](https://github.com/lsdocs/lsdocs/pull/147))
- LaTeX output ([#145](https://github.com/lsdocs/lsdocs/pull/145))
- several output formats, and plugins that draw their nodes ([#144](https://github.com/lsdocs/lsdocs/pull/144))
- icons and custom admonitions ([#139](https://github.com/lsdocs/lsdocs/pull/139))
- toctree captions and tiers in the navigation menu ([#138](https://github.com/lsdocs/lsdocs/pull/138))
- API pages show scope and list their items ([#136](https://github.com/lsdocs/lsdocs/pull/136))
- *(cli)* publish the executable on PyPI ([#129](https://github.com/lsdocs/lsdocs/pull/129))
- Lua API documentation built in (apidoc-lua) ([#115](https://github.com/lsdocs/lsdocs/pull/115))
- [**breaking**] warnings about doc comments name their source file ([#108](https://github.com/lsdocs/lsdocs/pull/108))
- update the plugins for Doxygen's sections, anchors and automatic links ([#107](https://github.com/lsdocs/lsdocs/pull/107))
- update the TypeScript plugin for path aliases ([#106](https://github.com/lsdocs/lsdocs/pull/106))
- update the API plugins for overload comments ([#105](https://github.com/lsdocs/lsdocs/pull/105))
- update the API plugins for generated pages ([#102](https://github.com/lsdocs/lsdocs/pull/102))
- update the API plugins for the directive options ([#99](https://github.com/lsdocs/lsdocs/pull/99))
- update the API plugins for re-exports ([#97](https://github.com/lsdocs/lsdocs/pull/97))
- update the API plugins for documentation from elsewhere ([#96](https://github.com/lsdocs/lsdocs/pull/96))
- [**breaking**] read Doxygen and JSDoc doc comments ([#93](https://github.com/lsdocs/lsdocs/pull/93))
- [**breaking**] group API items ([#88](https://github.com/lsdocs/lsdocs/pull/88))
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

- do not name a PDF plugin that does not exist ([#151](https://github.com/lsdocs/lsdocs/pull/151))
- let a site's stylesheet set the fonts and main colors ([#149](https://github.com/lsdocs/lsdocs/pull/149))
- [**breaking**] pages at one address are an error; no extra rebuild of serve ([#103](https://github.com/lsdocs/lsdocs/pull/103))
- update the API plugins for internal text and mentioned tags ([#94](https://github.com/lsdocs/lsdocs/pull/94))
- document all members of repeated TypeScript interfaces ([#92](https://github.com/lsdocs/lsdocs/pull/92))
- update the API plugins ([#91](https://github.com/lsdocs/lsdocs/pull/91))
- list doc comment problems in lint, and give --no-cache its own stash ([#90](https://github.com/lsdocs/lsdocs/pull/90))
- plugin commands: the built-in's stash, and Ctrl+C waits for the plugin ([#75](https://github.com/lsdocs/lsdocs/pull/75))
- lint follow-ups: cache in --fix passes, sample site lints clean ([#65](https://github.com/lsdocs/lsdocs/pull/65))
- *(host)* renderer's render/transform/all first; untitled misses keep text ([#43](https://github.com/lsdocs/lsdocs/pull/43))

### Other

- update render-html, with its stylesheets from Sass ([#141](https://github.com/lsdocs/lsdocs/pull/141))
- update render-html ([#140](https://github.com/lsdocs/lsdocs/pull/140))
- lint, format and type-check the Python code ([#126](https://github.com/lsdocs/lsdocs/pull/126))
- bump the API plugins ([#104](https://github.com/lsdocs/lsdocs/pull/104))
- protocol 0.9.0, hand-written API pages ([#85](https://github.com/lsdocs/lsdocs/pull/85))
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
