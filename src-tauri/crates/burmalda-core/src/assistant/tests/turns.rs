use super::*;
mod queue;
mod wake;
use crate::{llm::types::Step, tests::ModelRequest};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver},
    time::timeout,
};

struct Client {
    e: Arc<Engine>,
    events: UnboundedReceiver<(String, Value)>,
    calls: UnboundedReceiver<ModelRequest>,
}

impl Client {
    fn open(path: &std::path::Path) -> Self {
        let (mut e, events) = engine(path);
        let (tx, calls) = mpsc::unbounded_channel();
        e.model_requests = Some(tx);
        Self {
            e: Arc::new(e),
            events,
            calls,
        }
    }
    async fn tool(&self, name: &str, args: Value) -> Value {
        self.e.orchestrate(name, &args).await.unwrap()
    }
    async fn create(&self) -> String {
        let chat = self.tool("create_chat", json!({"title":"Проверка"})).await;
        assert_eq!(chat["access"], "ask");
        assert_eq!(chat["workspace"]["isDefault"], true);
        chat["id"].as_str().unwrap().into()
    }
    async fn delegate(&self, session: &str, text: &str) -> Value {
        self.tool("send_to_chat", json!({"sessionId":session,"message":text}))
            .await
    }
    async fn request(&mut self) -> ModelRequest {
        timeout(Duration::from_secs(5), self.calls.recv())
            .await
            .unwrap()
            .unwrap()
    }
    async fn event(&mut self, session: &str, kind: &str) -> Value {
        timeout(Duration::from_secs(5), async {
            loop {
                let (channel, event) = self.events.recv().await.unwrap();
                if channel == "agent-event"
                    && event["sessionId"] == session
                    && event["type"] == kind
                {
                    return event;
                }
            }
        })
        .await
        .unwrap()
    }
    async fn user(&self, text: &str) -> Value {
        self.e
            .send_message(ID.into(), id(), text.into(), "offline".into(), None)
            .await
            .unwrap()
    }
    fn status(&self) -> Value {
        self.e.assistant_tasks().unwrap()[0]["status"].clone()
    }
    fn count(&self, kind: &str) -> usize {
        self.e
            .assistant_activity(None)
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == kind)
            .count()
    }
}
fn call(name: &str, args: Value) -> Step {
    Step {
        output: vec![
            json!({"type":"function_call","name":name,"call_id":id(),"arguments":args.to_string()}),
        ],
        ..Default::default()
    }
}
fn text(s: &str) -> Step {
    Step {
        text: s.into(),
        output: vec![
            json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":s}]}),
        ],
        ..Default::default()
    }
}

#[tokio::test]
async fn isolated_prompt_and_dispatch_even_for_forged_calls() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    let root = c.e.db.root(ID).unwrap().0;
    std::fs::write(root.join("AGENTS.md"), "PROJECT_SENTINEL").unwrap();
    std::fs::write(root.join("local.txt"), "FILE_SENTINEL").unwrap();
    c.tool(
        "remember",
        json!({"kind":"instruction","text":"Сохраняй формат"}),
    )
    .await;
    let note = c
        .tool("remember", json!({"kind":"note","text":"Проверка памяти"}))
        .await;
    let session = c.create().await;
    let receipt = c.delegate(&session, "Бриф").await;
    let (body, reply) = c.request().await;
    assert!(
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["name"] != "remember")
    );
    assert!(
        reply
            .send(call("remember", json!({"kind":"note","text":"injected"})))
            .is_ok()
    );
    let (_, reply) = c.request().await;
    assert_eq!(c.e.assistant_notes().unwrap().len(), 2);
    c.user("@local.txt").await;
    let (body, assistant) = c.request().await;
    let prompt = body["input"][0]["content"][0]["text"].as_str().unwrap();
    for s in [
        "Сохраняй формат",
        "Проверка памяти",
        note["id"].as_str().unwrap(),
        receipt["taskId"].as_str().unwrap(),
        "running",
    ] {
        assert!(prompt.contains(s));
    }
    assert!(!body.to_string().contains("SENTINEL"));
    let names: Vec<_> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_chats",
            "read_chat",
            "search_chats",
            "create_chat",
            "send_to_chat",
            "cancel_chat",
            "remember",
            "forget",
            "question"
        ]
    );
    assert!(
        assistant
            .send(call("write_file", json!({"path":"bad","content":"forged"})))
            .is_ok()
    );
    let (body, assistant) = c.request().await;
    assert!(
        body["input"].as_array().unwrap().last().unwrap()["output"]
            .as_str()
            .unwrap()
            .contains("недоступен")
    );
    assert!(!root.join("bad").exists());
    assert!(
        assistant
            .send(call("forget", json!({"id":note["id"]})))
            .is_ok()
    );
    let (_, assistant) = c.request().await;
    assert_eq!(c.e.assistant_notes().unwrap().len(), 1);
    assert!(assistant.send(text("ок")).is_ok());
    c.event(ID, "run_finished").await;
    assert!(reply.send(text("готово")).is_ok());
    c.event(&session, "run_finished").await;
    assert_eq!(c.status(), "done");
}

