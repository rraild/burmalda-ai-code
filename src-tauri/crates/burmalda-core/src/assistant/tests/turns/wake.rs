use super::*;

impl Client {
    async fn complete_job(&mut self) -> String {
        let s = self.create().await;
        self.delegate(&s, "Сделай проверку").await;
        let (body, reply) = self.request().await;
        assert_eq!(body["prompt_cache_key"], s);
        assert!(!body.to_string().contains("Служебный ход"));
        assert!(reply.send(text("Готово")).is_ok());
        self.event(&s, "run_finished").await;
        s
    }

    fn expire_claims(&self) {
        self.e
            .db
            .conn()
            .unwrap()
            .execute(
                "UPDATE assistant_inbox SET claimed_at=0 WHERE processed_at IS NULL",
                [],
            )
            .unwrap();
    }

    async fn history(&self) -> Value {
        json!(self.e.sessions_messages(ID.into()).await.unwrap())
    }
}

#[tokio::test]
async fn wake_defers_batches_streams_and_promotes_real_user_messages() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    c.user("Привет").await;
    let (_, user) = c.request().await;
    let a = c.complete_job().await;
    let b = c.complete_job().await;
    assert!(c.e.pending_updates().unwrap());
    c.e.wake_assistant().await.unwrap();
    assert!(c.calls.try_recv().is_err());
    assert!(user.send(text("Здравствуйте")).is_ok());
    c.event(ID, "run_finished").await;
    c.e.assistant_note_save(None, "note".into(), "Свежая заметка".into())
        .unwrap();
    c.e.wake_assistant().await.unwrap();
    let (body, reply) = c.request().await;
    let started = c.event(ID, "run_started").await;
    assert!(started["messageId"].is_null());
    assert_eq!(body["prompt_cache_key"], ID);
    assert_eq!(body["tools"], json!([]));
    let input = &body["input"];
    assert_eq!(input[0]["role"], "developer");
    let prompt = input[0]["content"][0]["text"].as_str().unwrap();
    assert!(prompt.contains("Свежая заметка"));
    let (_, context) = prompt.split_once("Служебный ход").unwrap();
    assert!(context.contains(&a) && context.contains(&b));
    assert_eq!(input[1]["role"], "user");
    assert!(input.to_string().contains("Здравствуйте"));
    assert_eq!(c.user("Продолжим").await["status"], "queued");
    c.e.wake_assistant().await.unwrap();
    assert!(reply.send(text("Обе проверки завершены")).is_ok());
    let delta = c.event(ID, "text_delta").await;
    assert_eq!(delta["runId"], started["runId"]);
    c.event(ID, "run_finished").await;
    let (body, user) = c.request().await;
    assert!(!body.to_string().contains("Служебный ход"));
    assert!(body.to_string().contains("Продолжим"));
    assert!(user.send(text("Давайте")).is_ok());
    c.event(ID, "run_finished").await;
    let history = c.history().await;
    assert_eq!(history.as_array().unwrap().len(), 5);
    assert_eq!(history[2]["role"], "assistant");
    assert_eq!(history[2]["parts"][0]["text"], "Обе проверки завершены");
    assert_eq!(c.count("update"), 1);
    assert!(!c.e.pending_updates().unwrap());
    assert_eq!(c.e.sessions_messages(a).await.unwrap().len(), 2);
    assert_eq!(c.e.sessions_messages(b).await.unwrap().len(), 2);
}

