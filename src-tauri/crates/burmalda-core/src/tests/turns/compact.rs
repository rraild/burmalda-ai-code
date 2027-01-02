use super::*;
use crate::agent::compact::{SUMMARY_PROMPT, estimate_tokens, should_compact};

const OLD: &str = "Решили оставить SQLite. Осталось проверить откат.";
const SPEC: &str = "1. Доработать @src/cache.rs.\n2. Не менять API и схему БД.";

impl Chat {
    fn compact(&self) -> tokio::task::JoinHandle<Result<Value>> {
        let e = self.state.clone();
        let session = self.session.clone();
        tokio::spawn(async move { e.compact_session(session, "offline".into()).await })
    }

    fn snapshot(&self) -> ((String, i64), Value) {
        let db = &self.state.db;
        (
            db.compaction(&self.session).unwrap().unwrap(),
            db.context_state(&self.session).unwrap(),
        )
    }

    fn replay(&self) -> Vec<Value> {
        self.state
            .db
            .context(&self.session, &self.state.attachments)
            .unwrap()
            .0
    }

    // A real database with a pre-handoff summary, then a long single turn.
    // Only the model transport is fake. Each assistant step is a complete
    // call/result pair, with a distinctive status at the very end of the log.
    fn seed(&self, request: &str, steps: usize) {
        let db = &self.state.db;
        for (i, prompt) in [SPEC, request].into_iter().enumerate() {
            db.append_message(
                &format!("u{i}"),
                &self.session,
                "user",
                &[json!({"type":"text","text":prompt})],
                "offline",
                "sent",
            )
            .unwrap();
        }
        db.save_compaction(&self.session, OLD, 0, 123, 128_000)
            .unwrap();
        for i in 0..steps {
            let id = format!("c{i}");
            let log = format!(
                "Проверка {i}\n{}\ncargo test: ok {i}, exit_code: 0",
                "x".repeat(6_000)
            );
            let parts = [
                json!({"type":"raw_output","items":[
                    {"type":"reasoning","encrypted_content":"NEVER_REPLAY_IN_SUMMARY","summary":[{"text":"NO_THOUGHTS"}]},
                    {"type":"function_call","call_id":id,"name":"bash","arguments":"{\"command\":\"cargo test\"}"}
                ]}),
                json!({"type":"tool_result","callId":id,"name":"bash","output":log}),
            ];
            db.append_message(
                &format!("a{i}"),
                &self.session,
                "assistant",
                &parts,
                "offline",
                "sent",
            )
            .unwrap();
        }
    }

    async fn summary_request(&mut self) -> (String, tokio::sync::oneshot::Sender<Step>) {
        let (body, reply) = self.request().await;
        assert!(body.get("tools").is_none() && body.get("include").is_none());
        assert_eq!(body["input"][0]["content"][0]["text"], SUMMARY_PROMPT);
        let prompt = body["input"][1]["content"][0]["text"].as_str().unwrap();
        assert!(!prompt.contains("NEVER_REPLAY_IN_SUMMARY") && !prompt.contains("NO_THOUGHTS"));
        (prompt.to_owned(), reply)
    }
}

#[tokio::test]
async fn long_turn_reopens_legacy_db_compacts_repeatedly_and_continues() {
    let mut chat = Chat::new();
    let request = format!(
        "Сохрани формат\n{}\n3. Выполнить cargo test.\n",
        "дословно ".repeat(3_000)
    );
    chat.seed(&request, 70);
    let reopened = engine(chat._dir.path()).0;
    assert_eq!(
        reopened.db.compaction(&chat.session).unwrap().unwrap(),
        (OLD.to_owned(), 0)
    );
    drop(reopened);
    let count = estimate_tokens(&chat.replay());
    assert!((145_000..160_000).contains(&count), "{count}");
    let visible = chat.state.db.messages(&chat.session).unwrap().len();
    let manual = chat.compact();
    assert_eq!(chat.event("context").await["context"]["compacting"], true);
    let mut maps = 0;
    let answer = "Решение: SQLite. Файл src/cache.rs. cargo test: ok. Далее: проверить откат.";
    loop {
        let (prompt, reply) = chat.summary_request().await;
        if prompt.contains(OLD) {
            assert!(maps > 1);
            for i in 0..maps {
                assert!(prompt.contains(&format!("карта-{i}.")));
            }
            assert!(reply.send(text(answer)).is_ok());
            break;
        }
        assert!(prompt.contains("exit_code: 0"));
        assert!(!prompt.contains("карта-"));
        assert!(reply.send(text(&format!("карта-{maps}."))).is_ok());
        maps += 1;
        assert!(maps < 20);
    }
    assert_eq!(manual.await.unwrap().unwrap()["status"], "compacted");
    let done = chat.event("context").await;
    assert_eq!(done["context"]["compacting"], false);
    assert_eq!(done["context"]["compacted"], true);
    let ((summary, upto), context) = chat.snapshot();
    assert!(summary.contains(SPEC) && summary.ends_with(&request));
    assert!(!should_compact(
        context["tokens"].as_u64().unwrap() as usize,
        128_000
    ));
    assert_eq!(
        visible,
        chat.state.db.messages(&chat.session).unwrap().len()
    );
    let replay = chat.replay();
    assert_eq!(replay[2]["call_id"], format!("c{}", upto - 1));
    assert_eq!(replay.last().unwrap()["call_id"], "c69");
    assert!(estimate_tokens(&replay[1..]) <= 32_000);

    chat.send("продолжи").await;
    let (regular, first) = chat.request().await;
    assert_eq!(
        &regular["input"].as_array().unwrap()[1..1 + replay.len()],
        &replay
    );
    let mut step = tool("new", "todoread", json!({}));
    step.usage = json!({"total_tokens":110_000});
    assert!(first.send(step).is_ok());
    // The same compact_now is entered automatically inside the tool loop.
    loop {
        let (prompt, reply) = chat.summary_request().await;
        let final_call = prompt.contains(answer);
        assert!(
            reply
                .send(text(if final_call {
                    answer
                } else {
                    "проверка"
                }))
                .is_ok()
        );
        if final_call {
            break;
        }
    }
    let (next, finish) = chat.request().await;
    let ((again, new_upto), _) = chat.snapshot();
    assert!(new_upto > upto);
    assert!(again.contains(SPEC) && again.contains(answer));
    assert_eq!(again.matches("Запросы пользователя (дословно)").count(), 1);
    assert!(!again.contains("продолжи"));
    assert_eq!(next["input"][2]["content"][0]["text"], "продолжи");
    assert_eq!(next["input"][3]["call_id"], "new");
    assert_eq!(next["input"][4]["call_id"], "new");
    let reopened = engine(chat._dir.path()).0;
    let (restored, _) = reopened
        .db
        .context(&chat.session, &reopened.attachments)
        .unwrap();
    assert_eq!(&next["input"].as_array().unwrap()[1..], &restored);
    assert!(finish.send(text("откат проверен")).is_ok());
    assert_eq!(chat.event("run_finished").await["status"], "ok");
}

