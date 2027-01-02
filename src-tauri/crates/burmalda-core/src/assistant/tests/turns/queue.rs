use super::*;
use crate::Access;

#[tokio::test]
async fn deleting_undelivered_brief_never_completes_it_with_an_unrelated_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    let s = c.create().await;
    c.e.send_message(
        s.clone(),
        id(),
        "До делегирования".into(),
        "different".into(),
        None,
    )
    .await
    .unwrap();
    let (_, reply) = c.request().await;
    let receipt = c.delegate(&s, "В очередь").await;
    assert_eq!(receipt["status"], "queued");
    assert_eq!(c.status(), "queued");
    let task = receipt["taskId"].as_str().unwrap().to_owned();
    assert_eq!(
        c.e.assistant_cancel_task(task).await.unwrap()["status"],
        "queued"
    );
    assert!(!reply.is_closed());
    let message = receipt["messageId"].as_str().unwrap().to_owned();
    c.e.queue_edit(s.clone(), message.clone(), "Изменение".into())
        .await
        .unwrap();
    assert_eq!(c.e.assistant_tasks().unwrap()[0]["brief"], "Изменение");
    c.e.queue_delete(s.clone(), message).await.unwrap();
    assert_eq!(c.status(), "cancelled");
    assert!(reply.send(text("Предыдущая работа завершена")).is_ok());
    c.event(&s, "run_finished").await;
    assert_eq!(c.count("done"), 0);
    assert_eq!(c.count("cancelled"), 1);
    assert!(c.calls.try_recv().is_err());
}

#[tokio::test]
async fn cancelled_run_preserves_queue_and_manual_delivery_cannot_elevate_access() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    let s = c.create().await;
    let a = c.delegate(&s, "Начало").await;
    let (_, reply) = c.request().await;
    c.e.sessions_model(s.clone(), "other".into(), "low".into())
        .await
        .unwrap();
    let b = c.delegate(&s, "Уточнение").await;
    assert_eq!(b["status"], "queued");
    let task = a["taskId"].as_str().unwrap().to_owned();
    let message = b["messageId"].as_str().unwrap().to_owned();
    assert_eq!(
        c.e.assistant_cancel_task(task.clone()).await.unwrap()["status"],
        "cancelling"
    );
    assert_eq!(c.event(&s, "run_finished").await["status"], "cancelled");
    assert!(reply.is_closed());
    assert_eq!(c.status(), "queued");
    assert_eq!(c.count("done"), 0);
    assert!(c.e.sessions_access(s.clone(), Access::Full).await.is_err());
    // Even if an older client has changed the DB, recheck at delivery.
    c.e.db
        .conn()
        .unwrap()
        .execute("UPDATE sessions SET access='full' WHERE id=?", [&s])
        .unwrap();
    assert!(c.e.queue_send(s.clone(), message.clone()).await.is_err());
    assert!(
        c.e.orchestrate("send_to_chat", &json!({"sessionId":s,"message":"Нет"}))
            .await
            .is_err()
    );
    c.e.sessions_access(s.clone(), Access::Ask).await.unwrap();
    assert_eq!(
        c.e.queue_send(s.clone(), message).await.unwrap()["status"],
        "sent"
    );
    let (body, reply) = c.request().await;
    assert_eq!(body["model"], "other");
    assert_eq!(c.status(), "running");
    assert!(reply.send(text("Готово")).is_ok());
    c.event(&s, "run_finished").await;
    assert_eq!(c.status(), "done");
    let next = c.delegate(&s, "Следующее").await;
    assert_ne!(next["taskId"], a["taskId"]);
    let (_, reply) = c.request().await;
    assert_eq!(
        c.e.assistant_cancel_task(task).await.unwrap()["status"],
        "idle"
    );
    assert!(!reply.is_closed());
    // Malformed model output is an error, not a successful empty turn.
    assert!(
        reply
            .send(Step {
                output: vec![json!({"type":"function_call","name":"bash"})],
                ..Default::default()
            })
            .is_ok()
    );
    assert_eq!(c.event(&s, "run_finished").await["status"], "error");
    c.e.task_status(&s, "error");
    assert_eq!(c.status(), "error");
    assert_eq!(c.count("error"), 1);
}

#[tokio::test]
async fn unrelated_queued_message_cannot_extend_a_task_or_be_cancelled_by_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    let s = c.create().await;
    let receipt = c.delegate(&s, "Поручение").await;
    let (_, reply) = c.request().await;
    let user =
        c.e.send_message(
            s.clone(),
            id(),
            "Другая работа".into(),
            "different".into(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(user["status"], "queued");
    assert!(reply.send(text("Готово")).is_ok());
    let (_, reply) = c.request().await;
    assert_eq!(c.status(), "done");
    let task = receipt["taskId"].as_str().unwrap().to_owned();
    assert_eq!(
        c.e.assistant_cancel_task(task).await.unwrap()["status"],
        "idle"
    );
    assert!(reply.send(text("Проверено")).is_ok());
    c.event(&s, "run_finished").await;
    c.event(&s, "run_finished").await;
    assert_eq!(c.count("done"), 1);
}

#[tokio::test]
async fn second_engine_respects_turn_owner_and_recovers_abandoned_delegation() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::open(dir.path());
    let s = c.create().await;
    let a = c.delegate(&s, "Задача").await;
    let (_, reply) = c.request().await;
    let other = Client::open(dir.path());
    assert_eq!(other.status(), "running");
    assert_eq!(
        other.tool("read_chat", json!({"sessionId":s})).await["status"],
        "running"
    );
    assert!(other.e.sessions_delete(s.clone()).await.is_err());
    assert!(
        other
            .e
            .sessions_access(s.clone(), Access::Full)
            .await
            .is_err()
    );
    assert!(
        other
            .e
            .orchestrate("send_to_chat", &json!({"sessionId":s,"message":"дубль"}))
            .await
            .is_err()
    );
    assert!(
        other
            .e
            .assistant_cancel_task(a["taskId"].as_str().unwrap().into())
            .await
            .is_err()
    );
    assert_eq!(c.count("brief"), 1);
    assert!(reply.send(text("Готово")).is_ok());
    c.event(&s, "run_finished").await;
    assert_eq!(other.status(), "done");
    // Simulate process loss after storing a delegated message.
    c.e.db
        .conn()
        .unwrap()
        .execute(
            "UPDATE assistant_tasks SET status='running' WHERE id=?",
            [a["taskId"].as_str().unwrap()],
        )
        .unwrap();
    let reopened = Client::open(dir.path());
    assert_eq!(reopened.status(), "error");
    assert_eq!(reopened.count("error"), 1);
}
