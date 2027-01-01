//! Pure state transitions. No terminal, database or network handles live here.
use crate::editor::Editor;
use burmalda_core::{Attachment, Command};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

pub fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Kind {
    User,
    Text,
    Reasoning,
    Tool,
    Error,
    Info,
}
#[derive(Default)]
pub struct Tool {
    pub name: String,
    pub args: String,
    pub call: String,
    pub finished: bool,
    pub failed: bool,
    pub expanded: bool,
}
pub struct Entry {
    pub kind: Kind,
    pub run: String,
    pub task: String,
    pub text: String,
    pub tool: Option<Tool>,
}
#[derive(Default, Clone)]
pub struct Draft {
    pub edit: Editor,
    pub images: Vec<Attachment>,
}
#[derive(Clone)]
pub struct Queued {
    pub id: String,
    pub text: String,
    pub images: Vec<String>,
}
impl Queued {
    pub fn label(&self) -> String {
        format!("{} {}", self.text, self.images.join(" "))
            .trim()
            .to_string()
    }
}
#[derive(Default)]
pub struct Chat {
    pub meta: Value,
    pub workspace: Value,
    pub branch: String,
    pub context: Value,
    pub todos: Vec<Value>,
    pub commands: Vec<Command>,
    pub files: Vec<String>,
    pub draft: Draft,
    pub queued: Vec<Queued>,
    pub entries: Vec<Entry>,
    pub active: Option<String>,
    pub account: String,
    pub compact: Option<String>,
    // None follows the bottom, Some anchors the top row despite incoming deltas.
    pub top: Option<usize>,
    pub unread: bool,
    pub selected: Option<usize>,
}
impl Chat {
    pub fn id(&self) -> &str {
        s(&self.meta, "id")
    }
    pub fn push(&mut self, kind: Kind, text: String, run: &str, task: &str) {
        self.entries.push(Entry {
            kind,
            text,
            run: run.into(),
            task: task.into(),
            tool: None,
        });
        self.unread |= self.top.is_some();
    }
    pub fn select_tool(&mut self, older: bool) {
        let mut tools = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.tool.as_ref().map(|_| i));
        self.selected = match self.selected {
            Some(pos) if older => tools.rfind(|&i| i < pos).or(Some(pos)),
            Some(pos) => tools.find(|&i| i > pos).or(Some(pos)),
            None => tools.next_back(),
        };
    }
    pub fn toggle_tool(&mut self) {
        if self.selected.is_none() {
            self.select_tool(true)
        }
        if let Some(tool) = self
            .selected
            .and_then(|i| self.entries.get_mut(i))
            .and_then(|e| e.tool.as_mut())
        {
            tool.expanded = !tool.expanded;
        }
    }
    pub fn history(&mut self, messages: &[Value]) {
        for msg in messages {
            let id = s(msg, "id");
            let parts = array(&msg["parts"]);
            if msg["role"] == "user" {
                let item = Queued {
                    id: id.into(),
                    text: parts
                        .iter()
                        .filter(|p| p["type"] == "text")
                        .map(|p| s(p, "text"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    images: parts
                        .iter()
                        .filter(|p| p["type"] == "image")
                        .map(|p| format!("[{}]", s(p, "name")))
                        .collect(),
                };
                if msg["status"] == "queued" {
                    self.queued.push(item)
                } else {
                    self.push(Kind::User, item.label(), id, "")
                }
            } else {
                for p in parts {
                    match s(p, "type") {
                        "tool_call" => self.tool(id, "", "tool_start", p),
                        "tool_result" => self.tool(id, "", "tool_end", p),
                        "text" => self.push(Kind::Text, s(p, "text").into(), id, ""),
                        "reasoning" => self.push(Kind::Reasoning, s(p, "text").into(), id, ""),
                        "error" => self.push(Kind::Error, s(p, "text").into(), id, ""),
                        _ => (),
                    }
                }
            }
        }
    }
    fn tool(&mut self, run: &str, task: &str, kind: &str, v: &Value) {
        let call = s(v, "callId");
        if kind == "tool_start" {
            self.push(Kind::Tool, String::new(), run, task);
            self.entries.last_mut().unwrap().tool = Some(Tool {
                call: call.into(),
                name: s(v, "name").into(),
                args: pretty(&v["args"]),
                ..Tool::default()
            });
        } else if let Some(entry) = self.entries.iter_mut().rev().find(|e| {
            e.run == run && e.task == task && e.tool.as_ref().is_some_and(|t| t.call == call)
        }) {
            if kind == "tool_end" {
                let tool = entry.tool.as_mut().unwrap();
                tool.finished = true;
                tool.failed = v["isError"] == true;
                entry.text = s(v, "output").into();
                if !v["diff"].is_null() {
                    entry.text.push('\n');
                    entry.text.push_str(&pretty(&v["diff"]));
                }
            } else {
                entry.text.push_str(s(v, "chunk"));
            }
        }
    }
}
pub fn pretty(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| serde_json::to_string_pretty(value).unwrap_or_default())
}

