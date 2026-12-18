//! `lsdocs lsp` end to end: the binary as a child process, speaking LSP
//! over its stdin and stdout, on a small project.

#![cfg(feature = "parser-rst")]
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use lsdocs_lsp::transport::{Message, RequestId, read_message, write_message};
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::process::{ChildStdin, ChildStdout};

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");

fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    format!(
        "file:///{}",
        path.trim_start_matches('/').replace(' ', "%20")
    )
}

struct Client {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: i64,
}

impl Client {
    async fn send(&mut self, message: Message) {
        write_message(&mut self.input, &message).await.unwrap();
    }

    async fn notify(&mut self, method: &str, params: Value) {
        self.send(Message::Notification {
            method: method.into(),
            params,
        })
        .await;
    }

    async fn next(&mut self) -> Message {
        let read =
            tokio::time::timeout(Duration::from_secs(60), read_message(&mut self.output)).await;
        assert!(read.is_ok(), "lsdocs lsp answers in time");
        read.unwrap().unwrap().unwrap()
    }

    /// Sends a request and returns its result; notifications on the way are
    /// dropped and server requests answered with `null`.
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = RequestId::Int(self.next_id);
        self.send(Message::Request {
            id: id.clone(),
            method: method.into(),
            params,
        })
        .await;
        loop {
            match self.next().await {
                Message::Response {
                    id: got,
                    result,
                    error,
                } if got == id => {
                    assert!(error.is_none(), "{method}: {error:?}");
                    return result.unwrap_or(Value::Null);
                }
                Message::Request { id, .. } => {
                    self.send(Message::Response {
                        id,
                        result: Some(Value::Null),
                        error: None,
                    })
                    .await;
                }
                _ => {}
            }
        }
    }

    /// Waits for diagnostics on `uri` that pass `check`.
    async fn published(&mut self, uri: &str, check: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        loop {
            if let Message::Notification { method, params } = self.next().await
                && method == "textDocument/publishDiagnostics"
                && params["uri"] == uri
            {
                let list = params["diagnostics"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if check(&list) {
                    return list;
                }
            }
        }
    }
}

#[tokio::test]
async fn lsp_end_to_end() {
    let root = std::env::temp_dir().join(format!("lsdocs-cli-lsp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(
        root.join("lsdocs.toml"),
        "[[plugins]]\nname = \"rst\"\nbuiltin = \"parser-rst\"\n",
    )
    .unwrap();
    let text = "Title\n=====\n\nSee Title_ here   \n";
    std::fs::write(root.join("docs/index.rst"), text).unwrap();
    let index = uri(&root.join("docs/index.rst"));

    let mut child = tokio::process::Command::new(LSDOCS)
        .arg("lsp")
        .current_dir(&root)
        .env_remove("LSDOCS_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut client = Client {
        input: child.stdin.take().unwrap(),
        output: BufReader::new(child.stdout.take().unwrap()),
        next_id: 0,
    };
    let init = client
        .request(
            "initialize",
            json!({"processId": null, "rootUri": uri(&root), "capabilities": {}}),
        )
        .await;
    assert_eq!(init["serverInfo"]["name"], "lsdocs");
    client.notify("initialized", json!({})).await;

    client
        .notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": index, "languageId": "restructuredtext", "version": 1, "text": text}}),
        )
        .await;
    let found = client
        .published(&index, |l| {
            l.iter().any(|d| d["code"] == "trailing-whitespace")
        })
        .await;
    let diagnostic = found
        .iter()
        .find(|d| d["code"] == "trailing-whitespace")
        .unwrap();
    assert_eq!(diagnostic["range"]["start"]["line"], 3);

    // The fix, as a quick fix and in "fix all".
    let actions = client
        .request(
            "textDocument/codeAction",
            json!({
                "textDocument": {"uri": index},
                "range": diagnostic["range"],
                "context": {"diagnostics": [diagnostic]},
            }),
        )
        .await;
    let kinds: Vec<&str> = actions
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"quickfix"), "{actions}");
    assert!(kinds.contains(&"source.fixAll.lsdocs"), "{actions}");

    // Fixing the text clears it.
    let fixed = "Title\n=====\n\nSee Title_ here\n\n.. no\n";
    client
        .notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": index, "version": 2}, "contentChanges": [{"text": fixed}]}),
        )
        .await;
    client
        .published(&index, |l| {
            !l.iter().any(|d| d["code"] == "trailing-whitespace")
        })
        .await;

    // Directive names after `.. `.
    let list = client
        .request(
            "textDocument/completion",
            json!({"textDocument": {"uri": index}, "position": {"line": 5, "character": 5}}),
        )
        .await;
    let items = list["items"].as_array().unwrap();
    let note = items.iter().find(|i| i["label"] == "note");
    assert!(note.is_some(), "{list}");
    // parser-rst's own description.
    let doc = note.unwrap()["documentation"]["value"]
        .as_str()
        .unwrap_or_default();
    assert!(doc.starts_with("A note"), "{list}");

    // The reference leads to its section (from the build after opening).
    let at = json!({"textDocument": {"uri": index}, "position": {"line": 3, "character": 5}});
    let mut found = Value::Null;
    for _ in 0..100 {
        found = client.request("textDocument/definition", at.clone()).await;
        if !found.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(found["uri"], index, "{found}");
    assert_eq!(found["range"]["start"]["line"], 0, "{found}");

    assert_eq!(client.request("shutdown", Value::Null).await, Value::Null);
    client.notify("exit", Value::Null).await;
    let status = tokio::time::timeout(Duration::from_secs(30), child.wait()).await;
    assert!(status.is_ok(), "lsdocs lsp exits");
    assert!(status.unwrap().unwrap().success());
    let _ = std::fs::remove_dir_all(&root);
}
