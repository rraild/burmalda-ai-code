use crate::{Events, app::App, jobs, state::Kind};
use burmalda_core::{Engine, EngineConfig, LinkOpener};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use std::{fs, path::PathBuf, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::timeout};
use uuid::Uuid;

struct Offline;
impl LinkOpener for Offline {
    fn open_url(&self, _: &str) -> burmalda_core::Result<()> {
        panic!("unexpected external link")
    }
}

struct Profile(PathBuf);
impl Profile {
    fn new() -> Option<Self> {
        // EngineConfig does not redirect global slash commands or agent instructions.
        if let Some(home) = dirs::home_dir() {
            let dir = home.join(".burmalda");
            for name in ["commands", "skills", "AGENTS.md", "BURMALDA.md"] {
                if dir.join(name).try_exists().unwrap_or(true) {
                    eprintln!(
                        "Skipping offline engine fixture: global .burmalda configuration present"
                    );
                    return None;
                }
            }
        }
        let path = std::env::temp_dir().join(format!("burmalda-cli-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Some(Self(path))
    }

    fn engine(&self) -> (Arc<Engine>, Events) {
        let (tx, rx) = mpsc::unbounded_channel();
        let engine = Engine::open_shared(EngineConfig {
            data_dir: self.0.join("data"),
            documents_dir: self.0.join("documents"),
            events: Arc::new(tx),
            opener: Arc::new(Offline),
        })
        .unwrap();
        (Arc::new(engine), rx)
    }

    async fn app(&self) -> (App, Events) {
        let (engine, rx) = self.engine();
        let mut app = App::start(engine).await.unwrap();
        // On the current-thread runtime, cancel catalog, file and Git probes before polling.
        app.jobs.shutdown().await;
        (app, rx)
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn submit(app: &mut App, text: &str) {
    app.paste(text);
    app.key(KeyEvent::new(K::Enter, M::NONE));
}

async fn drain(app: &mut App) {
    while let Some(reply) = app.jobs.join_next().await {
        let before = app.ui.chats.current.clone();
        app.complete(reply.unwrap());
        if app.ui.chat().id() != before {
            app.jobs.shutdown().await; // Skip the same probes after switching chats.
        }
    }
    assert!(app.ui.busy.is_none());
}

async fn offline_turn(app: &mut App, rx: &mut Events) {
    drain(app).await;
    let mid = app.ui.chat().queued[0].id.clone();
    timeout(Duration::from_secs(5), async {
        let started = rx.recv().await.unwrap();
        assert_eq!(started.1["type"], "run_started");
        assert_eq!(started.1["messageId"], mid);
        app.event(started);
        assert!(app.ui.chat().active.is_some());
        assert!(app.ui.chat().queued.is_empty());
        while app.ui.chat().active.is_some() {
            app.event(rx.recv().await.unwrap());
        }
    })
    .await
    .unwrap();
    drain(app).await;
    let error = app.ui.chat().entries.last().unwrap();
    assert_eq!(error.kind, Kind::Error);
    assert!(error.text.contains("Войдите"));
}

#[tokio::test]
async fn opening_cli_preserves_desktop_browser_and_unsent_files() {
    let Some(profile) = Profile::new() else {
        return;
    };
    let data = profile.0.join("data");
    let pending = format!("attachments/{}.png", Uuid::new_v4());
    let files = ["browser/profiles/chat/marker", &pending];
    for name in files {
        let path = data.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"pending").unwrap();
    }
    let (engine, _) = profile.engine();
    let id = engine.sessions_create(None).unwrap();
    let own = engine
        .attachments_add_bytes(
            id,
            "pixel.gif".into(),
            "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==".into(),
        )
        .await
        .unwrap();
    assert!(engine.attachment_data(own.id).await.is_ok());
    engine.shutdown().await;
    drop(engine);
    assert_eq!(fs::read_dir(data.join("attachments")).unwrap().count(), 1);
    for name in files {
        assert_eq!(fs::read(data.join(name)).unwrap(), b"pending");
    }
    assert!(!fs::read_dir(data).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("browser-")
    }));
}

#[tokio::test]
async fn send_promotes_once_and_shares_history_with_another_engine() {
    let Some(profile) = Profile::new() else {
        return;
    };
    let (mut app, mut rx) = profile.app().await;
    let (other, _) = profile.engine();
    submit(&mut app, "Привет");
    assert!(app.ui.chat().draft.edit.text.is_empty());
    assert!(app.ui.chat().entries.is_empty());
    offline_turn(&mut app, &mut rx).await;
    let live = app.ui.chat();
    let saved = jobs::load(&other, Some(live.id().into())).await.unwrap();
    for chat in [live, &saved] {
        assert!(chat.queued.is_empty());
        assert_eq!(chat.entries.len(), 2);
        assert_eq!(chat.entries[0].kind, Kind::User);
        assert_eq!(chat.entries[0].text, "Привет");
        assert_eq!(chat.entries[1].kind, Kind::Error);
        assert_eq!(chat.entries[1].text, live.entries[1].text);
    }
    other.shutdown().await;
    app.engine.shutdown().await;
}

#[tokio::test]
async fn failed_turn_leaves_a_persistent_queue_for_manual_send() {
    let Some(profile) = Profile::new() else {
        return;
    };
    let (engine, mut events) = profile.engine();
    let id = engine.sessions_create(None).unwrap();
    // As in core, enqueue both before yielding to the first run's worker.
    let send =
        |mid: &str| engine.send_message(id.clone(), mid.into(), mid.into(), "offline".into(), None);
    send("first").await.unwrap();
    assert_eq!(send("next").await.unwrap()["status"], "queued");
    timeout(Duration::from_secs(5), async {
        while events.recv().await.unwrap().1["type"] != "run_finished" {}
    })
    .await
    .unwrap();
    let (mut app, mut rx) = profile.app().await;
    assert_eq!(app.ui.chat().entries[1].kind, Kind::Error);
    assert_eq!(app.ui.chat().queued[0].id, "next");
    submit(&mut app, "/queue");
    app.key(KeyEvent::new(K::Enter, M::NONE));
    offline_turn(&mut app, &mut rx).await;
    let saved = jobs::load(&engine, Some(id)).await.unwrap();
    assert!(saved.queued.is_empty());
    assert_eq!(saved.entries[2].text, "next");
    engine.shutdown().await;
    app.engine.shutdown().await;
}

#[tokio::test]
async fn enter_only_answers_the_question_that_was_drawn() {
    use crate::{render::View, terminal::dispatch};
    use crossterm::event::Event;
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;
    let Some(profile) = Profile::new() else {
        return;
    };
    let (mut app, _) = profile.app().await;
    let mut view = View::default();
    let mut draw = |app: &mut App, w| {
        Terminal::new(TestBackend::new(w, 24))
            .unwrap()
            .draw(|f| view.draw(f, &mut app.ui))
            .unwrap();
    };
    let enter = Event::Key(K::Enter.into());
    let q = json!({"question":"Выбор", "options":[{"label":"A"},{"label":"B"}]});
    app.ui.edit().active = Some("run".into());
    app.ui
        .chats
        .reduce(json!({"type":"question", "sessionId":app.ui.chats.current,
        "runId":"run", "requestId":"q", "questions":[q, q]}));
    dispatch(&mut app, enter.clone());
    draw(&mut app, 30);
    dispatch(&mut app, enter.clone());
    assert_eq!(app.ui.chats.requests.items[0].index, 0);
    draw(&mut app, 80);
    dispatch(&mut app, enter.clone());
    dispatch(&mut app, enter);
    assert_eq!(app.ui.chats.requests.items[0].index, 1);
    draw(&mut app, 80);
    dispatch(&mut app, Event::Key(K::Down.into()));
    assert_eq!(app.ui.chats.requests.items[0].cursor, 1);
    app.engine.shutdown().await;
}

#[tokio::test]
async fn switching_chats_keeps_drafts_and_confirmed_access_separate() {
    let Some(profile) = Profile::new() else {
        return;
    };
    let (mut app, _) = profile.app().await;
    let id = app.ui.chats.current.clone();
    submit(&mut app, "/mode full");
    assert!(app.ui.menu.is_some());
    app.key(KeyEvent::new(K::Enter, M::NONE)); // Cancel is selected by default.
    drain(&mut app).await;
    assert_eq!(app.ui.chat().meta["access"], "ask");
    submit(&mut app, "/mode");
    for key in [K::End, K::Enter, K::Down, K::Enter] {
        app.key(KeyEvent::new(key, M::NONE));
    }
    drain(&mut app).await;
    assert_eq!(app.ui.chat().meta["access"], "full");
    submit(&mut app, "/rename Alpha");
    drain(&mut app).await;
    app.paste("черновик");
    app.key(KeyEvent::new(K::Char('n'), M::CONTROL));
    drain(&mut app).await;
    assert_ne!(app.ui.chat().id(), id);
    assert!(app.ui.chat().draft.edit.text.is_empty());
    assert_eq!(app.ui.chat().meta["access"], "ask");
    submit(&mut app, "/sessions");
    submit(&mut app, "alpha");
    drain(&mut app).await;
    assert_eq!(app.ui.chat().id(), id);
    assert_eq!(app.ui.chat().meta["access"], "full");
    assert_eq!(app.ui.chat().draft.edit.text, "черновик");
    app.engine.shutdown().await;
}
