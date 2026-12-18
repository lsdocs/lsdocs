//! What the language server uses: the generator emits these messages and
//! every type they reach, nothing else. Add a method here and run
//! `nur gen lsp` to use it.

/// Requests and notifications, by method.
pub const METHODS: &[&str] = &[
    "initialize",
    "initialized",
    "shutdown",
    "exit",
    "$/cancelRequest",
    "textDocument/didOpen",
    "textDocument/didChange",
    "textDocument/didSave",
    "textDocument/didClose",
    "textDocument/publishDiagnostics",
    "textDocument/completion",
    "textDocument/hover",
    "textDocument/definition",
    "textDocument/codeAction",
    "workspace/didChangeWatchedFiles",
    "client/registerCapability",
    "window/logMessage",
    "window/showMessage",
];

/// Types no allowlisted message names directly (a registration's options
/// are `LSPAny` on the wire).
pub const EXTRA: &[&str] = &["DidChangeWatchedFilesRegistrationOptions"];

/// Aliases that are any JSON value: `serde_json::Value`, not generated.
pub const ANY: &[&str] = &["LSPAny", "LSPObject", "LSPArray"];
