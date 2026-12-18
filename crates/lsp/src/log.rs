//! Log events at info and above also go to the client, as
//! `window/logMessage`: add [`layer`] to the `tracing` subscriber.

use std::fmt::Write as _;
use std::sync::Mutex;

use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

use crate::transport::Message;

/// Where log messages go while a server runs.
static SINK: Mutex<Option<UnboundedSender<Message>>> = Mutex::new(None);

pub(crate) fn attach(out: UnboundedSender<Message>) {
    if let Ok(mut sink) = SINK.lock() {
        *sink = Some(out);
    }
}

pub(crate) fn detach() {
    if let Ok(mut sink) = SINK.lock() {
        *sink = None;
    }
}

/// A `tracing` layer sending events at info and above to the client of
/// the running server, if any.
pub fn layer() -> LogLayer {
    LogLayer
}

/// See [`layer`].
#[derive(Debug, Clone, Copy)]
pub struct LogLayer;

struct Text(String);

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }
}

impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let level = *event.metadata().level();
        if level > Level::INFO {
            return;
        }
        let Ok(sink) = SINK.lock() else {
            return;
        };
        let Some(out) = sink.as_ref() else {
            return;
        };
        let mut text = Text(String::new());
        event.record(&mut text);
        let kind = match level {
            Level::ERROR => 1,
            Level::WARN => 2,
            _ => 3,
        };
        let _ = out.send(Message::Notification {
            method: "window/logMessage".into(),
            params: json!({"type": kind, "message": text.0}),
        });
    }
}
