//! JSON-RPC 2.0 messages with LSP's `Content-Length` framing.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The method does not exist.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC: the message is not valid JSON-RPC.
pub const PARSE_ERROR: i64 = -32700;
/// The params are not what the method takes.
pub const INVALID_PARAMS: i64 = -32602;
/// A request arrived before `initialize`.
pub const SERVER_NOT_INITIALIZED: i64 = -32002;
/// The client cancelled the request.
pub const REQUEST_CANCELLED: i64 = -32800;
/// The document changed while the request was handled.
pub const CONTENT_MODIFIED: i64 = -32801;

/// The largest message body read (64 MiB): a bigger `Content-Length` is
/// an error, not an allocation.
const MAX_BODY: usize = 64 << 20;

/// A request's id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// A number.
    Int(i64),
    /// A string.
    Str(String),
    /// `null`: in an answer to a message whose id could not be read.
    Null,
}

/// A response's error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseError {
    /// The error code, e.g. [`METHOD_NOT_FOUND`].
    pub code: i64,
    /// What went wrong.
    pub message: String,
    /// More about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// A JSON-RPC message.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// A request, answered by a [`Message::Response`] with its id.
    Request {
        /// Its id.
        id: RequestId,
        /// The method.
        method: String,
        /// Its params (`null` when absent).
        params: Value,
    },
    /// A notification: no answer.
    Notification {
        /// The method.
        method: String,
        /// Its params (`null` when absent).
        params: Value,
    },
    /// The answer to a request.
    Response {
        /// The request's id.
        id: RequestId,
        /// The result, if it succeeded.
        result: Option<Value>,
        /// The error, if it failed.
        error: Option<ResponseError>,
    },
}

/// The wire form of every message.
#[derive(Serialize, Deserialize)]
struct Wire {
    jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<RequestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    params: Option<Value>,
    // `result: null` is a successful answer, so a missing result and a
    // null one differ.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ResponseError>,
}

/// Reads a present field as `Some`, `null` included.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

/// Why a message could not be read or written.
#[derive(Debug)]
pub enum TransportError {
    /// Reading or writing failed.
    Io(std::io::Error),
    /// The header is not `Content-Length: N` lines ending in a blank line.
    Header(String),
    /// The body is not a JSON-RPC message.
    Body(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "i/o: {e}"),
            Self::Header(m) => write!(f, "bad header: {m}"),
            Self::Body(m) => write!(f, "bad message: {m}"),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<std::io::Error> for TransportError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Reads the next message; `None` at the end of the input.
pub async fn read_message<R: AsyncBufRead + Unpin>(
    r: &mut R,
) -> Result<Option<Message>, TransportError> {
    let mut length = None;
    let mut line = String::new();
    let mut first = true;
    loop {
        line.clear();
        if r.read_line(&mut line).await? == 0 {
            return if first {
                Ok(None)
            } else {
                Err(TransportError::Header("input ended in a header".into()))
            };
        }
        first = false;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(TransportError::Header(format!(
                "not a header line: {line:?}"
            )));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let n: usize = value
                .trim()
                .parse()
                .map_err(|_| TransportError::Header(format!("bad length: {value:?}")))?;
            if n > MAX_BODY {
                return Err(TransportError::Header(format!("body too large: {n} bytes")));
            }
            length = Some(n);
        }
    }
    let Some(length) = length else {
        return Err(TransportError::Header("no Content-Length".into()));
    };
    let mut body = vec![0; length];
    r.read_exact(&mut body).await?;
    let wire: Wire =
        serde_json::from_slice(&body).map_err(|e| TransportError::Body(e.to_string()))?;
    decode(wire).map(Some)
}

fn decode(wire: Wire) -> Result<Message, TransportError> {
    if wire.jsonrpc != "2.0" {
        return Err(TransportError::Body(format!("jsonrpc {:?}", wire.jsonrpc)));
    }
    let params = wire.params.unwrap_or(Value::Null);
    Ok(match (wire.id, wire.method) {
        (Some(id), Some(method)) => Message::Request { id, method, params },
        (None, Some(method)) => Message::Notification { method, params },
        (Some(id), None) => Message::Response {
            id,
            result: wire.result,
            error: wire.error,
        },
        // An answer to a message whose id could not be read.
        (None, None) if wire.error.is_some() => Message::Response {
            id: RequestId::Null,
            result: None,
            error: wire.error,
        },
        (None, None) => return Err(TransportError::Body("neither id nor method".into())),
    })
}

