use super::*;
mod turns;
use crate::tests::engine;

#[tokio::test]
async fn upgrades_existing_history_once_and_protects_the_assistant() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let db = Connection::open(data.join("burmalda.sqlite3")).unwrap();
    db.execute_batch(include_str!("../db/schema.sql")).unwrap();
    db.execute_batch("INSERT INTO sessions(id,title,model,created_at,updated_at) VALUES('old','Проект','offline',1,1);
        INSERT INTO messages(id,session_id,role,seq,created_at) VALUES('m','old','user',0,1);
        INSERT INTO parts VALUES('p','m',0,'text','{\"type\":\"text\",\"text\":\"история\"}');").unwrap();
    drop(db);
    for pass in 0..2 {
        let (e, _) = engine(dir.path());
        let info = e.assistant_info().unwrap();
        let s = &info["session"];
        assert_eq!(s["id"], ID);
        assert_eq!(s["title"], "Burmalda Assistant");
        assert_eq!(s["workspaceId"], e.db.default_workspace_id().unwrap());
        assert!(e.db.root(ID).unwrap().1);
        assert_eq!(info["settings"]["proactiveUpdates"], true);
        assert_eq!(e.sessions_list().unwrap().len(), 1);
        assert_eq!(e.sessions_search("история".into()).unwrap()[0]["id"], "old");
        assert!(e.sessions_search("Burmalda".into()).unwrap().is_empty());
        assert!(!e.db.claim_title_generation(ID).unwrap());
        assert!(e.sessions_rename(ID.into(), "X".into()).is_err());
        assert!(
            e.sessions_access(ID.into(), crate::Access::Full)
                .await
                .is_err()
        );
        assert!(e.sessions_workspace(ID.into(), None).await.is_err());
        assert!(e.sessions_fork(ID.into(), None).await.is_err());
        assert!(e.sessions_delete(ID.into()).await.is_err());
        if pass == 0 {
            e.sessions_model(ID.into(), "offline".into(), "high".into())
                .await
                .unwrap();
            e.db.append(
                ID,
                "user",
                &[json!({"type":"text","text":"приватно"})],
                "offline",
            )
            .unwrap();
        } else {
            assert_eq!(s["model"], "offline");
            assert_eq!(s["effort"], "high");
            assert_eq!(e.sessions_messages(ID.into()).await.unwrap().len(), 1);
            assert!(e.sessions_search("приватно".into()).unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn notes_are_bounded_and_never_broadcast() {
    let dir = tempfile::tempdir().unwrap();
    let (e, mut events) = engine(dir.path());
    let add = |text: &str| e.assistant_note_save(None, "note".into(), text.into());
    for invalid in [
        " ",
        "password = example",
        "токен: пример",
        "Bearer example",
        &"я".repeat(NOTE_LEN + 1),
    ] {
        assert!(add(invalid).is_err());
    }
    let n = add("предпочтения").unwrap();
    let key = n["id"].as_str().unwrap().to_owned();
    let (name, payload) = events.try_recv().unwrap();
    assert_eq!(name, "assistant-changed");
    assert!(!payload.to_string().contains("предпочтения"));
    e.assistant_note_save(
        Some(key.clone()),
        "instruction".into(),
        "Проверяй тесты".into(),
    )
    .unwrap();
    assert_eq!(e.assistant_notes().unwrap()[0]["kind"], "instruction");
    for _ in 1..MAX_NOTES {
        add("заметка").unwrap();
    }
    assert!(add("лишняя").is_err());
    e.assistant_note_delete(key.clone()).unwrap();
    assert!(e.assistant_note_delete(key).is_err());
    add("теперь помещается").unwrap();
}
