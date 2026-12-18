//! The lsdocs language server (`lsdocs lsp`): LSP 3.17 over stdio for a
//! project's sources, answered from what the host knows (the declared
//! syntax, the documents' trees and the diagnostics). See
//! `docs/superpowers/specs/2026-12-17-language-server-design.md`.

#[rustfmt::skip]
pub mod types;
pub mod diagnostics;
pub mod text;
pub mod transport;
