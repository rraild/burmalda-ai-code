use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

pub struct Events {
    pub app: AppHandle,
    pub session: String,
    pub run: String,
}
impl Events {
    pub fn emit(&self, kind: &str, mut body: Value) {
        body["type"] = json!(kind);
        body["sessionId"] = json!(self.session);
        body["runId"] = json!(self.run);
        let _ = self.app.emit("agent-event", body);
    }
    pub fn delta(&self, kind: &str, text: &str) {
        self.emit(kind, json!({"delta":text}))
    }
}