#[tokio::test]
async fn wake_pairs_an_old_question_with_current_status_without_copying_the_question() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    let s = c.create().await;
    c.delegate(&s, "Проверь").await;
    let (_, reply) = c.request().await;
    let args = json!({"questions":[{"question":"PRIVATE_QUESTION?","options":[{"label":"да"},{"label":"нет"}]}]});
    assert!(reply.send(call("question", args)).is_ok());
    let question = c.event(&s, "question").await;
    c.e.answer_question(question["requestId"].as_str().unwrap().into(), None)
        .await
        .unwrap();
    let (_, reply) = c.request().await;
    assert!(reply.send(text("Готово")).is_ok());
    c.event(&s, "run_finished").await;
    c.e.wake_assistant().await.unwrap();
    let (body, update) = c.request().await;
    let prompt = body["input"][0]["content"][0]["text"].as_str().unwrap();
    let (_, context) = prompt.split_once("Служебный ход").unwrap();
    assert!(context.contains("waiting_question"));
    assert_eq!(context.matches(r#""currentStatus":"done""#).count(), 2);
    assert!(!body.to_string().contains("PRIVATE_QUESTION"));
    assert!(update.send(text("Проверка завершена")).is_ok());
    c.event(ID, "run_finished").await;
    assert_eq!(c.count("update"), 1);
}

#[tokio::test]
async fn two_clients_recover_stale_lease_and_commit_only_once_on_startup() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Client::open(dir.path());
    first.complete_job().await;
    let stale = first.e.claim_updates().unwrap().unwrap();
    let mut second = Client::open(dir.path());
    assert!(second.e.claim_updates().unwrap().is_none());
    first.expire_claims();
    first.e.start_background_tasks().await;
    second.e.start_background_tasks().await;
    let (owner, other, reply) = tokio::select! {
        (_,reply)=first.request()=>(&mut first,&mut second,reply),
        (_,reply)=second.request()=>(&mut second,&mut first,reply),
    };
    assert!(stale.acknowledge(&other.e.db.conn().unwrap()).is_err());
    // A live turn may take longer than the lease. Only the holder may commit.
    other.expire_claims();
    assert!(other.e.wake_assistant().await.is_err());
    assert!(
        other
            .e
            .send_message(ID.into(), id(), "Привет".into(), "offline".into(), None)
            .await
            .is_err()
    );
    assert!(other.calls.try_recv().is_err());
    assert!(reply.send(text("Уведомление")).is_ok());
    owner.event(ID, "run_finished").await;
    other.e.wake_assistant().await.unwrap();
    assert!(other.calls.try_recv().is_err());
    assert_eq!(other.count("update"), 1);
    assert_eq!(other.history().await.as_array().unwrap().len(), 1);
    assert!(!other.e.pending_updates().unwrap());
    first.e.shutdown().await;
    second.e.shutdown().await;
}

#[tokio::test]
async fn cancelled_wake_preserves_inbox_and_bad_responses_have_bounded_retries() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    c.complete_job().await;
    c.e.assistant_settings_set(false).unwrap();
    assert!(!c.e.pending_updates().unwrap());
    c.e.wake_assistant().await.unwrap();
    assert!(c.calls.try_recv().is_err());
    c.e.assistant_settings_set(true).unwrap();
    c.e.wake_assistant().await.unwrap();
    let started = c.event(ID, "run_started").await;
    let (_, reply) = c.request().await;
    c.e.cancel_run(started["runId"].as_str().unwrap().into())
        .await
        .unwrap();
    assert_eq!(c.event(ID, "run_finished").await["status"], "cancelled");
    assert!(reply.is_closed());
    for step in [
        call("remember", json!({"kind":"note","text":"forged"})),
        Step::default(),
    ] {
        assert!(!c.e.pending_updates().unwrap());
        c.expire_claims();
        assert!(c.e.pending_updates().unwrap());
        c.e.wake_assistant().await.unwrap();
        let (_, reply) = c.request().await;
        assert!(reply.send(step).is_ok());
        assert_eq!(c.event(ID, "run_finished").await["status"], "error");
    }
    c.expire_claims();
    assert!(!c.e.pending_updates().unwrap());
    assert!(c.e.assistant_notes().unwrap().is_empty());
    assert_eq!(c.history().await, json!([]));
    assert_eq!(c.count("done"), 1);
    assert_eq!(c.count("update"), 0);
    c.complete_job().await;
    assert!(c.e.pending_updates().unwrap());
}