#[tokio::test]
async fn tools_validate_targets_page_history_and_preserve_lost_activity() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    for args in [
        json!({"access":"full"}),
        json!({"access":"auto"}),
        json!({"model":"bad/slug"}),
        json!({"effort":"bad"}),
        json!({"workspace":"missing"}),
        json!({"title":" "}),
    ] {
        assert!(c.e.orchestrate("create_chat", &args).await.is_err());
    }
    assert!(arguments(r#"{"sessionId":"x","sessionId":"y"}"#).is_null());
    for session in [ID, "", "not found", "unknown"] {
        for tool in ["read_chat", "cancel_chat", "send_to_chat"] {
            let mut args = json!({"sessionId":session});
            if tool == "send_to_chat" {
                args["message"] = json!("bad");
            }
            assert!(c.e.orchestrate(tool, &args).await.is_err());
        }
    }
    let s = c.create().await;
    assert_eq!(
        c.tool("list_chats", json!({})).await["chats"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    c.e.db
        .append(
            &s,
            "user",
            &[
                json!({"type":"text","text":"Найди меня"}),
                json!({"type":"file","path":"folder/info.txt","content":"HIDDEN"}),
            ],
            "offline",
        )
        .unwrap();
    c.e.db.append(&s,"assistant",&[json!({"type":"tool_result","name":"bash","output":"out","images":[{"dataUrl":"HIDDEN"}]}),json!({"type":"text","text":"я".repeat(3000)})],"offline").unwrap();
    let first = c
        .tool("read_chat", json!({"sessionId":s,"afterSeq":-1,"limit":1}))
        .await;
    assert_eq!(first["truncated"], true);
    assert_eq!(first["lastSeq"], 0);
    assert!(!first.to_string().contains("HIDDEN"));
    let second = c
        .tool(
            "read_chat",
            json!({"sessionId":s,"afterSeq":0,"includeTools":true}),
        )
        .await;
    assert_eq!(second["messages"][0]["parts"][0]["output"], "out");
    assert!(!second.to_string().contains("HIDDEN"));
    assert_eq!(second["truncated"], true);
    let search = c.tool("search_chats", json!({"query":"нАйди"})).await;
    assert_eq!(search["results"][0]["seq"], 0);
    let a = c.delegate(&s, "первый").await;
    assert_eq!(a["status"], "sent");
    let (_, old) = c.request().await;
    let b = c.delegate(&s, "второй").await;
    assert_eq!(b["status"], "forwarded");
    assert_eq!(a["taskId"], b["taskId"]);
    let (_, current) = c.request().await;
    assert!(old.is_closed());
    assert_eq!(
        c.tool("cancel_chat", json!({"sessionId":s})).await["status"],
        "cancelling"
    );
    c.event(&s, "run_finished").await;
    assert!(current.is_closed());
    assert_eq!(c.status(), "cancelled");
    assert_eq!(
        c.tool("cancel_chat", json!({"sessionId":s})).await["status"],
        "idle"
    );
    c.e.sessions_delete(s).await.unwrap();
    assert_eq!(c.status(), "lost");
    assert!(c.e.assistant_tasks().unwrap()[0]["targetSession"].is_null());
    assert_eq!(c.count("brief"), 2);
    assert_eq!(c.count("lost"), 1);
    c.e.assistant_mark_read().unwrap();
    assert_eq!(c.e.assistant_info().unwrap()["unread"], 0);
}

#[tokio::test]
async fn real_dispatch_can_delegate_while_children_cannot_use_meta_tools() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    c.user("Поручи проверку").await;
    let (_, reply) = c.request().await;
    assert!(
        reply
            .send(call("create_chat", json!({"title":"Проверка"})))
            .is_ok()
    );
    let (body, reply) = c.request().await;
    let result = &body["input"].as_array().unwrap().last().unwrap()["output"];
    let chat: Value = serde_json::from_str(result.as_str().unwrap()).unwrap();
    let s = chat["id"].as_str().unwrap();
    assert!(
        reply
            .send(call(
                "send_to_chat",
                json!({"sessionId":s,"message":"Проверь проект"})
            ))
            .is_ok()
    );
    let first = c.request().await;
    let second = c.request().await;
    let ((summary, assistant), (body, worker)) = if first.0["prompt_cache_key"] == ID {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(body["prompt_cache_key"], s);
    assert!(body.to_string().contains("Проверь проект"));
    assert!(!body.to_string().contains("Поручи проверку"));
    let receipt: Value = serde_json::from_str(
        summary["input"].as_array().unwrap().last().unwrap()["output"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(receipt["status"], "sent");
    assert_eq!(receipt["taskId"], c.e.assistant_tasks().unwrap()[0]["id"]);
    assert!(assistant.send(text("Бриф отправлен")).is_ok());
    c.event(ID, "run_finished").await;
    assert!(
        worker
            .send(call(
                "task",
                json!({"description":"Проверь","prompt":"Проверка"})
            ))
            .is_ok()
    );
    let (child, reply) = c.request().await;
    for tool in schemas() {
        assert!(
            child["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["name"] != tool["name"])
        );
    }
    assert!(
        reply
            .send(call("create_chat", json!({"title":"Недопустимо"})))
            .is_ok()
    );
    let (child, reply) = c.request().await;
    assert!(child.to_string().contains("недоступен"));
    assert!(reply.send(text("Проверено")).is_ok());
    let (_, reply) = c.request().await;
    assert!(reply.send(text("Готово")).is_ok());
    c.event(s, "run_finished").await;
    assert_eq!(c.e.sessions_list().unwrap().len(), 1);
    assert_eq!(c.status(), "done");
}

#[tokio::test]
async fn pending_and_queue_do_not_report_completion_early() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    c.e.assistant_settings_set(false).unwrap();
    let s = c.create().await;
    let a = c.delegate(&s, "задание").await;
    let (_, reply) = c.request().await;
    assert!(
        reply
            .send(call(
                "write_file",
                json!({"path":"file.txt","content":"HIDDEN"})
            ))
            .is_ok()
    );
    let approval = c.event(&s, "approval").await;
    assert_eq!(c.status(), "waiting_approval");
    let chat = c
        .tool("read_chat", json!({"sessionId":s,"includeTools":true}))
        .await;
    assert_eq!(chat["pending"]["status"], "waiting_approval");
    assert!(!chat.to_string().contains("HIDDEN"));
    c.e.approve_command(
        approval["requestId"].as_str().unwrap().into(),
        crate::Decision::Deny,
    )
    .await
    .unwrap();
    let (_, reply) = c.request().await;
    assert_eq!(c.status(), "running");
    assert!(reply.send(call("question",json!({"questions":[{"question":"Что выбрать?","options":[{"label":"да"},{"label":"нет"}]}]}))).is_ok());
    let question = c.event(&s, "question").await;
    assert_eq!(c.status(), "waiting_question");
    let chat = c.tool("read_chat", json!({"sessionId":s})).await;
    assert_eq!(chat["pending"]["status"], "waiting_question");
    assert_eq!(chat["pending"]["text"], "Что выбрать?");
    assert!(
        !c.e.assistant_info()
            .unwrap()
            .to_string()
            .contains("Что выбрать?")
    );
    c.e.sessions_model(s.clone(), "other".into(), "low".into())
        .await
        .unwrap();
    let b = c.delegate(&s, "исправление").await;
    assert_eq!(b["status"], "queued");
    assert_eq!(a["taskId"], b["taskId"]);
    assert_eq!(c.count("waiting_question"), 1);
    c.e.answer_question(question["requestId"].as_str().unwrap().into(), None)
        .await
        .unwrap();
    let (_, reply) = c.request().await;
    assert!(reply.send(text("первая часть")).is_ok());
    let (body, reply) = c.request().await;
    assert_eq!(body["model"], "other");
    assert_eq!(c.count("done"), 0);
    assert!(reply.send(text("готово")).is_ok());
    c.event(&s, "run_finished").await;
    c.event(&s, "run_finished").await;
    c.e.task_status(&s, "done");
    assert_eq!(c.count("done"), 1);
    assert_eq!(
        c.e.db
            .conn()
            .unwrap()
            .query_row("SELECT count(*) FROM assistant_inbox", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
