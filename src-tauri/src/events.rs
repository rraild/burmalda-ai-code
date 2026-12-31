use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

pub struct Events {
    pub app: AppHandle,
    pub session: String,
    pub run: String,
    // Set for events emitted by a child `task` run: the UI nests them under
    // that tool call instead of mixing them into the parent message.
    pub task: Option<String>,
}
impl Events {
    pub fn nested(&self, task: String) -> Events {
        Events {
            app: self.app.clone(),
            session: self.session.clone(),
            run: self.run.clone(),
            task: Some(task),
        }
    }
    // Auxiliary model calls (context summarization) stream under a separate
    // run id so their deltas never reach the chat message being generated.
    pub fn silent(&self) -> Events {
        Events {
            app: self.app.clone(),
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
        let _ = self.app.emit("agent-event", body);
    }
    pub fn delta(&self, kind: &str, text: &str) {
        self.emit(kind, json!({"delta":text}))
    }
}