#[tokio::test]
async fn failed_merge_or_cancellation_keeps_context_and_releases_manual_run() {
    let mut chat = Chat::new();
    chat.seed("сжать", 32);
    let before = chat.snapshot();
    let input = chat.replay();
    for cancel in [false, true] {
        let manual = chat.compact();
        let start = chat.event("context").await;
        assert_eq!(start["context"]["compacting"], true);
        let pending = loop {
            let (prompt, reply) = chat.summary_request().await;
            if prompt.contains(OLD) {
                break reply;
            }
            assert!(reply.send(text("не сохранять промежуточный ответ")).is_ok());
        };
        if cancel {
            chat.state
                .cancel_run(start["runId"].as_str().unwrap().into())
                .await
                .unwrap();
            assert!(matches!(manual.await.unwrap(), Err(Error::Cancelled)));
            assert!(pending.is_closed());
        } else {
            assert!(pending.send(Step::default()).is_ok());
            assert!(
                manual
                    .await
                    .unwrap()
                    .unwrap_err()
                    .to_string()
                    .contains("пустую сводку")
            );
        }
        let end = chat.event("context").await;
        assert_eq!(end["context"]["compacting"], false);
        assert_eq!(end["context"]["compacted"], true);
        assert_eq!(end["context"]["error"].is_string(), !cancel);
        assert!(chat.state.runs.lock().await.is_empty());
        assert_eq!(chat.snapshot(), before);
        assert_eq!(chat.replay(), input);
    }
}

#[tokio::test]
async fn failed_context_write_rolls_back_the_summary_and_finishes_the_run() {
    let mut chat = Chat::new();
    chat.seed("сжать", 2);
    let before = chat.snapshot();
    let replay = chat.replay();
    chat.state.db.conn().unwrap().execute_batch(
        "CREATE TRIGGER fail_context BEFORE UPDATE ON session_context BEGIN SELECT RAISE(ABORT, 'test rollback'); END;"
    ).unwrap();
    let manual = chat.compact();
    let (_, reply) = chat.summary_request().await;
    assert!(reply.send(text("готовая сводка")).is_ok());
    assert!(
        manual
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("test rollback")
    );
    assert_eq!(chat.event("context").await["context"]["compacting"], true);
    assert_eq!(chat.event("context").await["context"]["compacting"], false);
    assert_eq!(chat.snapshot(), before);
    assert_eq!(chat.replay(), replay);
    assert!(chat.state.runs.lock().await.is_empty());
}

#[tokio::test]
async fn assistant_auto_compaction_keeps_its_prompt_and_only_orchestrator_tools() {
    let mut chat = Chat::new();
    chat.session = crate::assistant::ID.into();
    chat.seed("Поручи задачу", 1);
    chat.state
        .db
        .save_context_tokens(&chat.session, 120_000, 128_000)
        .unwrap();
    chat.send("что с задачей?").await;
    let (prompt, summary) = chat.summary_request().await;
    assert!(prompt.contains(OLD) && prompt.contains("Поручи задачу"));
    assert!(summary.send(text("нужно проверить статус")).is_ok());
    let (body, reply) = chat.request().await;
    assert_eq!(body["tools"], json!(crate::assistant::schemas()));
    assert_eq!(
        body["input"][0]["content"][0]["text"],
        chat.state.assistant_prompt().unwrap()
    );
    assert!(
        body["input"][1]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Поручи задачу")
    );
    assert_eq!(body["input"][2]["content"][0]["text"], "что с задачей?");
    assert!(reply.send(text("проверено")).is_ok());
    assert_eq!(chat.event("run_finished").await["status"], "ok");
}
