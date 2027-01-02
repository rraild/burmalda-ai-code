use super::*;
mod compact;
use crate::llm::types::Step;
use serde_json::json;

// The test controls exactly when each model response completes. No HTTP or sleeps.
struct Chat {
    state: Arc<Engine>,
    session: String,
    requests: mpsc::UnboundedReceiver<ModelRequest>,
    events: mpsc::UnboundedReceiver<(String, Value)>,
    _dir: tempfile::TempDir,
}

impl Chat {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (mut state, events) = engine(dir.path());
        let (tx, requests) = mpsc::unbounded_channel();
        state.model_requests = Some(tx);
        let session = state.sessions_create(None).unwrap();
        state
            .sessions_rename(session.clone(), "Test".into())
            .unwrap();
        Self {
            state: Arc::new(state),
            session,
            requests,
            events,
            _dir: dir,
        }
    }

    async fn send(&self, text: &str) -> Value {
        self.state
            .send_message(
                self.session.clone(),
                text.into(),
                text.into(),
                "offline".into(),
                None,
            )
            .await
            .unwrap()
    }

    async fn request(&mut self) -> ModelRequest {
        tokio::time::timeout(Duration::from_secs(5), self.requests.recv())
            .await
            .unwrap()
            .unwrap()
    }

    async fn event(&mut self, kind: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (_, e) = self.events.recv().await.unwrap();
                if e["runId"].as_str().is_some_and(|id| id.ends_with(":aux")) {
                    continue;
                }
                if e["type"] == kind {
                    return e;
                }
                assert_ne!(e["type"], "run_finished", "{e}");
            }
        })
        .await
        .unwrap()
    }
}

fn tool(id: &str, name: &str, args: Value) -> Step {
    Step {
        output: vec![
            json!({"type":"function_call","call_id":id,"name":name,"arguments":args.to_string()}),
        ],
        ..Default::default()
    }
}

fn text(answer: &str) -> Step {
    Step {
        text: answer.into(),
        output: vec![
            json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":answer}]}),
        ],
        ..Default::default()
    }
}

#[tokio::test]
async fn continues_past_fifty_steps_until_final_answer() {
    let mut chat = Chat::new();
    let run = chat.send("start").await;
    for i in 0..55 {
        let (_, response) = chat.request().await;
        assert!(
            response
                .send(tool(&format!("call{i}"), "todoread", json!({})))
                .is_ok()
        );
    }
    let (body, response) = chat.request().await;
    assert_eq!(
        body["input"].as_array().unwrap().last().unwrap()["call_id"],
        "call54"
    );
    assert!(response.send(text("done")).is_ok());
    let end = chat.event("run_finished").await;
    assert_eq!(end["runId"], run["runId"]);
    assert_eq!(end["status"], "ok");
}

#[tokio::test]
async fn followups_redirect_generation_in_order_and_stop_preserves_unread_input() {
    let mut chat = Chat::new();
    let run = chat.send("start").await;
    let (_, original) = chat.request().await;
    let (root, _) = chat.state.db.root(&chat.session).unwrap();
    std::fs::write(root.join("note.txt"), "snapshot").unwrap();
    assert_eq!(chat.send("@note.txt").await["status"], "forwarded");
    std::fs::remove_file(root.join("note.txt")).unwrap();
    assert_eq!(chat.send("second").await["status"], "forwarded");
    let (body, pending) = chat.request().await;
    assert!(original.is_closed());
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 4);
    assert!(
        input[2]["content"][1]["text"]
            .as_str()
            .unwrap()
            .contains("snapshot")
    );
    assert_eq!(input[3]["content"][0]["text"], "second");
    for id in ["@note.txt", "second"] {
        let e = chat.event("message_injected").await;
        assert_eq!(e["runId"], run["runId"]);
        assert_eq!(e["messageId"], id);
    }
    assert!(chat.state.db.queued(&chat.session).unwrap().is_empty());
    chat.send("unread").await;
    chat.state
        .cancel_run(run["runId"].as_str().unwrap().into())
        .await
        .unwrap();
    assert_eq!(chat.event("run_finished").await["status"], "cancelled");
    assert!(pending.is_closed());
    assert_eq!(chat.state.db.queued(&chat.session).unwrap()[0].id, "unread");
}

#[tokio::test]
async fn analyzes_followup_while_child_runs_without_restarting_tool() {
    let mut chat = Chat::new();
    chat.state
        .sessions_access(chat.session.clone(), Access::Auto)
        .await
        .unwrap();
    chat.send("start").await;
    let (_, parent) = chat.request().await;
    assert!(
        parent
            .send(tool(
                "child",
                "task",
                json!({"description":"test", "prompt":"inspect"})
            ))
            .is_ok()
    );
    // The child used to stop after 30 steps, even if the parent was still active.
    for i in 0..31 {
        let (_, child) = chat.request().await;
        assert!(
            child
                .send(tool(&format!("read{i}"), "list_dir", json!({})))
                .is_ok()
        );
    }
    let (_, child) = chat.request().await;
    chat.send("change").await;
    let (analysis, reply) = chat.request().await;
    assert!(analysis.get("tools").is_none());
    assert_eq!(analysis["input"][4]["content"][0]["text"], "change");
    assert!(reply.send(text("understood")).is_ok());
    assert_eq!(chat.event("text_delta").await["delta"], "understood\n\n");
    assert!(child.send(text("result")).is_ok());
    let (body, parent) = chat.request().await;
    assert_eq!(body["input"][3]["output"], "result");
    assert_eq!(body["input"][4]["content"][0]["text"], "change");
    assert_eq!(body["input"][5]["content"][0]["text"], "understood\n\n");
    assert!(parent.send(text("done")).is_ok());
    assert_eq!(chat.event("run_finished").await["status"], "ok");
    assert_eq!(chat.state.db.messages(&chat.session).unwrap().len(), 5);
}