#[derive(Default)]
pub struct Requests {
    pub items: VecDeque<Request>,
}
#[derive(Default)]
pub struct Request {
    pub body: Value,
    pub index: usize,
    pub cursor: usize,
    pub selected: Vec<usize>,
    pub custom: Editor,
    pub answers: Vec<Value>,
    pub scroll: usize,
}
impl Request {
    pub fn approval(&self) -> bool {
        self.body["type"] == "approval"
    }
    pub fn question(&self) -> &Value {
        &self.body["questions"][self.index]
    }
    pub fn options(&self) -> &[Value] {
        array(&self.question()["options"])
    }
    pub fn len(&self) -> usize {
        if self.approval() {
            3
        } else {
            self.options().len() + 1
        }
    }
    pub fn toggle(&mut self) {
        if self.cursor >= self.options().len() {
            return;
        }
        if let Some(index) = self.selected.iter().position(|i| *i == self.cursor) {
            self.selected.remove(index);
        } else {
            self.selected.push(self.cursor)
        }
    }
    pub fn advance(&mut self) -> Option<Value> {
        let mut answers = vec![];
        let multiple = self.question()["multiple"] == true;
        if multiple && !self.selected.is_empty() {
            for i in &self.selected {
                answers.push(s(&self.options()[*i], "label"))
            }
        } else if self.cursor < self.options().len() {
            answers.push(s(&self.options()[self.cursor], "label"))
        }
        if (multiple || self.cursor == self.options().len()) && !self.custom.text.trim().is_empty()
        {
            answers.push(self.custom.text.trim())
        }
        if answers.is_empty() {
            return None;
        }
        self.answers.push(json!({"answers":answers}));
        self.index += 1;
        self.cursor = 0;
        self.custom = Editor::default();
        self.selected.clear();
        self.scroll = 0;
        (self.index == array(&self.body["questions"]).len()).then(|| json!(self.answers))
    }
}
#[derive(Default)]
pub struct Chats {
    pub map: HashMap<String, Chat>,
    pub current: String,
    pub requests: Requests,
}
impl Chats {
    pub fn chat(&self) -> &Chat {
        &self.map[&self.current]
    }
    pub fn edit(&mut self) -> &mut Chat {
        self.map.get_mut(&self.current).unwrap()
    }
    pub fn reduce(&mut self, v: Value) {
        let id = s(&v, "sessionId");
        let run = s(&v, "runId");
        let task = s(&v, "taskId");
        let kind = s(&v, "type");
        let Some(c) = self.map.get_mut(id) else {
            return;
        };
        if kind == "session_title" {
            c.meta["title"] = v["title"].clone();
            return;
        }
        if run.ends_with(":aux") || run.starts_with("title:") {
            return;
        }
        if kind == "run_started" {
            if let Some(old) = c.active.replace(run.into()) {
                self.requests
                    .items
                    .retain(|r| r.body["sessionId"] != id || r.body["runId"] != old)
            }
            c.account.clear();
        }
        if kind == "run_started" || (kind == "message_injected" && c.active.as_deref() == Some(run))
        {
            if let Some(pos) = c.queued.iter().position(|m| m.id == v["messageId"]) {
                let item = c.queued.remove(pos);
                c.push(Kind::User, item.label(), run, "");
            }
            return;
        }
        if kind == "context" && c.active.is_none() {
            c.compact = (v["context"]["compacting"] == true).then(|| run.into());
            c.context = v["context"].clone();
            return;
        }
        if c.active.as_deref() != Some(run) {
            return;
        }
        match kind {
            "text_delta" | "reasoning_delta" => {
                let k = if kind == "text_delta" {
                    Kind::Text
                } else {
                    Kind::Reasoning
                };
                if let Some(last) = c
                    .entries
                    .last_mut()
                    .filter(|e| e.kind == k && e.run == run && e.task == task)
                {
                    last.text.push_str(s(&v, "delta"))
                } else {
                    c.push(k, s(&v, "delta").into(), run, task)
                }
            }
            "tool_start" | "tool_output" | "tool_end" => c.tool(run, task, kind, &v),
            "context" if task.is_empty() => c.context = v["context"].clone(),
            "todo_update" => c.todos = array(&v["todos"]).to_vec(),
            "account_switch" => c.account = s(&v, "toEmail").into(),
            "approval" | "question" => {
                let cursor = if kind == "approval" { 2 } else { 0 };
                self.requests.items.push_back(Request {
                    body: v,
                    cursor,
                    ..Default::default()
                });
            }
            "run_finished" if task.is_empty() => {
                c.active = None;
                self.requests
                    .items
                    .retain(|r| r.body["sessionId"] != id || r.body["runId"] != run);
                for entry in c.entries.iter_mut().rev().take_while(|e| e.run == run) {
                    if let Some(t) = &mut entry.tool
                        && !t.finished
                    {
                        t.finished = true;
                        t.failed = true;
                    }
                }
                match s(&v, "status") {
                    "error" => c.push(Kind::Error, s(&v, "error").into(), run, ""),
                    "cancelled" => c.push(Kind::Info, "Остановлено".into(), run, ""),
                    _ => (),
                }
            }
            _ => return,
        }
        c.unread |= c.top.is_some();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(session: &str, run: &str, kind: &str, task: &str) -> Value {
        json!({"sessionId":session,"runId":run,"type":kind,"taskId":task,"callId":"x","delta":session,"chunk":task})
    }
    #[test]
    fn separate_sessions_tasks_and_stale_finishes() {
        let mut c = Chats::default();
        for id in ["a", "b"] {
            c.map.insert(id.into(), Chat::default());
            c.reduce(event(id, "1", "run_started", ""));
            c.reduce(event(id, "1", "text_delta", ""));
        }
        for task in ["one", "two"] {
            c.reduce(event("a", "1", "tool_start", task))
        }
        for task in ["two", "one"] {
            c.reduce(event("a", "1", "tool_output", task))
        }
        assert_eq!(c.map["a"].entries[1].text, "one");
        assert_eq!(c.map["a"].entries[2].text, "two");
        assert_eq!(c.map["b"].entries[0].text, "b");
        for (session, kind) in [("a", "approval"), ("b", "question"), ("a", "question")] {
            c.reduce(event(session, "1", kind, "one"))
        }
        assert_eq!(c.requests.items.len(), 3);
        c.reduce(event("a", "1", "run_finished", ""));
        assert_eq!(c.requests.items.len(), 1);
        c.reduce(event("a", "2", "run_started", ""));
        c.reduce(event("a", "1", "run_finished", ""));
        c.reduce(event("a", "1", "text_delta", ""));
        assert_eq!(c.map["a"].active.as_deref(), Some("2"));
        assert_eq!(c.map["a"].entries.len(), 3);
        assert_eq!(c.requests.items[0].body["sessionId"], "b");
    }
    #[test]
    fn nested_question_collects_multiple_and_custom() {
        let mut r = Request {
            body: json!({"questions":[{"multiple":true,"options":[{"label":"А"},{"label":"Б"}]},{"options":[]}]}),
            ..Default::default()
        };
        r.toggle();
        r.cursor = 1;
        r.toggle();
        assert!(r.advance().is_none());
        r.custom.insert("своё");
        assert_eq!(
            r.advance().unwrap(),
            json!([{"answers":["А","Б"]},{"answers":["своё"]}])
        );
    }
    #[test]
    fn injection_preserves_run_and_routes_late_output_to_the_original_call() {
        let mut c = Chats::default();
        let mut chat = Chat::default();
        chat.history(&[
            json!({"role":"user","status":"queued","id":"later","parts":[]}),
            json!({"role":"user","status":"queued","id":"now","parts":[
                {"type":"text","text":"уточнение"}, {"type":"image","name":"a.png"}
            ]}),
        ]);
        c.map.insert("a".into(), chat);
        c.reduce(event("a", "r", "run_started", ""));
        c.reduce(event("a", "r", "tool_start", ""));
        c.reduce(event("a", "r", "approval", ""));
        let inject = |run: &str| json!({"type":"message_injected","sessionId":"a","runId":run,"messageId":"now"});
        c.reduce(inject("old"));
        assert_eq!(c.map["a"].queued.len(), 2);
        c.reduce(inject("r"));
        c.reduce(inject("r"));
        c.reduce(event("a", "r", "text_delta", ""));
        let mut output = event("a", "r", "tool_output", "");
        output["chunk"] = json!("partial");
        c.reduce(output);
        let chat = &c.map["a"];
        assert_eq!(chat.active.as_deref(), Some("r"));
        assert_eq!(c.requests.items.len(), 1);
        assert_eq!(chat.queued.len(), 1);
        assert_eq!(chat.queued[0].id, "later");
        assert_eq!(chat.entries.len(), 3);
        assert_eq!(chat.entries[0].text, "partial");
        assert_eq!(chat.entries[1].kind, Kind::User);
        assert_eq!(chat.entries[1].text, "уточнение [a.png]");
        assert_eq!(chat.entries[1].run, "r");
        assert_eq!(chat.entries[2].kind, Kind::Text);

        let mut end = event("a", "r", "tool_end", "");
        end["output"] = json!("done");
        c.reduce(end);
        let entries = &c.map["a"].entries;
        assert_eq!(entries[0].text, "done");
        assert!(entries[0].tool.as_ref().unwrap().finished);
        assert_eq!(entries[2].text, "a");
    }
    #[test]
    fn queued_history_promotes_once_and_scroll_is_anchored() {
        let mut c = Chats::default();
        let mut chat = Chat::default();
        chat.history(&[
            json!({"role":"user","status":"queued","id":"q","parts":[{"type":"text","text":"hi"}]}),
        ]);
        chat.top = Some(3);
        c.map.insert("a".into(), chat);
        let mut v = event("a", "r", "run_started", "");
        v["messageId"] = json!("q");
        c.reduce(v);
        c.reduce(event("a", "r", "text_delta", ""));
        let chat = &c.map["a"];
        assert!(chat.queued.is_empty());
        assert_eq!(chat.entries[0].text, "hi");
        assert_eq!(chat.top, Some(3));
        assert!(chat.unread);
    }
}
