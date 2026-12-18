//! The lsdocs language server (`lsdocs lsp`): LSP 3.17 over stdio for a
//! project's sources, answered from what the host knows (the declared
//! syntax, the documents' trees and the diagnostics). See
//! `docs/superpowers/specs/2026-12-17-language-server-design.md`.

#[rustfmt::skip]
pub mod types;
pub mod actions;
pub mod complete;
pub mod definition;
pub mod diagnostics;
pub mod text;
pub mod transport;
pub mod uri;

mod log;
mod project;
mod server;

use std::fmt;

pub use log::{LogLayer, layer as log_layer};
pub use lsdocs_host::Builtins;
pub use server::run;

/// Why [`run`] ended without success.
#[derive(Debug)]
pub enum ServerError {
    /// Reading or writing a message failed.
    Transport(transport::TransportError),
    /// The client sent `exit` before `shutdown` (LSP: exit code 1).
    ExitBeforeShutdown,
    /// The input ended before `shutdown` and `exit`.
    Closed,
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "{e}"),
            Self::ExitBeforeShutdown => f.write_str("exit before shutdown"),
            Self::Closed => f.write_str("the client closed the connection before exit"),
        }
    }
}

impl std::error::Error for ServerError {}
