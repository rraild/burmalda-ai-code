use crate::{
    db::Db,
    error::{Result, err},
    tools::access::Access,
};
use anyhow::{Context, Result as AnyResult, bail};
use serde::Serialize;
use serde_json::Value;
use std::{
    io::{ErrorKind, Write},
    path::Path,
};

const MAX_BACKUP: u64 = 8_388_608;

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UndoFile {
    pub path: String,
    pub change: String,
    pub conflict: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UndoInfo {
    pub run_id: Option<String>,
    pub files: Vec<UndoFile>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UndoSkipped {
    pub path: String,
    pub reason: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UndoResult {
    pub reverted: Vec<String>,
    pub skipped: Vec<UndoSkipped>,
    pub info: UndoInfo,
}

pub struct Capture {
    session: String,
    run: String,
    entries: Vec<Entry>,
}

struct Entry {
    path: String,
    target: std::path::PathBuf,
    original: Option<Vec<u8>>,
}

fn read_state(target: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::metadata(target) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(std::io::Error::new(ErrorKind::InvalidInput, "это не файл"));
            }
            if meta.len() > MAX_BACKUP {
                return Err(std::io::Error::new(
                    ErrorKind::InvalidData,
                    "файл больше 8 МиБ",
                ));
            }
            std::fs::read(target).map(Some)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

// Reads the original state of every file a modifying tool is about to touch.
// Errors mean the tool itself will almost certainly fail, so no journal entry
// is prepared for it.
pub fn prepare(
    session: &str,
    run: &str,
    root: &Path,
    name: &str,
    args: &Value,
    mode: Access,
) -> Option<Capture> {
    let targets = crate::tools::mutation_targets(root, name, args, mode).ok()?;
    if targets.is_empty() {
        return None;
    }
    let entries = targets
        .into_iter()
        .map(|(path, target)| {
            let original = read_state(&target).ok()?;
            Some(Entry {
                path,
                target,
                original,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Capture {
        session: session.to_owned(),
        run: run.to_owned(),
        entries,
    })
}

// Stores the state after the call. Comparing with the original first captured
// for this run drops changes that were undone or never happened within the turn.
pub fn commit(db: &Db, capture: Capture) {
    for entry in capture.entries {
        let Ok(final_data) = read_state(&entry.target) else {
            continue;
        };
        let target = entry.target.to_string_lossy();
        let _ = db.record_file_undo(
            &capture.session,
            &capture.run,
            &entry.path,
            &target,
            entry.original.as_deref(),
            final_data.as_deref(),
        );
    }
}

fn change_name(row: &crate::db::UndoRecord) -> &'static str {
    match (&row.original, &row.final_data) {
        (None, Some(_)) => "created",
        (Some(_), None) => "deleted",
        _ => "modified",
    }
}

fn conflicts(row: &crate::db::UndoRecord) -> bool {
    match read_state(Path::new(&row.target)) {
        Ok(current) => current != row.final_data,
        Err(_) => true,
    }
}

pub fn info(db: &Db, session: &str) -> Result<UndoInfo> {
    let rows = db.latest_undo(session)?;
    let run_id = rows.first().map(|row| row.run_id.clone());
    let files = rows
        .iter()
        .map(|row| UndoFile {
            path: row.path.clone(),
            change: change_name(row).to_owned(),
            conflict: conflicts(row),
        })
        .collect();
    Ok(UndoInfo { run_id, files })
}

fn restore(row: &crate::db::UndoRecord) -> AnyResult<()> {
    let target = Path::new(&row.target);
    match &row.original {
        None => {
            if target.try_exists().context("Не удалось проверить файл")? {
                std::fs::remove_file(target)
                    .with_context(|| format!("Не удалось удалить {}", row.path))?;
            }
        }
        Some(bytes) => {
            if target.is_dir() {
                bail!("по этому пути теперь папка");
            }
            let parent = target.parent().context("Укажите путь файла")?;
            std::fs::create_dir_all(parent)?;
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            tmp.write_all(bytes)?;
            if target.exists() {
                tmp.as_file()
                    .set_permissions(target.metadata()?.permissions())?;
            }
            tmp.persist(target)
                .with_context(|| format!("Не удалось восстановить {}", row.path))?;
        }
    }
    Ok(())
}

// Restores the files of the latest turn that still has journal entries. Files
// changed after that turn are skipped and stay available for a later retry.
pub fn apply(db: &Db, session: &str, expected_run: Option<&str>) -> Result<UndoResult> {
    let rows = db.latest_undo(session)?;
    let Some(first) = rows.first() else {
        return Err(err("Нет изменений файлов для отмены"));
    };
    if let Some(expected) = expected_run
        && expected != first.run_id
    {
        return Err(err("Список изменений устарел. Повторите отмену."));
    }
    let mut reverted = Vec::new();
    let mut skipped = Vec::new();
    let mut done = Vec::new();
    for row in &rows {
        let current = match read_state(Path::new(&row.target)) {
            Ok(current) => current,
            Err(error) => {
                skipped.push(UndoSkipped {
                    path: row.path.clone(),
                    reason: format!("не удалось прочитать файл: {error}"),
                });
                continue;
            }
        };
        if current != row.final_data {
            skipped.push(UndoSkipped {
                path: row.path.clone(),
                reason: "изменён после ответа".into(),
            });
            continue;
        }
        match restore(row) {
            Ok(()) => {
                reverted.push(row.path.clone());
                done.push(row.id);
            }
            Err(error) => skipped.push(UndoSkipped {
                path: row.path.clone(),
                reason: format!("не удалось восстановить: {error:#}"),
            }),
        }
    }
    db.delete_undo_rows(&done)?;
    let info = info(db, session)?;
    Ok(UndoResult {
        reverted,
        skipped,
        info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{self, Output};
    use serde_json::json;
    use std::path::PathBuf;
    use tokio_util::sync::CancellationToken;

    fn setup() -> (tempfile::TempDir, Db, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (workspace, root) = db.ensure_default_workspace(&project).unwrap();
        let session = db.create(Some(&workspace)).unwrap();
        (dir, db, root, session)
    }

    // Mirrors the runner: snapshot before the tool call, commit after it.
    async fn call(
        db: &Db,
        root: &Path,
        session: &str,
        run: &str,
        name: &str,
        args: Value,
        mode: Access,
    ) -> Output {
        let capture = prepare(session, run, root, name, &args, mode);
        let out = tools::run(root, name, &args, &CancellationToken::new(), mode, |_| {}).await;
        if let Some(capture) = capture {
            commit(db, capture);
        }
        out
    }

    #[tokio::test]
    async fn reverts_created_modified_and_deleted_files() {
        let (_d, db, root, session) = setup();
        std::fs::write(root.join("keep.txt"), "old\n").unwrap();
        std::fs::write(root.join("gone.txt"), "remove me\n").unwrap();
        let run = "run-1";
        let out = call(
            &db,
            &root,
            &session,
            run,
            "write_file",
            json!({"path":"new.txt","content":"hello"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error, "{}", out.output);
        let out = call(
            &db,
            &root,
            &session,
            run,
            "edit_file",
            json!({"path":"keep.txt","old_string":"old","new_string":"mid"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error, "{}", out.output);
        let out = call(
            &db,
            &root,
            &session,
            run,
            "edit_file",
            json!({"path":"keep.txt","old_string":"mid","new_string":"new"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error, "{}", out.output);
        let patch = "--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-remove me\n--- /dev/null\n+++ b/sub/created.md\n@@ -0,0 +1 @@\n+text\n";
        let out = call(
            &db,
            &root,
            &session,
            run,
            "apply_patch",
            json!({"patch":patch}),
            Access::Ask,
        )
        .await;
        assert!(!out.error, "{}", out.output);
        assert_eq!(
            std::fs::read_to_string(root.join("keep.txt")).unwrap(),
            "new\n"
        );

        let info = super::info(&db, &session).unwrap();
        assert_eq!(info.run_id.as_deref(), Some(run));
        assert_eq!(
            info.files,
            vec![
                UndoFile {
                    path: "new.txt".into(),
                    change: "created".into(),
                    conflict: false,
                },
                UndoFile {
                    path: "keep.txt".into(),
                    change: "modified".into(),
                    conflict: false,
                },
                UndoFile {
                    path: "gone.txt".into(),
                    change: "deleted".into(),
                    conflict: false,
                },
                UndoFile {
                    path: "sub/created.md".into(),
                    change: "created".into(),
                    conflict: false,
                },
            ]
        );
        let result = super::apply(&db, &session, Some(run)).unwrap();
        assert_eq!(result.reverted.len(), 4);
        assert!(result.skipped.is_empty());
        assert!(result.info.files.is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join("keep.txt")).unwrap(),
            "old\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("gone.txt")).unwrap(),
            "remove me\n"
        );
        assert!(!root.join("new.txt").exists());
        assert!(!root.join("sub/created.md").exists());
    }

    #[tokio::test]
    async fn undo_works_turn_by_turn() {
        let (_d, db, root, session) = setup();
        let out = call(
            &db,
            &root,
            &session,
            "run-1",
            "write_file",
            json!({"path":"a.txt","content":"one"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error);
        let out = call(
            &db,
            &root,
            &session,
            "run-2",
            "write_file",
            json!({"path":"a.txt","content":"two"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error);
        let info = super::info(&db, &session).unwrap();
        assert_eq!(info.run_id.as_deref(), Some("run-2"));
        assert!(super::apply(&db, &session, Some("run-1")).is_err());
        let first = super::apply(&db, &session, Some("run-2")).unwrap();
        assert_eq!(first.reverted, ["a.txt"]);
        assert_eq!(first.info.run_id.as_deref(), Some("run-1"));
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "one");
        let second = super::apply(&db, &session, None).unwrap();
        assert_eq!(second.reverted, ["a.txt"]);
        assert!(second.info.files.is_empty());
        assert!(!root.join("a.txt").exists());
        assert!(super::apply(&db, &session, None).is_err());
    }

    #[tokio::test]
    async fn skips_files_changed_after_the_turn() {
        let (_d, db, root, session) = setup();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.join("b.txt"), "b").unwrap();
        for path in ["a.txt", "b.txt"] {
            let out = call(
                &db,
                &root,
                &session,
                "run-1",
                "write_file",
                json!({"path":path,"content":"agent"}),
                Access::Ask,
            )
            .await;
            assert!(!out.error);
        }
        std::fs::write(root.join("a.txt"), "user edit").unwrap();
        let info = super::info(&db, &session).unwrap();
        assert_eq!(
            info.files.iter().map(|f| f.conflict).collect::<Vec<_>>(),
            [true, false]
        );
        let result = super::apply(&db, &session, Some("run-1")).unwrap();
        assert_eq!(result.reverted, ["b.txt"]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].path, "a.txt");
        assert_eq!(result.skipped[0].reason, "изменён после ответа");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "user edit"
        );
        assert_eq!(std::fs::read_to_string(root.join("b.txt")).unwrap(), "b");
        // The conflicted file stays available once it matches the turn result again.
        assert_eq!(result.info.run_id.as_deref(), Some("run-1"));
        assert_eq!(result.info.files.len(), 1);
        std::fs::write(root.join("a.txt"), "agent").unwrap();
        let retry = super::apply(&db, &session, Some("run-1")).unwrap();
        assert_eq!(retry.reverted, ["a.txt"]);
        assert!(retry.info.files.is_empty());
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "a");
    }

    #[tokio::test]
    async fn journals_only_real_changes() {
        let (_d, db, root, session) = setup();
        std::fs::write(root.join("a.txt"), "same").unwrap();
        let out = call(
            &db,
            &root,
            &session,
            "run-1",
            "write_file",
            json!({"path":"a.txt","content":"same"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error);
        let out = call(
            &db,
            &root,
            &session,
            "run-2",
            "edit_file",
            json!({"path":"a.txt","old_string":"missing","new_string":"x"}),
            Access::Ask,
        )
        .await;
        assert!(out.error);
        assert!(super::info(&db, &session).unwrap().files.is_empty());
        assert!(super::apply(&db, &session, None).is_err());
    }

    #[tokio::test]
    async fn journal_survives_database_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let path = dir.path().join("burmalda.sqlite3");
        let (session, root) = {
            let db = Db::new(rusqlite::Connection::open(&path).unwrap()).unwrap();
            let (workspace, root) = db.ensure_default_workspace(&project).unwrap();
            let session = db.create(Some(&workspace)).unwrap();
            std::fs::write(root.join("a.txt"), "old").unwrap();
            let out = call(
                &db,
                &root,
                &session,
                "run-1",
                "write_file",
                json!({"path":"a.txt","content":"new"}),
                Access::Ask,
            )
            .await;
            assert!(!out.error);
            (session, root)
        };
        // A fresh connection runs the schema migration and still sees the turn.
        let db = Db::new(rusqlite::Connection::open(&path).unwrap()).unwrap();
        let info = super::info(&db, &session).unwrap();
        assert_eq!(info.run_id.as_deref(), Some("run-1"));
        assert_eq!(info.files.len(), 1);
        assert_eq!(info.files[0].path, "a.txt");
        let result = super::apply(&db, &session, Some("run-1")).unwrap();
        assert_eq!(result.reverted, ["a.txt"]);
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "old");
    }

    #[tokio::test]
    async fn skips_files_over_the_backup_limit() {
        let (_d, db, root, session) = setup();
        std::fs::write(root.join("huge.txt"), vec![b'x'; MAX_BACKUP as usize + 1]).unwrap();
        let out = call(
            &db,
            &root,
            &session,
            "run-1",
            "write_file",
            json!({"path":"huge.txt","content":"small"}),
            Access::Ask,
        )
        .await;
        // The tools themselves refuse files above 8 MiB, so nothing changes and
        // no journal entry is created.
        assert!(out.error, "{}", out.output);
        assert_eq!(
            std::fs::read(root.join("huge.txt")).unwrap().len(),
            MAX_BACKUP as usize + 1
        );
        assert!(super::info(&db, &session).unwrap().files.is_empty());
    }

    #[tokio::test]
    async fn deleting_a_chat_drops_its_journal() {
        let (_d, db, root, session) = setup();
        let out = call(
            &db,
            &root,
            &session,
            "run-1",
            "write_file",
            json!({"path":"a.txt","content":"x"}),
            Access::Ask,
        )
        .await;
        assert!(!out.error);
        db.conn()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id=?", [&session])
            .unwrap();
        let count: i64 = db
            .conn()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM file_undo", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
