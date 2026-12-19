# Apidoc domain vocabularies and the C fallback

## Intent

Each apidoc plugin owns its language's documentation vocabulary: the
directives, roles and node kinds it declares are named the way that
language talks about itself, not copied from Sphinx's Python-shaped
domains. A construct the language has is a construct an author can
document by hand (`cpp:namespace` documents a namespace; it does not set
page metadata, as Sphinx's does). Authors write API docs by hand with
these directives as readily as they generate them.

apidoc-clang mimics Doxygen, so a C++ doc comment refers to a C entity as
easily as C++ code calls it: C++ references fall back to the C domain.
Like Doxygen, it is one tool for both languages: one plugin, one set of
settings, each header read once, in the language its extension (or a
per-path setting) gives it, as breathe maps Doxygen's output to Sphinx's
`c` and `cpp` domains.

This is the first of several pieces of apidoc work. Grouping (headings
within a parent's page), a per-path doc comment parser setting and a
`doxygen` preset in parser-myst come after it, each with its own design.

## Goals

- Every directive and role a domain has is declared by its language
  package, from one vocabulary; the framework adds none by itself.
- Directive names are real words, hyphenated where they are two
  (`py:auto-module`, `py:class-method`, `cpp:enum-class`).
- Role names may stay terse (they are written inline), following the
  language's own terms.
- Old (Sphinx) names stay as aliases, but only where the alias behaves
  exactly like the name it stands for.
- The site's link resolver (transform-links) holds no knowledge of any
  domain's roles; whoever declares a domain's roles says what they take.
- `cpp` references fall back to `c`, here and in other projects'
  inventories, on pages authors write and pages apidoc generates alike.
- One plugin may host several languages that live together in source
  (C and C++); apidoc-clang becomes one plugin.

## Non-goals

- Grouping, `group` tags and their settings (the next design).
- Choosing the parser per doc comment path; the `doxygen` preset.
- New `ItemKind`s or new extraction (concepts, Objective-C and the like
  stay in their issues). Items do record their construct where an
  extractor already knows it (see Constructs on items).
- Matching all of Sphinx's domains or its role semantics.

## Anti-goals

- Anything plugin-specific in the doctree. Doctree nodes may change only
  for something every plugin can use; no field exists for one plugin or
  one group of plugins. `pending_reference` keeps its fields as they are.
- An alias whose behavior differs from its canonical name.
- A catch-all directive a language did not declare.

## Approaches

Every approach shares the framework change (a declared vocabulary per
language). They differ in how transform-links learns which kinds a role
takes and which domains it searches; today it has a hard-coded table of
Sphinx's roles (`TABLE` in `transform-links/src/resolve.rs`).

- **A. References carry their own answer.** `pending_reference` would
  gain the kinds its role takes and the domains to search. Self-contained
  references, but it adds to a doctree node what only the domain plugins
  need. Rejected: it comes too close to plugin-specific doctree content.
- **B. Each domain publishes its role table (chosen).** Whoever declares
  a domain's roles writes them to a shared collection, `link-roles`;
  transform-links reads it instead of its table. References and the
  doctree do not change.
- Ruled out: keeping and renaming transform-links' table (the Sphinx
  knowledge stays in the resolver); each plugin implementing its own
  directives without the framework (indexing and resolving four times).

A second choice is how C++ reaches C within a project. The first version
of this design kept apidoc-c and apidoc-cpp as two plugins:

- **Two plugins, reading each other's index.** C++'s `apply` reads the
  `apidoc-c-index` collection. Its `generate` cannot: the host orders a
  reader after a writer only by stage, priority, or declaration within
  one plugin, never by config order, and both `generate` hooks tie. So
  generated C++ pages leave C references to transform-links, or C++'s
  `generate` takes a later priority to be ordered after C's. Either way
  the same headers are configured and parsed twice, and `extern "C"`
  items need a cross-plugin priority rule.
- **One plugin hosting both languages (chosen).** A language family: its
  hooks are one plugin's, so the C index exists before C++ resolves
  anything, in every stage; one configuration; one parse per header.

## Design

### The vocabulary (lsdocs-apidoc)

`Language::objects()` and `Language::roles()` are replaced by one
declaration, `Language::vocabulary() -> Vocabulary`, which says:

- **Constructs:** a name (`class-method`), the `ItemKind` it is, its
  object type (the `link-targets` `kind` and inventory type: Sphinx's
  object type where Sphinx has one, `classmethod` for `class-method`,
  else the construct name), and what the construct gets:
  - a describe directive `<domain>:<name>` (documents one by hand; its
    content may nest the constructs inside it, so `cpp:namespace` holds
    its members and `py:class` its methods);
  - an auto directive `<domain>:auto-<name>` (places the generated
    documentation of the item named in its argument; if that item is
    another kind, a warning, and nothing is placed);
  - whether it is a scope construct (a module, header or namespace):
    described with content, it is the scope of that content only;
    described without content, it is the current scope until the next
    scope directive or the end of the page, as `py:module` is today.
    (My call: it matches how nesting reads in both rST and MyST.) One
    on the page is named in full; one in the content of another item
    is named inside it (`cpp:namespace:: inner` in `outer`'s content is
    `outer::inner`), as namespaces nest in source.
- **A scope directive** per language that has named scopes, which sets
  the current scope without documenting anything: `current-module` (py,
  rs, ts), `current-namespace` (cpp); C has none, its names being global.
  Its argument is the qualified name. A header is a scope construct that
  does not qualify names (see C linkage): describing one documents it and
  sets no scope.
- **Roles:** a name and the object types it takes (empty: any of the
  domain). Only declared roles exist; construct names are not roles
  unless a vocabulary declares them (`rs:method` is both). A
  reference's link text gets `()` when its target is a function, method
  or constructor and its role takes one of those, whatever else it takes
  (`{ts:func}` shows `area()` for a function and `Shape` for a class;
  `obj` and macro links never show `()`, as Sphinx's `:obj:` and
  `:c:macro:` do not).
- **Aliases:** an old directive or role name and the canonical name it
  stands for. Aliases are declared as their own directives and roles
  (so editors know them) whose description names the canonical one.
- **Domain alias:** another domain name whose directives and roles mean
  this domain's (`js` for `ts`).
- **Fallback domains:** the domains this domain's references search after
  its own, in order (`cpp`: `["c"]`). Each must be a domain of the same
  plugin (see Language families); `Vocabulary::problems` reports one
  that is not.

The framework builds every directive and role declaration from the
vocabulary, and nothing else: `module`, `currentmodule` and `auto` are no
longer added to every domain. `primary` still adds unprefixed roles.

#### Constructs on items

Several constructs share an `ItemKind` (Python's `method`,
`class-method` and `static-method` are all `Method`; C++'s `enum`,
`enum-class` and `enum-struct` are all `Enum`). Items gain an optional
construct name, set where the extractor already knows it: Python's
`@classmethod` and `@staticmethod`, C++'s scoped enums, C/C++ headers. An
auto directive checks the item's construct when it is set and its
`ItemKind` otherwise; a kind's generic construct (the first of that kind
declared) takes every finer construct of its kind, as Sphinx's
`automethod` documents class methods: `py:auto-method` takes a
`class-method`; `py:auto-class-method` takes only those. Without a
construct, the kind decides: `py:auto-exception` takes any class, as
nothing in a static read tells an exception or a decorator apart
reliably. Roles
match object types, so `py:exc` takes classes, as Sphinx's lenient
resolution does. (My call: it adds no extraction, and the strict check
applies wherever the facts exist.)

