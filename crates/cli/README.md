# lsdocs

A documentation processor: it builds docs from Markdown, reStructuredText and
the API of source code, with plugins over a protocol like the Language Server
Protocol's. The guide is at <https://lsdocs.github.io>.

Install the `lsdocs` executable with `cargo binstall lsdocs`, or with

```sh
pip install lsdocs
```

which needs no Rust. Installed this way, `apidoc-python` loads native
extension modules with the Python of the same environment, unless its
`python` setting names another: install the package to document there too.

Source: <https://github.com/lsdocs/lsdocs>. License: Apache-2.0 OR MIT.
