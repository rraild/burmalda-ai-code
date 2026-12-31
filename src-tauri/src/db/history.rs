use super::{Db, id, now};
use crate::{
    agent::runner,
    error::{Result, err},
    llm::{catalog, types},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub theme: String,
    pub model: String,
    pub effort: String,
    pub access: crate::tools::access::Access,
    pub voice_language: String,
    pub voice_auto: bool,
    pub voice_send: bool,
    pub voice_paragraphs: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            model: types::MODELS[0].into(),
            effort: "medium".into(),
            access: Default::default(),
            voice_language: "ru".into(),
            voice_auto: false,
            voice_send: false,
            voice_paragraphs: true,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    id: String,
    role: String,
    model: Option<String>,
    created_at: i64,
    status: String,
    parts: Vec<Value>,
}

// A user message waiting for its turn. Parts are kept as stored so the same
// builder can be reused for text and attachments.
pub struct Queued {
    pub id: String,
    pub model: Option<String>,
    pub parts: Vec<Value>,
}

fn workspace_json(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?,
        "name": r.get::<_, String>(1)?,
        "path": r.get::<_, String>(2)?,
        "isDefault": r.get::<_, bool>(3)?
    }))
}
fn workspace_row(db: &rusqlite::Connection, key: &str) -> Result<Value> {
    Ok(db.query_row(
        "SELECT id,name,path,is_default FROM workspaces WHERE id=?",
        [key],
        workspace_json,
    )?)
}