/// Writes `message`, framed.
pub async fn write_message<W: AsyncWrite + Unpin>(
    w: &mut W,
    message: &Message,
) -> Result<(), TransportError> {
    let wire = match message.clone() {
        Message::Request { id, method, params } => Wire {
            jsonrpc: "2.0".into(),
            id: Some(id),
            method: Some(method),
            params: Some(params),
            result: None,
            error: None,
        },
        Message::Notification { method, params } => Wire {
            jsonrpc: "2.0".into(),
            id: None,
            method: Some(method),
            params: Some(params),
            result: None,
            error: None,
        },
        Message::Response { id, result, error } => Wire {
            jsonrpc: "2.0".into(),
            id: Some(id),
            method: None,
            params: None,
            // A success always carries `result`, `null` included.
            result: if error.is_none() {
                Some(result.unwrap_or(Value::Null))
            } else {
                None
            },
            error,
        },
    };
    let body = serde_json::to_vec(&wire).map_err(|e| TransportError::Body(e.to_string()))?;
    w.write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    w.write_all(&body).await?;
    w.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use tokio::io::{AsyncWriteExt, BufReader};

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }

    #[tokio::test]
    async fn reads_split_and_joined_messages() {
        let a = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let b = r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#;
        let (mut tx, rx) = tokio::io::duplex(64);
        let input = format!("{}{}", frame(a), frame(b));
        let writer = tokio::spawn(async move {
            // In small pieces: a message arrives split across reads.
            for chunk in input.as_bytes().chunks(7) {
                tx.write_all(chunk).await.unwrap();
            }
        });
        let mut rx = BufReader::new(rx);
        let first = read_message(&mut rx).await.unwrap().unwrap();
        assert!(matches!(
            first,
            Message::Request { id: RequestId::Int(1), ref method, .. } if method == "initialize"
        ));
        let second = read_message(&mut rx).await.unwrap().unwrap();
        assert!(
            matches!(second, Message::Notification { ref method, .. } if method == "initialized")
        );
        writer.await.unwrap();
        assert!(read_message(&mut rx).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn rejects_bad_headers() {
        for input in [
            "Content-Type: x\r\n\r\n{}",
            "Content-Length: many\r\n\r\n{}",
            "Content-Length: 2\r\n\r\nno",
        ] {
            let mut r = BufReader::new(input.as_bytes());
            assert!(read_message(&mut r).await.is_err(), "{input:?}");
        }
    }

    #[tokio::test]
    async fn writes_content_length_in_bytes() {
        let message = Message::Notification {
            method: "window/logMessage".into(),
            params: serde_json::json!({"type": 3, "message": "caf\u{e9}"}),
        };
        let mut out = Vec::new();
        write_message(&mut out, &message).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        let (header, body) = text.split_once("\r\n\r\n").unwrap();
        assert_eq!(header, format!("Content-Length: {}", body.len()));
        let mut r = BufReader::new(text.as_bytes());
        let back = read_message(&mut r).await.unwrap().unwrap();
        assert!(matches!(back, Message::Notification { .. }));
    }

    #[tokio::test]
    async fn responses_round_trip() {
        let ok = Message::Response {
            id: RequestId::Str("a".into()),
            result: Some(serde_json::json!(null)),
            error: None,
        };
        let failed = Message::Response {
            id: RequestId::Int(2),
            result: None,
            error: Some(ResponseError {
                code: REQUEST_CANCELLED,
                message: "cancelled".into(),
                data: None,
            }),
        };
        for message in [ok, failed] {
            let mut out = Vec::new();
            write_message(&mut out, &message).await.unwrap();
            let back = read_message(&mut BufReader::new(&out[..]))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(back, message);
        }
    }
}
