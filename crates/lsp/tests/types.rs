//! The generated types read and write what clients send and expect.
#![allow(clippy::unwrap_used)]

use lsdocs_lsp::types::{
    CompletionList, DidChangeTextDocumentParams, InitializeParams, PublishDiagnosticsParams,
};
use serde::{Serialize, de::DeserializeOwned};

fn round_trip<T: Serialize + DeserializeOwned>(name: &str) -> T {
    let path = format!("{}/tests/messages/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let typed: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&typed).unwrap(), value, "{name}");
    typed
}

#[test]
fn initialize_round_trip() {
    let params: InitializeParams = round_trip("initialize");
    assert_eq!(params.process_id, Some(4242));
}

#[test]
fn did_change_round_trip() {
    let params: DidChangeTextDocumentParams = round_trip("did_change");
    assert_eq!(params.content_changes.len(), 2);
}

#[test]
fn publish_diagnostics_round_trip() {
    round_trip::<PublishDiagnosticsParams>("publish_diagnostics");
}

#[test]
fn completion_round_trip() {
    let list: CompletionList = round_trip("completion");
    assert_eq!(list.items[0].label, "note");
}