The framework's node kinds (`api-item`, `api-kind`, `api-scope`,
`api-auto`) stay shared. A language declares its own node kinds only when
it needs one; none does in this work.

### The vocabularies

Canonical directive constructs, roles, and aliases. Each construct gets a
describe and an auto directive unless marked.

| Domain | Constructs | Roles | Aliases |
|---|---|---|---|
| `py` | module (scope), class, exception, function, method, class-method, static-method, property, attribute, variable, constant, type-alias, decorator | `func` (function, method, class-method, static-method, decorator), `class` (class, exception), `exc`, `attr` (attribute, property), `data` (variable, constant), `const` (variable, constant, attribute), `mod`, `type`, `obj` (any) | `meth` = `func`; `currentmodule` = `current-module`; `data` (directive) = `variable`; `classmethod`, `staticmethod`, `automodule`, `autoclass`, `autofunction`, ... = their hyphenated forms |
| `rs` | module (scope), struct, enum, variant, union, trait, function, method, field, constant, static, type-alias, macro | rustdoc's link prefixes: `fn` (function, method), `method` (= `fn`), `mod`, `struct`, `enum`, `union`, `trait`, `type` (struct, enum, union, trait, type-alias), `const`, `static`, `macro`, `field`, `variant`, `obj` | `currentmodule` = `current-module` |
| `ts` | module (scope), namespace (scope), class, interface, function, method, property, variable, type-alias, enum | `func` (function, class), `meth`, `class`, `interface`, `type` (type-alias, class, interface, enum), `enum`, `attr`, `data`, `mod` (module, namespace), `obj` | domain `js` = `ts`; `currentmodule` = `current-module`; `data` (directive) = `variable`; `attribute` (directive) = `property` |
| `c` | header (scope, no auto directive), function, struct, union, enum, enumerator, member, variable, type-alias, macro | `func`, `struct`, `union`, `enum`, `enumerator`, `member`, `var`, `data`, `macro`, `type`, `obj` | `var` (directive) = `variable`; `type` (directive) = `type-alias` |
| `cpp` | the C set, plus namespace (scope), class, enum-class, enum-struct, concept | the C set, plus `class`, `concept`, `any`; `class` and `struct` each take classes and structs, `enum` takes scoped enums too | as C; `cpp:namespace` has no alias (Sphinx's only set the scope) |

Roles keep each language's terse names: Python's `func` takes any
callable (a method is a function defined in a class) and `meth` is its
exact alias; Rust's are rustdoc's intra-doc link prefixes; TypeScript, C
and C++ have no such convention, so today's names stay. The table lists
what roles take in construct terms; each plugin writes them as object
types.

Every item an extractor produces has one of its language's constructs,
so an auto directive can place it and the roles reach it; kinds a
language has no construct for take the nearest one:

- Python: a package is a `module`, an enum a `class`, an enum member an
  `attribute`. An ALL_CAPS module name is a `constant`, whose kind is
  variable: Python has no constants, so `py:auto-variable` (`autodata`)
  places constants too, while `py:auto-constant` takes only them.
- Rust: attribute and derive macros are `macro`s, a trait alias a
  `trait`, an extern type a `type-alias`; a re-export takes the
  construct of what it re-exports (one of a primitive or keyword has
  none, and `rs:obj` links it).
- TypeScript: a `const` is a `variable`, a class field a `property`, a
  constructor a `method`. Enum members are placed with their enum.
- C and C++: methods, constructors, destructors and conversion functions
  are `function`s, `const` and `constexpr` variables `variable`s, and an
  anonymous enum's constants `enumerator`s.

The TypeScript domain is renamed `js` → `ts` (anchors become `ts.x`; its
`objtype` branches follow), with `js` as its domain alias.

### Language families (lsdocs-apidoc)

A plugin hosts one or more languages, each with its own domain,
vocabulary, `describe` and `signature`. One language is a family of one:
Python, Rust and TypeScript stay as they are. apidoc-clang is a family of
`c` and `cpp`.

- **One extraction.** The family extracts once; each item it returns
  names its domain (top-level items carry it; members inherit it).
- **One set of hooks.** `collect`, `generate` and `apply` handle every
  domain of the family. The plugin's syntax declares each language's
  directives and roles; a page is sent to it if it uses any of them.
- **One index,** `apidoc-<plugin>-index`, holding every domain's entries
  (each entry records its domain). Fallback lookups read it, so a `cpp`
  role falls back to `c` in `apply` and on generated pages alike; no
  plugin reads another's index.
- **Settings** are the family's: one settings file. The framework's
  settings apply to every domain, except:
  - `output`, defaulting to `api/<domain>` per domain; a table per domain
    overrides it (`[cpp] output = "api/cxx"`), and `title` likewise;
  - `primary`: in a family of one, a flag as today; in a family of
    several, the name of the one domain whose roles are also unprefixed
    (`primary = "cpp"`), since its domains share role names. `true`
    there is an error listing the domain names.
- **Pages** are written only for domains with items: a C++-only
  apidoc-clang project gets no empty C index page. A family of one keeps
  its index page even when empty.
- **link-roles** and **link-targets** are written per domain, as before.

### Header languages (apidoc-clang)

The plugin is one builtin, `apidoc-clang`, with one executable,
`lsdocs-apidoc-clang`; `apidoc-c` and `apidoc-cpp` go away. Its settings:

```toml
paths = ["include/mylib", { path = "include/compat", language = "cpp" }]
args = ["-DMYLIB_API="]
extensions = { h = "cpp" }
```

- **A header's language** is the one its extension maps to: `.h` is `c`;
  `.hh`, `.hpp`, `.hxx`, `.h++`, `.ipp` and `.tpp` are `cpp`.
  `extensions` changes or adds mappings for the whole project (a C++
  project whose headers are `.h`); a `paths` entry's `language` sets it
  for every header at or below that path, and wins over `extensions`.
  (The user's choice: it follows breathe's `breathe_domain_by_extension`
  and `breathe_domain_by_file_pattern`.) A path's `language` decides
  which language, never which files: a directory walk keeps only files
  whose extension is mapped, and skips the rest (sources, READMEs)
  silently. A header given by name with an unmapped extension and no
  `language`, or an unmapped header-like file in a walk (`.inl`,
  `.inc`, `.ixx`), is skipped with a warning naming the setting.
- **Each header is parsed once,** in its language (`-x c -std=c17` or
  `-x c++ -std=c++20`, then `args`), and its items go to that domain.
  `c_args` and `cpp_args` add arguments for one language only. (My call:
  standards and defines often differ between the two.)
- **Names and pages** are as in C linkage below; each domain's pages go
  under its own `output`. A header is named by its file name with its
  extension (`geo.hpp`, anchor `cpp.geo.hpp`), so it never shares a page
  or an anchor with a namespace or a type of the same stem (`namespace
  geo`, `struct point` in `point.h`). A namespace opened in several
  headers is one item, with one page of its own.

### The `link-roles` collection

A project collection, written by every plugin that declares a domain's
roles and read by transform-links. One entry per role:

```json
{ "domain": "cpp", "role": "func", "kinds": ["function"],
  "domains": ["cpp", "c"] }
```

- `kinds`: the object types (`link-targets` entry `kind`) it takes;
  empty takes any.
- `domains`: the domains searched, in order; the role's own first.
  A domain alias's roles search the domain they alias, then their own
  (`js:func` searches `ts`, then `js`, so Sphinx JavaScript inventories
  stay reachable).
- Entries for one domain and role are united: their `kinds` together,
  their `domains` in order of first appearance; an entry taking any kind
  keeps the union taking any. A configured language
  plugin therefore widens what ext-ref's Sphinx table takes instead of
  hiding it, and `:py:func:` still reaches an inventory's methods. (My
  call: with "lowest priority wins", a configured plugin would have to
  repeat every inventory object type itself.)

