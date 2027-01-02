use super::*;
use serde_json::Value;
use tokio::sync::mpsc;

mod turns;
pub(crate) type ModelRequest = (Value, tokio::sync::oneshot::Sender<llm::types::Step>);

struct Offline;

impl LinkOpener for Offline {
    fn open_url(&self, _: &str) -> Result<()> {
        panic!("unexpected external link")
    }
}

pub(crate) fn engine(root: &std::path::Path) -> (Engine, mpsc::UnboundedReceiver<(String, Value)>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::new(EngineConfig {
        data_dir: root.join("data"),
        documents_dir: root.join("documents"),
        events: Arc::new(tx),
        opener: Arc::new(Offline),
    })
    .unwrap();
    (engine, rx)
}

#[cfg(unix)]
#[tokio::test]
async fn profile_preserves_owner_only_permissions_on_reopen() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let db = data.join("burmalda.sqlite3");
    for reopen in [false, true] {
        if reopen {
            std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let (state, _) = engine(root.path());
        assert_eq!(data.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(db.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        state.shutdown().await;
    }
}

#[tokio::test]
async fn lifecycle_is_explicit_and_shutdown_joins_workers() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut rx) = engine(dir.path());
    assert!(dir.path().join("documents/Burmalda AI Code").is_dir());
    assert!(state.background.lock().await.is_none());
    let session = state.sessions_create(None).unwrap();
    state.sessions_rename(session, "Offline".into()).unwrap();
    state.start_background_tasks().await;
    state.start_background_tasks().await;
    let handles: Vec<_> = state
        .background
        .lock()
        .await
        .as_ref()
        .unwrap()
        .iter()
        .map(|task| task.abort_handle())
        .collect();
    assert_eq!(handles.len(), 3);
    let event = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event, ("mcp-changed".into(), Value::Null));
    state.shutdown().await;
    assert!(handles.iter().all(|task| task.is_finished()));
    state.start_background_tasks().await;
    assert!(state.background.lock().await.is_none());
    assert!(rx.try_recv().is_err());
    state.shutdown().await;
    drop(state);
    let (reopened, _) = engine(dir.path());
    assert_eq!(reopened.sessions_list().unwrap()[0]["title"], "Offline");
    reopened.shutdown().await;
}

#[tokio::test]
async fn headless_requests_preserve_event_identity_and_resolve_without_ui() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let (state, mut rx) = engine(dir.path());
    let events = events::Events {
        sink: state.events.clone(),
        session: "chat".into(),
        run: "turn".into(),
        task: Some("child".into()),
    };
    let stop = CancellationToken::new();
    let catalog = state.mcp.catalog();
    let args = json!({"path":"demo.txt"});
    let (approved, ()) = tokio::join!(
        state.approve(&events, dir.path(), "write_file", &args, &stop, &catalog),
        async {
            let (event, body) = rx.recv().await.unwrap();
            assert_eq!(event, "agent-event");
            assert_eq!(body["type"], "approval");
            assert_eq!(body["sessionId"], "chat");
            assert_eq!(body["runId"], "turn");
            assert_eq!(body["taskId"], "child");
            state
                .approve_command(body["requestId"].as_str().unwrap().into(), Decision::Allow)
                .await
                .unwrap();
        }
    );
    assert!(approved);
    let questions = json!({"questions":[{"question":"Which?","options":["A","B"]}]});
    let (output, ()) = tokio::join!(state.ask(&events, &questions, &stop), async {
        let (_, body) = rx.recv().await.unwrap();
        assert_eq!(body["type"], "question");
        let answers = json!([{"question":"Which?","answers":["B"]}]);
        state
            .answer_question(body["requestId"].as_str().unwrap().into(), Some(answers))
            .await
            .unwrap();
    });
    assert!(output.output.contains('B'));
    assert!(state.questions.lock().await.is_empty());
    assert!(state.approvals.lock().await.is_empty());
    state.shutdown().await;
}

#[tokio::test]
async fn offline_run_emits_start_and_finish_and_preserves_queue_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let (state, mut rx) = engine(dir.path());
    let state = Arc::new(state);
    let session = state.sessions_create(None).unwrap();
    // No credentials: the first turn fails before making an HTTP request.
    let send = |id: &str| {
        state.send_message(
            session.clone(),
            id.into(),
            "hello".into(),
            id.into(), // A message for a different model must wait for its own turn.
            None,
        )
    };
    let first = send("one").await.unwrap();
    let second = send("two").await.unwrap();
    assert_eq!(second["status"], "queued");
    let (name, started) = rx.recv().await.unwrap();
    assert_eq!(name, "agent-event");
    assert_eq!(started["type"], "run_started");
    assert_eq!(started["messageId"], "one");
    assert!(started.get("taskId").is_none());
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, body) = rx.recv().await.unwrap();
            if body["type"] == "run_finished" {
                assert_eq!(body["runId"], first["runId"]);
                assert_eq!(body["status"], "error");
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(state.db.queued(&session).unwrap()[0].id, "two");
    state.queue_delete(session, "two".into()).await.unwrap();
    state.shutdown().await;
}
