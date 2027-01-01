use serde_json::{Value, json};
use std::sync::Arc;

pub trait EventSink: Send + Sync + 'static {
    fn emit(&self, event: &str, payload: Value);
}

impl EventSink for tokio::sync::mpsc::UnboundedSender<(String, Value)> {
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.send((event.to_owned(), payload));
    }
}

pub struct Events {
    pub sink: Arc<dyn EventSink>,
    pub session: String,
    pub run: String,
    // Set for events emitted by a child `task` run: the UI nests them under
    // that tool call instead of mixing them into the parent message.
    pub task: Option<String>,
}
impl Events {
    pub fn nested(&self, task: String) -> Events {
        Events {
            sink: self.sink.clone(),
            session: self.session.clone(),
            run: self.run.clone(),
            task: Some(task),
        }
    }
    // Auxiliary model calls (context summarization) stream under a separate
    // run id so their deltas never reach the chat message being generated.
    pub fn silent(&self) -> Events {
        Events {
            sink: self.sink.clone(),
            session: self.session.clone(),
            run: format!("{}:aux", self.run),
            task: None,
        }
    }
    pub fn emit(&self, kind: &str, mut body: Value) {
        body["type"] = json!(kind);
        body["sessionId"] = json!(self.session);
        body["runId"] = json!(self.run);
        if let Some(task) = &self.task {
            body["taskId"] = json!(task);
        }
        self.sink.emit("agent-event", body);
    }
    pub fn delta(&self, kind: &str, text: &str) {
        self.emit(kind, json!({"delta":text}))
    }
}