impl Db {
    pub fn settings(&self) -> Result<Settings> {
        let s: Option<String> = self
            .conn()?
            .query_row(
                "SELECT value FROM settings WHERE key='preferences'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(serde_json::from_str(s.as_deref().unwrap_or("{}"))?)
    }
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        if !catalog::valid_id(&s.model)
            || !catalog::valid_effort(&s.effort)
            || !matches!(s.theme.as_str(), "light" | "dark" | "system")
            || !matches!(s.voice_language.as_str(), "ru" | "en" | "uk")
        {
            return Err(err("Неверное значение настройки"));
        }
        self.conn()?.execute(
            "INSERT OR REPLACE INTO settings VALUES('preferences',?)",
            [serde_json::to_string(s)?],
        )?;
        Ok(())
    }
    pub fn workspace(&self, path: &Path) -> Result<Value> {
        let root = dunce::canonicalize(path)?;
        if !root.is_dir() {
            return Err(err("Выберите папку проекта"));
        }
        let path = root
            .to_str()
            .ok_or_else(|| err("Путь должен быть в UTF-8"))?;
        let name = root.file_name().and_then(|s| s.to_str()).unwrap_or(path);
        let db = self.conn()?;
        let key: String = db.query_row(
            "INSERT INTO workspaces(id,name,path,created_at) VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET name=excluded.name RETURNING id",
            params![id(), name, path, now()],
            |r| r.get(0),
        )?;
        workspace_row(&db, &key)
    }
    pub fn workspaces(&self) -> Result<Vec<Value>> {
        let db = self.conn()?;
        let mut q = db.prepare(
            "SELECT id,name,path,is_default FROM workspaces ORDER BY is_default DESC,rowid DESC",
        )?;
        Ok(q.query_map([], workspace_json)?
            .collect::<rusqlite::Result<_>>()?)
    }
    // The default folder is created on first launch. It is a normal workspace:
    // sessions, tools and commands work there just like in any project folder.
    pub fn ensure_default_workspace(&self, dir: &Path) -> Result<(String, PathBuf)> {
        std::fs::create_dir_all(dir)?;
        let root = dunce::canonicalize(dir)?;
        let path = root
            .to_str()
            .ok_or_else(|| err("Путь должен быть в UTF-8"))?;
        let name = root.file_name().and_then(|s| s.to_str()).unwrap_or(path);
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("UPDATE workspaces SET is_default=0 WHERE is_default!=0", [])?;
        let key: String = tx.query_row(
            "INSERT INTO workspaces(id,name,path,created_at,is_default) VALUES(?,?,?,?,1)
             ON CONFLICT(path) DO UPDATE SET name=excluded.name,is_default=1 RETURNING id",
            params![id(), name, path, now()],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE sessions SET workspace_id=? WHERE workspace_id IS NULL",
            [&key],
        )?;
        tx.commit()?;
        Ok((key, root))
    }
    fn default_workspace(&self, db: &rusqlite::Connection) -> Result<Option<(String, String)>> {
        Ok(db
            .query_row(
                "SELECT id,path FROM workspaces WHERE is_default=1 ORDER BY rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    fn checked_root(path: &str) -> Result<PathBuf> {
        let root = PathBuf::from(path);
        if !root.is_dir() || dunce::canonicalize(&root)? != root {
            return Err(err("Папка проекта перемещена или недоступна"));
        }
        Ok(root)
    }
    // Returns the workspace folder for a session together with whether it is the
    // built-in default folder. Legacy sessions without a folder move to it.
    pub fn root(&self, session: &str) -> Result<(PathBuf, bool)> {
        let db = self.conn()?;
        let (own, is_default): (Option<String>, Option<bool>) = db
            .query_row(
                "SELECT w.path,w.is_default FROM sessions s LEFT JOIN workspaces w ON w.id=s.workspace_id WHERE s.id=?",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| err("Чат не найден"))?;
        if let Some(path) = own {
            return Ok((Self::checked_root(&path)?, is_default.unwrap_or(false)));
        }
        let (key, path) = self
            .default_workspace(&db)?
            .ok_or_else(|| err("Папка по умолчанию недоступна"))?;
        db.execute(
            "UPDATE sessions SET workspace_id=? WHERE id=? AND (workspace_id IS NULL OR workspace_id NOT IN (SELECT id FROM workspaces))",
            params![key, session],
        )?;
        Ok((Self::checked_root(&path)?, true))
    }
    pub fn sessions(&self) -> Result<Vec<Value>> {
        let db = self.conn()?;
        let mut q=db.prepare("SELECT id,title,model,updated_at,workspace_id,effort,access FROM sessions ORDER BY updated_at DESC,rowid DESC")?;
        Ok(q.query_map([],|r|Ok(json!({
            "id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"model":r.get::<_,String>(2)?,
            "workspaceId":r.get::<_,Option<String>>(4)?,"updatedAt":r.get::<_,i64>(3)?,
            "effort":r.get::<_,String>(5)?,"access":r.get::<_,String>(6)?
        })))?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn default_workspace_id(&self) -> Result<String> {
        let db = self.conn()?;
        self.default_workspace(&db)?
            .map(|(id, _)| id)
            .ok_or_else(|| err("Папка по умолчанию недоступна"))
    }
    pub fn create(&self, w: Option<&str>) -> Result<String> {
        let key = id();
        let settings = self.settings()?;
        let db = self.conn()?;
        let workspace = match w {
            Some(id) => id.to_owned(),
            None => self
                .default_workspace(&db)?
                .map(|(id, _)| id)
                .ok_or_else(|| err("Папка по умолчанию недоступна"))?,
        };
        db.execute(
            "INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at,effort,access) VALUES(?,?,'Новый чат',?,?,?,?,?)",
            params![key, workspace, settings.model, now(), now(), settings.effort,settings.access.as_str()],
        )?;
        Ok(key)
    }
    pub fn append(
        &self,
        session: &str,
        role: &str,
        parts: &[Value],
        model: &str,
    ) -> Result<String> {
        let key = id();
        self.append_message(&key, session, role, parts, model, "sent")?;
        Ok(key)
    }
    pub fn append_message(
        &self,
        key: &str,
        session: &str,
        role: &str,
        parts: &[Value],
        model: &str,
        status: &str,
    ) -> Result<String> {
        if key.is_empty() || key.len() > 64 || !matches!(status, "queued" | "sent") {
            return Err(err("Некорректное сообщение"));
        }
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq),-1)+1 FROM messages WHERE session_id=?",
            [session],
            |r| r.get(0),
        )?;
        if seq == 0 && role == "user" {
            let title = parts[0]["text"]
                .as_str()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(48)
                .collect::<String>();
            tx.execute(
                "UPDATE sessions SET title=? WHERE id=? AND title='Новый чат'",
                params![title, session],
            )?;
        }
        tx.execute(
            "UPDATE sessions SET updated_at=? WHERE id=?",
            params![now(), session],
        )?;
        tx.execute(
            "INSERT INTO messages(id,session_id,role,seq,created_at,model,status) VALUES(?,?,?,?,?,?,?)",
            params![key, session, role, seq, now(), model, status],
        )?;
        for (idx, v) in parts.iter().enumerate() {
            tx.execute(
                "INSERT INTO parts VALUES(?,?,?,?,?)",
                params![id(), key, idx, v["type"].as_str(), v.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(key.to_owned())
    }
    // Queued messages keep their creation order. On sending, the message moves
    // to the end of the conversation so the answer to the previous turn stays above.
    pub fn mark_sent(&self, session: &str, message: &str) -> Result<bool> {
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq),-1)+1 FROM messages WHERE session_id=?",
            [session],
            |r| r.get(0),
        )?;
        let changed = tx.execute(
            "UPDATE messages SET status='sent',seq=? WHERE id=? AND session_id=? AND status='queued'",
            params![seq, message, session],
        )?;
        if changed == 1 {
            tx.execute(
                "UPDATE sessions SET updated_at=? WHERE id=?",
                params![now(), session],
            )?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }
    pub fn queued(&self, session: &str) -> Result<Vec<Queued>> {
        let db = self.conn()?;
        let mut q = db.prepare(
            "SELECT m.id,m.model,p.data FROM messages m JOIN parts p ON p.message_id=m.id
             WHERE m.session_id=? AND m.status='queued' ORDER BY m.seq,p.seq",
        )?;
        let mut rows = q.query([session])?;
        let mut list: Vec<Queued> = Vec::new();
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            if list.last().is_none_or(|m| m.id != id) {
                list.push(Queued {
                    model: r.get(1)?,
                    id,
                    parts: vec![],
                });
            }
            list.last_mut()
                .unwrap()
                .parts
                .push(serde_json::from_str(&r.get::<_, String>(2)?)?);
        }
        Ok(list)
    }
    pub fn delete_queued(&self, session: &str, message: &str) -> Result<bool> {
        Ok(self.conn()?.execute(
            "DELETE FROM messages WHERE id=? AND session_id=? AND status='queued'",
            params![message, session],
        )? == 1)
    }
    pub fn edit_queued(&self, session: &str, message: &str, text: &str) -> Result<bool> {
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let part: Option<(String, String)> = tx
            .query_row(
                "SELECT p.id,p.data FROM parts p JOIN messages m ON m.id=p.message_id
                 WHERE m.id=? AND m.session_id=? AND m.status='queued' AND p.type='text'
                 ORDER BY p.seq LIMIT 1",
                params![message, session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((part_id, data)) = part else {
            return Ok(false);
        };
        let mut value: Value =
            serde_json::from_str(&data).unwrap_or_else(|_| json!({"type":"text"}));
        value["text"] = json!(text);
        tx.execute(
            "UPDATE parts SET data=? WHERE id=?",
            params![value.to_string(), part_id],
        )?;
        tx.commit()?;
        Ok(true)
    }
    pub fn result(&self, message: &str, index: usize, part: &Value) -> Result<()> {
        self.conn()?.execute(
            "UPDATE parts SET data=? WHERE message_id=? AND seq=? AND type='tool_result'",
            params![part.to_string(), message, index],
        )?;
        Ok(())
    }
    fn read(&self, session: &str, raw: bool) -> Result<Vec<Message>> {
        let db = self.conn()?;
        let mut q=db.prepare("SELECT m.id,m.role,m.created_at,p.data,m.model,m.status FROM messages m JOIN parts p ON p.message_id=m.id WHERE m.session_id=? AND (? OR p.type!='raw_output') ORDER BY m.seq,p.seq")?;
        let mut rows = q.query(params![session, raw])?;
        let mut messages: Vec<Message> = Vec::new();
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            if messages.last().is_none_or(|m| m.id != id) {
                messages.push(Message {
                    id,
                    role: r.get(1)?,
                    created_at: r.get(2)?,
                    model: r.get(4)?,
                    status: r.get(5)?,
                    parts: vec![],
                })
            }
            messages
                .last_mut()
                .unwrap()
                .parts
                .push(serde_json::from_str(&r.get::<_, String>(3)?)?);
        }
        Ok(messages)
    }
    pub fn messages(&self, session: &str) -> Result<Vec<Message>> {
        self.read(session, false)
    }
    // Queued messages are not part of the model context until they are sent.
    pub fn input(&self, session: &str) -> Result<Vec<Value>> {
        let mut items = vec![];
        for m in self.read(session, true)? {
            if m.status == "queued" {
                continue;
            }
            if m.role == "user" {
                items.push(types::user_input(&m.parts))
            } else {
                runner::replay(&mut items, &m.parts)
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrate_workspace_keeps_history_and_foreign_keys() {
        let d = tempfile::tempdir().unwrap();
        let project = d.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let project = dunce::canonicalize(&project).unwrap();
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            &include_str!("schema.sql")
                .replace(
                    "workspace_id TEXT REFERENCES",
                    "workspace_id TEXT NOT NULL REFERENCES",
                )
                .replace("is_default INTEGER NOT NULL DEFAULT 0", "ignored INTEGER"),
        )
        .unwrap();
        c.execute(
            "INSERT INTO workspaces(id,name,path,created_at) VALUES('w','folder',?,1)",
            [project.to_str().unwrap()],
        )
        .unwrap();
        c.execute_batch("INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at) VALUES('s','w','test','gpt-5.5',1,1);
            INSERT INTO messages(id,session_id,role,seq,created_at) VALUES('m','s','user',0,1);
            INSERT INTO parts VALUES('p','m',0,'text','{\"type\":\"text\",\"text\":\"hello\"}');").unwrap();
        let db = Db::new(c).unwrap();
        // The schema-less legacy table has no default workspace yet.
        assert!(db.create(None).is_err());
        assert!(db.root("s").unwrap().0.ends_with("project"));
        assert_eq!(db.messages("s").unwrap()[0].parts[0]["text"], "hello");
        assert!(db.create(Some("missing")).is_err());
        let data = tempfile::tempdir().unwrap();
        let docs = data.path().join("Burmalda AI Code");
        let (default_id, root) = db.ensure_default_workspace(&docs).unwrap();
        assert_eq!(root, dunce::canonicalize(&docs).unwrap());
        assert!(root.is_dir());
        // Re-running is idempotent and keeps other folders.
        let again = db.ensure_default_workspace(&docs).unwrap();
        assert_eq!(again.0, default_id);
        let list = db.workspaces().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["id"], default_id);
        assert_eq!(list[0]["isDefault"], true);
        // A new chat without an explicit folder belongs to the default workspace.
        let id = db.create(None).unwrap();
        assert_eq!(db.root(&id).unwrap(), (root.clone(), true));
        assert_eq!(
            db.sessions().unwrap()[0]["workspaceId"],
            default_id.as_str()
        );
        // Picking the default folder again reuses the same workspace.
        let picked = db.workspace(&docs).unwrap();
        assert_eq!(picked["id"], default_id.as_str());
        assert_eq!(picked["isDefault"], true);
        assert_eq!(db.workspaces().unwrap().len(), 2);
        // Deleting a project folder moves its chats to the default workspace.
        db.conn()
            .unwrap()
            .execute("DELETE FROM workspaces WHERE id='w'", [])
            .unwrap();
        assert_eq!(db.root("s").unwrap(), (root, true));
        let sessions = db.sessions().unwrap();
        let old = sessions.iter().find(|s| s["id"] == "s").unwrap();
        assert_eq!(old["workspaceId"], default_id.as_str());
        assert_eq!(db.messages("s").unwrap().len(), 1);
    }
    #[test]
    fn legacy_folderless_sessions_move_to_default_workspace() {
        let d = tempfile::tempdir().unwrap();
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(include_str!("schema.sql")).unwrap();
        c.execute_batch("INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at) VALUES('legacy',NULL,'старый чат','gpt-5.5',1,1);").unwrap();
        let db = Db::new(c).unwrap();
        let root = d.path().join("Burmalda AI Code");
        let (default_id, canonical) = db.ensure_default_workspace(&root).unwrap();
        let s = db.sessions().unwrap();
        assert_eq!(s[0]["workspaceId"], default_id.as_str());
        let (session_root, is_default) = db.root("legacy").unwrap();
        assert_eq!(session_root, canonical);
        assert!(is_default);
        // Sessions created later without a workspace also use the default folder.
        let id = db.create(None).unwrap();
        assert_eq!(db.root(&id).unwrap(), (canonical, true));
    }
    #[test]
    fn migrates_old_messages_to_sent() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(&include_str!("schema.sql").replace(
            "  status TEXT NOT NULL DEFAULT 'sent' CHECK(status IN ('queued','sent')),\n",
            "",
        ))
        .unwrap();
        c.execute_batch("INSERT INTO workspaces(id,name,path,created_at) VALUES('w','folder','.',1);
            INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at) VALUES('s','w','test','gpt-5.5',1,1);
            INSERT INTO messages(id,session_id,role,seq,created_at) VALUES('m','s','user',0,1);
            INSERT INTO parts VALUES('p','m',0,'text','{\"type\":\"text\",\"text\":\"old\"}');").unwrap();
        let db = Db::new(c).unwrap();
        let d = tempfile::tempdir().unwrap();
        db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let messages = db.messages("s").unwrap();
        assert_eq!(messages[0].status, "sent");
        assert_eq!(db.input("s").unwrap().len(), 1);
        let id = db.create(None).unwrap();
        db.append_message(
            "m2",
            &id,
            "user",
            &[json!({"type":"text","text":"q"})],
            "gpt-5.5",
            "queued",
        )
        .unwrap();
        assert_eq!(db.queued(&id).unwrap().len(), 1);
    }
    #[test]
    fn queue_is_ordered_and_kept_out_of_context_until_sent() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s = db.create(Some(&w)).unwrap();
        db.append_message(
            "u1",
            &s,
            "user",
            &[json!({"type":"text","text":"first"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        let raw = json!({"type":"raw_output","items":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"reply"}]}]});
        db.append_message("a1", &s, "assistant", &[raw], "gpt-5.5", "sent")
            .unwrap();
        db.append_message(
            "q1",
            &s,
            "user",
            &[json!({"type":"text","text":"second"})],
            "gpt-5.5",
            "queued",
        )
        .unwrap();
        db.append_message(
            "q2",
            &s,
            "user",
            &[json!({"type":"text","text":"third"})],
            "gpt-4.9-test",
            "queued",
        )
        .unwrap();
        let queued = db.queued(&s).unwrap();
        assert_eq!(
            queued.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
            ["q1", "q2"]
        );
        let context = serde_json::to_string(&db.input(&s).unwrap()).unwrap();
        assert!(context.contains("first"));
        assert!(context.contains("reply"));
        assert!(!context.contains("second"));
        assert!(!context.contains("third"));
        // messages() hides raw-only assistant turns that have no visible parts.
        let all = db.messages(&s).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[1].status, "queued");
        assert_eq!(all[1].model.as_deref(), Some("gpt-5.5"));
        assert!(db.edit_queued(&s, "q1", "second edited").unwrap());
        assert!(!db.edit_queued(&s, "a1", "nope").unwrap());
        assert_eq!(db.queued(&s).unwrap()[0].parts[0]["text"], "second edited");
        // Sending moves the message to the end so the earlier answer stays above.
        assert!(db.mark_sent(&s, "q1").unwrap());
        assert!(!db.mark_sent(&s, "q1").unwrap());
        let order: Vec<String> = db.messages(&s).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(order, ["u1", "q2", "q1"]);
        let context = serde_json::to_string(&db.input(&s).unwrap()).unwrap();
        assert!(context.contains("second edited"));
        assert!(!context.contains("third"));
        assert!(db.delete_queued(&s, "q2").unwrap());
        assert!(!db.delete_queued(&s, "q2").unwrap());
        assert!(db.queued(&s).unwrap().is_empty());
        assert!(!db.mark_sent(&s, "a1").unwrap());
    }
    #[test]
    fn replay_after_restart() {
        let d = tempfile::tempdir().unwrap();
        let open =
            || Db::new(rusqlite::Connection::open(d.path().join("test.db")).unwrap()).unwrap();
        let db = open();
        let w = db.workspace(d.path()).unwrap();
        let s = db.create(w["id"].as_str()).unwrap();
        db.append(
            &s,
            "user",
            &[json!({"type":"text","text":"Пример"})],
            types::MODELS[0],
        )
        .unwrap();
        let raw = json!({"type":"reasoning","encrypted_content":"opaque"});
        let k=db.append(&s,"assistant",&[json!({"type":"raw_output","items":[raw,{"type":"function_call","call_id":"k"}]}),json!({"type":"tool_result"})],types::MODELS[0]).unwrap();
        db.result(
            &k,
            1,
            &json!({"type":"tool_result","callId":"k","output":"данные"}),
        )
        .unwrap();
        db.save_settings(&Settings {
            voice_language: "uk".into(),
            ..Settings::default()
        })
        .unwrap();
        drop(db);
        let db = open();
        let input = db.input(&s).unwrap();
        assert_eq!(input[1], raw);
        let messages = db.messages(&s).unwrap();
        assert_eq!(messages[0].model.as_deref(), Some(types::MODELS[0]));
        assert_eq!(messages[0].status, "sent");
        assert_eq!(messages[1].model.as_deref(), Some(types::MODELS[0]));
        assert_eq!(input[3]["call_id"], "k");
        assert_eq!(input[3]["output"], "данные");
        assert_eq!(db.settings().unwrap().voice_language, "uk");
        assert!(
            !serde_json::to_string(&db.messages(&s).unwrap())
                .unwrap()
                .contains("opaque")
        );
        assert_eq!(db.sessions().unwrap()[0]["title"], "Пример");
    }
}
