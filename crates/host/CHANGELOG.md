# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0](https://github.com/lsdocs/lsdocs/compare/lsdocs-host/v0.1.0...lsdocs-host/v0.2.0) - 2027-01-02

### Added

- fonts ([#147](https://github.com/lsdocs/lsdocs/pull/147))
- several output formats, and plugins that draw their nodes ([#144](https://github.com/lsdocs/lsdocs/pull/144))
- optional references are not reported (protocol 0.10.1) ([#111](https://github.com/lsdocs/lsdocs/pull/111))
- [**breaking**] warnings about doc comments name their source file ([#108](https://github.com/lsdocs/lsdocs/pull/108))
- give ids to sections a hook adds ([#87](https://github.com/lsdocs/lsdocs/pull/87))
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
- tell plugins the project's name and version ([#41](https://github.com/lsdocs/lsdocs/pull/41))
- *(host)* report unresolved references; add build -W ([#38](https://github.com/lsdocs/lsdocs/pull/38))
- *(host)* [**breaking**] send render/transform/all to every plugin with render.all ([#36](https://github.com/lsdocs/lsdocs/pull/36))
- *(host)* [**breaking**] lsdocs-runtime crate and plugin restart policy ([#31](https://github.com/lsdocs/lsdocs/pull/31))
- *(host)* [**breaking**] protocol 1.0-rc.1: project info and named host/parse ([#28](https://github.com/lsdocs/lsdocs/pull/28))
- *(host)* resolve links transformers add ([#27](https://github.com/lsdocs/lsdocs/pull/27))
- *(serve)* restart the plugins when their settings files change ([#25](https://github.com/lsdocs/lsdocs/pull/25))
- *(host)* prune what earlier builds wrote, across sessions ([#24](https://github.com/lsdocs/lsdocs/pull/24))
- *(cli)* log build progress and add key commands to serve ([#22](https://github.com/lsdocs/lsdocs/pull/22))

### Fixed

- [**breaking**] pages at one address are an error; no extra rebuild of serve ([#103](https://github.com/lsdocs/lsdocs/pull/103))
- results that depend on a directory see files added to it ([#101](https://github.com/lsdocs/lsdocs/pull/101))
- list doc comment problems in lint, and give --no-cache its own stash ([#90](https://github.com/lsdocs/lsdocs/pull/90))
- *(host)* project hooks wait only for what they depend on ([#84](https://github.com/lsdocs/lsdocs/pull/84))
- *(host)* renderer's render/transform/all first; untitled misses keep text ([#43](https://github.com/lsdocs/lsdocs/pull/43))
- *(host)* manifest tests no longer share a temp dir ([#30](https://github.com/lsdocs/lsdocs/pull/30))

### Other

- lint, format and type-check the Python code ([#126](https://github.com/lsdocs/lsdocs/pull/126))
- say "project" and "output" instead of a generic "site" ([#37](https://github.com/lsdocs/lsdocs/pull/37))

## [0.1.0](https://github.com/lsdocs/lsdocs/releases/tag/lsdocs-host/v0.1.0) - 2026-11-23

### Added

- release automation ([#3](https://github.com/lsdocs/lsdocs/pull/3))
- *(render-html)* search
- *(host)* mark generated documents
- *(host)* plugin settings in .config/ (Phase 13)
- *(apidoc)* the API documentation framework (Phase 12b)
- *(host)* result dependencies and site/parse (Phase 12a)
- *(sphinx-addons)* index page, toctree navigation and numbering, rubric (Phase 11)
- *(sphinx-addons)* syntax extensions and Sphinx's directives and roles (Phase 11)
- protocol 1.0-rc.0, finalized spec and docs site (Phase 9)
- *(parser-rst)* reStructuredText parser plugin (Phase 8e)
- lsdocs serve with incremental rebuilds and live reload (Phase 7c)
- content-hash build cache (Phase 7b)
- *(host)* normalize parsed documents (Phase 6d-2)
- add site navigation and a sitemap (Phase 6b)
- check links, fill cross-references and add backlinks (Phase 6a)
- render a real site from CommonMark with templates (Phase 4)
- add plugin SDK, host pipeline and CLI (Phase 3)

### Other

- the renamed pipeline methods
- *(protocol)* rename pipeline methods (Phase 13)
- deny unwrap, expect and panic outside tests
- parallel pipeline, faster node decoding, benchmarks (Phase 7a)
- License lsdocs under Apache-2.0 OR MIT
- Scaffold the lsdocs workspace (roadmap Phase 0)