Who writes it:

- **apidoc** (each language plugin, from its vocabulary), in its project
  hook that writes `link-targets`, whether or not `generate` is on.
- **ext-ref**, for each domain its inventories hold, Sphinx's role
  tables for that domain (what transform-links' table held), except
  that `py:func` and `py:meth` take every Python callable, as the Python
  plugin's do and as Sphinx's own lookup finds them; so `:py:func:`
  reaches an inventory's method with or without the Python plugin.
- **sphinx-addons**, for the `rst` roles it declares.
- **transform-links** adds its own entries for the `std` roles it
  resolves itself (`ref`, `numref`, `keyword`, `option`, `doc`, `term`,
  ...), united with the collection's as if they were written to it.

transform-links resolves a `pending_reference` by its `(domain, role)`
entry: it searches each domain in `domains` in order (all of a domain's
locality and scope rules apply within each), taking entries of `kinds`.
With no entry, the role takes entries whose kind is the role's name, in
its own domain only (today's fallback). The domainless `any` role still
takes every kind of every domain; a domain's own `any` (`cpp:any`) is an
ordinary entry, with no kinds and its domain's search order (today
transform-links treats every role named `any` as the domainless one).
The table in `resolve.rs` is removed.

Within one project, apidoc resolves a role against its domain's entries
first; on a miss it tries the fallback domains' entries in its own index
before leaving a `pending_reference`, on written and generated pages
alike, so a `cpp` reference to a C function documented by the same
plugin links even without transform-links.

### C linkage (apidoc-clang)

A header is a page and a scope for describing, not part of a name: C has
one global namespace, and C++ qualifies names only by namespaces and
classes. So qualified names, `link-targets` names and anchors drop the
header (`add`, not `mylib/foo::add`; `c.add`), in both the `c` and `cpp`
plugins. Other projects' references and Sphinx inventories use these
bare names. (My call: today's header-qualified names cannot be reached
by name from another project.)

Items inside `extern "C"` blocks of a `cpp` header (today flattened into
their parent, linkage dropped) are marked as having C linkage
(`extra["linkage"] = "C"`), as are the items of namespaces inside such
a block; record members and the items of an `extern "C++"` block nested
in one are not. They are documented as `cpp` items and are
also `c`'s, by their unqualified name, at the same page and anchor (the
framework's `Family::also_in`), so `c` roles and other projects' C
references find them. A header
has one language, so no header yields both a `c` item and a C-linkage
`cpp` item for the same name; no priority rule is needed. (A C header
whose `extern "C"` sits behind `#ifdef __cplusplus` is parsed as C, where
the guard is off: its items are plain `c` items.)

## Repos and order

1. **lsdocs-apidoc** (the vocabulary, language families, the
   `link-roles` writer, fallback lookup within a family) and
   **lsdocs-transform-links** (reads `link-roles`, drops its table):
   independent of each other.
2. **The four language plugins** (their vocabularies, docs, tests;
   apidoc-clang as one family with header languages and linkage),
   **ext-ref** (writes Sphinx's tables) and **sphinx-addons** (`rst`
   roles), on the new apidoc and transform-links; **lsdocs** (the CLI's
   builtins: `apidoc-clang` replaces `apidoc-c` and `apidoc-cpp`), after
   apidoc-clang.
3. **lsdocs.github.io**: the plugin pages' domain sections, the
   transform-links and ext-ref sections, authoring docs that name
   directives.

No migration notes: breaking changes go in the PR bodies.

## Testing

- Framework: a test language's vocabulary produces exactly its declared
  directives and roles (no `module`/`currentmodule`/`auto` unless
  declared); an auto directive on an item of another kind warns and
  places nothing; in a family of two, a role falls back to the other
  domain, on a written page and on a generated one; a fallback to a
  domain outside the family is a vocabulary problem; aliases behave like
  their canonical names.
- transform-links: resolution from `link-roles` entries (kinds, domain
  order, united entries), the no-entry fallback, domainless `any`
  versus `cpp:any`.
- Scope: after a `cpp:namespace` block with content closes, a later
  sibling is not in that namespace.
- Each plugin: its declared vocabulary (snapshot of directive and role
  names), a describe/auto/role round trip per construct family.
- apidoc-clang: a `cpp` doc comment's `\ref` to a function of a `.h`
  header links (on the generated page, without transform-links); an
  `extern "C"` function in a C++ header is a `c` link target; with
  `extensions = { h = "cpp" }` a `.h` header's items are `cpp`; a
  `paths` entry's `language` wins over `extensions`; an unmapped
  extension warns.
- ext-ref: a `:py:func:` to a method in an inventory resolves, with and
  without the Python plugin configured; a `:js:func:` reaches a Sphinx
  JavaScript inventory with the TypeScript plugin configured.
- apidoc-clang: C and C++ names and anchors carry no header; a header
  and a namespace or type of the same stem get distinct pages and
  anchors; a walk over a directory with sources and a README warns
  nothing.

## Left to the builder

- The exact Rust types of `Vocabulary` and its builder API.
- Where the `link-roles` collection handle lives (transform-links exports
  `LINK_TARGETS` today; the same pattern fits).
- Diagnostic wording.
- The Rust shape of a family (a trait over several languages, or a list
  of them with a shared extractor), as long as one language stays a
  family of one with no extra code.
