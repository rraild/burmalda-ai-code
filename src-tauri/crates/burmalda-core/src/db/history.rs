use super::{Db, id, now};
use crate::{
    agent::{compact, runner},
    attachments,
    error::{Result, err},
    llm::{catalog, types},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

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
    pub show_browser: bool,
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
            show_browser: false,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    id: String,
    #[serde(skip)]
    seq: i64,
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

const SEARCH_LIMIT: usize = 50;
const SNIPPET_RADIUS: usize = 40;
const FORK_TITLE_LIMIT: usize = 140;

fn find_ci(text: &str, needle: &str) -> Option<usize> {
    let lower = text.to_lowercase();
    let byte = lower.find(needle)?;
    let index = lower[..byte].chars().count();
    Some(index.min(text.chars().count()))
}

fn snippet_around(text: &str, needle: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let len = needle.chars().count().max(1);
    let at = find_ci(text, needle).unwrap_or(0);
    let start = at.saturating_sub(SNIPPET_RADIUS);
    let end = (at + len + SNIPPET_RADIUS).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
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
            "UPDATE sessions SET workspace_id=? WHERE workspace_id IS NULL OR kind='assistant'",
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
        self.resolve_root(session, true)
    }
    pub(crate) fn resolve_root(
        &self,
        session: &str,
        attach_legacy: bool,
    ) -> Result<(PathBuf, bool)> {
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
        if attach_legacy {
            db.execute(
                "UPDATE sessions SET workspace_id=? WHERE id=? AND (workspace_id IS NULL OR workspace_id NOT IN (SELECT id FROM workspaces))",
                params![key, session],
            )?;
        }
        Ok((Self::checked_root(&path)?, true))
    }
    pub fn sessions(&self) -> Result<Vec<Value>> {
        let db = self.conn()?;
        let mut q=db.prepare("SELECT id,title,model,updated_at,workspace_id,effort,access FROM sessions WHERE kind='chat' ORDER BY updated_at DESC,rowid DESC")?;
        Ok(q.query_map([],|r|Ok(json!({
            "id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"model":r.get::<_,String>(2)?,
            "workspaceId":r.get::<_,Option<String>>(4)?,"updatedAt":r.get::<_,i64>(3)?,
            "effort":r.get::<_,String>(5)?,"access":r.get::<_,String>(6)?
        })))?.collect::<rusqlite::Result<_>>()?)
    }
    // Searches chat titles and sent message text. Lowercasing is done in Rust
    // so Cyrillic and other non-ASCII text match case-insensitively, and the
    // query is a plain substring (no LIKE wildcards to escape).
    pub fn search(&self, query: &str) -> Result<Vec<Value>> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(vec![]);
        }
        let sessions = self.sessions()?;
        let db = self.conn()?;
        let mut by_session = db.prepare(
            "SELECT p.data FROM messages m JOIN parts p ON p.message_id=m.id
             WHERE m.session_id=? AND m.status='sent' AND p.type='text'
             ORDER BY m.seq,p.seq",
        )?;
        let mut out = Vec::new();
        for mut session in sessions {
            let id = session["id"].as_str().unwrap_or_default().to_owned();
            let title_match = session["title"]
                .as_str()
                .is_some_and(|title| title.to_lowercase().contains(&needle));
            let mut snippet = None;
            let mut rows = by_session.query([&id])?;
            while let Some(row) = rows.next()? {
                let data: String = row.get(0)?;
                let Ok(part) = serde_json::from_str::<Value>(&data) else {
                    continue;
                };
                let Some(text) = part["text"].as_str() else {
                    continue;
                };
                if find_ci(text, &needle).is_some() {
                    snippet = Some(snippet_around(text, &needle));
                    break;
                }
            }
            drop(rows);
            if title_match || snippet.is_some() {
                session["snippet"] = json!(snippet);
                out.push(session);
                if out.len() >= SEARCH_LIMIT {
                    break;
                }
            }
        }
        Ok(out)
    }
    // A title is generated at most once per chat and never replaces a manual
    // rename or a forked title. Claiming it before the request also prevents a
    // second background attempt if two turns were somehow reported at once.
    pub fn claim_title_generation(&self, session: &str) -> Result<bool> {
        Ok(self.conn()?.execute(
            "UPDATE sessions SET title_ready=1 WHERE id=? AND kind='chat' AND title_ready=0 AND title_locked=0",
            [session],
        )? == 1)
    }
    pub fn set_generated_title(&self, session: &str, title: &str) -> Result<bool> {
        Ok(self.conn()?.execute(
            "UPDATE sessions SET title=? WHERE id=? AND kind='chat' AND title_locked=0",
            params![title, session],
        )? == 1)
    }
    pub fn title_source(&self, session: &str) -> Result<Option<(String, String)>> {
        let db = self.conn()?;
        let mut q = db.prepare(
            "SELECT m.role,p.data FROM messages m JOIN parts p ON p.message_id=m.id
             WHERE m.session_id=? AND m.status='sent' AND p.type='text'
               AND m.role IN ('user','assistant')
             ORDER BY m.seq,p.seq",
        )?;
        let mut user = String::new();
        let mut assistant = String::new();
        let mut rows = q.query([session])?;
        while let Some(row) = rows.next()? {
            let role: String = row.get(0)?;
            let data: String = row.get(1)?;
            let Ok(part) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            let Some(text) = part["text"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            else {
                continue;
            };
            let slot = if role == "user" {
                &mut user
            } else {
                &mut assistant
            };
            if slot.is_empty() {
                *slot = text.to_owned();
            }
            if !user.is_empty() && !assistant.is_empty() {
                break;
            }
        }
        if user.is_empty() && assistant.is_empty() {
            Ok(None)
        } else {
            Ok(Some((user, assistant)))
        }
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
        self.store_message(key, session, role, parts, model, status, |_| Ok(()))?;
        Ok(key.to_owned())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn store_message<T>(
        &self,
        key: &str,
        session: &str,
        role: &str,
        parts: &[Value],
        model: &str,
        status: &str,
        on_insert: impl FnOnce(&rusqlite::Connection) -> Result<T>,
    ) -> Result<T> {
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
            let title: String = parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join(" ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(48)
                .collect();
            let title = if title.is_empty() && parts.iter().any(|p| p["type"] == "image") {
                "Изображение".to_owned()
            } else {
                title
            };
            tx.execute(
                "UPDATE sessions SET title=? WHERE id=? AND title='Новый чат' AND title_locked=0",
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
            if v["type"] == "image" {
                let aid = v["attachmentId"]
                    .as_str()
                    .filter(|s| uuid::Uuid::parse_str(s).is_ok())
                    .ok_or_else(|| err("Некорректное вложение"))?;
                let media_type = v["mediaType"].as_str().unwrap_or_default();
                let ext = attachments::extension(media_type)
                    .ok_or_else(|| err("Неподдерживаемый формат изображения"))?;
                let file = format!("{aid}.{ext}");
                tx.execute(
                    "INSERT INTO attachments(id,message_id,file,name,media_type,width,height,size,created_at)
                     VALUES(?,?,?,?,?,?,?,?,?)",
                    params![
                        aid,
                        key,
                        file,
                        v["name"].as_str().unwrap_or("image"),
                        media_type,
                        v["width"].as_u64().unwrap_or(0) as i64,
                        v["height"].as_u64().unwrap_or(0) as i64,
                        v["size"].as_u64().unwrap_or(0) as i64,
                        now(),
                    ],
                )
                .map_err(|_| err("Вложение уже прикреплено к другому сообщению"))?;
            }
        }
        let result = on_insert(&tx)?;
        tx.commit()?;
        Ok(result)
    }
    // Queued messages keep their creation order. On sending, the message moves
    // to the end of the conversation so the answer to the previous turn stays above.
    // None = no longer queued, Some(started) = sent, possibly starting a task.
    pub fn mark_sent(
        &self,
        session: &str,
        message: &str,
        waiting: Option<&str>,
    ) -> Result<Option<bool>> {
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.prepare("SELECT 1 FROM messages m JOIN sessions s ON s.id=m.session_id
            WHERE m.id=? AND m.session_id=? AND m.assistant_task_id IS NOT NULL AND s.access='full'")?
            .exists(params![message,session])? {
            return Err(err("Нельзя отправить бриф ассистента с полным доступом"));
        }
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq),-1)+1 FROM messages WHERE session_id=?",
            [session],
            |r| r.get(0),
        )?;
        let changed = tx.execute(
            "UPDATE messages SET status='sent',seq=? WHERE id=? AND session_id=? AND status='queued'",
            params![seq, message, session],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        tx.execute(
            "UPDATE sessions SET updated_at=? WHERE id=?",
            params![now(), session],
        )?;
        let started = crate::assistant::accept_brief(&tx, session, message, waiting)?;
        tx.commit()?;
        Ok(Some(started))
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
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let deleted = tx.execute(
            "DELETE FROM messages WHERE id=? AND session_id=? AND status='queued'",
            params![message, session],
        )? == 1;
        if deleted {
            crate::assistant::reconcile_queue(&tx, session)?;
        }
        tx.commit()?;
        Ok(deleted)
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
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM messages WHERE id=? AND session_id=? AND status='queued'",
                params![message, session],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Ok(false);
        }
        match part {
            Some((part_id, data)) => {
                let mut value: Value =
                    serde_json::from_str(&data).unwrap_or_else(|_| json!({"type":"text"}));
                value["text"] = json!(text);
                tx.execute(
                    "UPDATE parts SET data=? WHERE id=?",
                    params![value.to_string(), part_id],
                )?;
            }
            None => {
                let next: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(seq),-1)+1 FROM parts WHERE message_id=?",
                    [message],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO parts VALUES(?,?,?,'text',?)",
                    params![
                        id(),
                        message,
                        next,
                        json!({"type":"text","text":text}).to_string()
                    ],
                )?;
            }
        }
        crate::assistant::reconcile_queue(&tx, session)?;
        tx.commit()?;
        Ok(true)
    }
    pub fn attachment_files(&self) -> Result<HashSet<String>> {
        let db = self.conn()?;
        let mut q = db.prepare("SELECT file FROM attachments")?;
        Ok(q.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?)
    }
    pub fn files_for_message(&self, message: &str) -> Result<Vec<String>> {
        let db = self.conn()?;
        let mut q = db.prepare("SELECT file FROM attachments WHERE message_id=?")?;
        Ok(q.query_map([message], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn files_for_session(&self, session: &str) -> Result<Vec<String>> {
        let db = self.conn()?;
        let mut q = db.prepare(
            "SELECT a.file FROM attachments a JOIN messages m ON m.id=a.message_id WHERE m.session_id=?",
        )?;
        Ok(q.query_map([session], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn result(&self, message: &str, index: usize, part: &Value) -> Result<()> {
        self.conn()?.execute(
            "UPDATE parts SET data=? WHERE message_id=? AND seq=? AND type='tool_result'",
            params![part.to_string(), message, index],
        )?;
        Ok(())
    }
    fn read(&self, session: &str, raw: bool, after_seq: i64) -> Result<Vec<Message>> {
        let db = self.conn()?;
        let mut q=db.prepare("SELECT m.id,m.role,m.created_at,p.data,m.model,m.status,m.seq FROM messages m JOIN parts p ON p.message_id=m.id WHERE m.session_id=? AND (? OR p.type!='raw_output') AND m.seq>? ORDER BY m.seq,p.seq")?;
        let mut rows = q.query(params![session, raw, after_seq])?;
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
                    seq: r.get(6)?,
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
        self.read(session, false, -1)
    }
    // The plan is a single JSON array per chat, replaced as a whole by todowrite.
    pub fn todos(&self, session: &str) -> Result<Vec<Value>> {
        let raw: Option<String> = self
            .conn()?
            .query_row(
                "SELECT data FROM todos WHERE session_id=?",
                [session],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw
            .and_then(|data| serde_json::from_str(&data).ok())
            .unwrap_or_default())
    }
    pub fn save_todos(&self, session: &str, todos: &[Value]) -> Result<()> {
        self.conn()?.execute(
            "INSERT INTO todos(session_id,data,updated_at) VALUES(?,?,?)
             ON CONFLICT(session_id) DO UPDATE SET data=excluded.data,updated_at=excluded.updated_at",
            params![session, serde_json::to_string(todos)?, now()],
        )?;
        Ok(())
    }
    pub fn message_seq(&self, message: &str) -> Result<Option<i64>> {
        Ok(self
            .conn()?
            .query_row("SELECT seq FROM messages WHERE id=?", [message], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub fn compaction(&self, session: &str) -> Result<Option<(String, i64)>> {
        Ok(self
            .conn()?
            .query_row(
                "SELECT summary,upto_seq FROM compactions WHERE session_id=?",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    // Rebuild quotes from the original messages, even after an old-format
    // compaction. Replay items have already lost attachment names and expanded
    // @files, so read just the relevant fields, never snapshots or image data.
    pub(crate) fn compaction_requests(&self, session: &str, upto: i64) -> Result<Vec<String>> {
        let db = self.conn()?;
        let mut q = db.prepare(
            "SELECT m.seq, CASE p.type
               WHEN 'text' THEN json_extract(p.data,'$.text')
               WHEN 'image' THEN '[Вложение: ' || coalesce(json_extract(p.data,'$.name'),'изображение') || ']'
               WHEN 'file' THEN '@' || json_extract(p.data,'$.path') END
             FROM messages m JOIN parts p ON p.message_id=m.id
             WHERE m.session_id=? AND m.seq<=? AND m.role='user' AND m.status!='queued'
               AND p.type IN ('text','image','file') ORDER BY m.seq,p.seq",
        )?;
        let mut rows = q.query(params![session, upto])?;
        let mut requests: Vec<String> = Vec::new();
        let mut last = None;
        while let Some(row) = rows.next()? {
            let seq = row.get::<_, i64>(0)?;
            let Some(part) = row.get::<_, Option<String>>(1)? else {
                continue;
            };
            if last == Some(seq)
                && let Some(text) = requests.last_mut()
            {
                text.push('\n');
                text.push_str(&part);
            } else {
                requests.push(part);
                last = Some(seq);
            }
        }
        Ok(requests)
    }
    pub fn compacted(&self, session: &str) -> bool {
        self.compaction(session).ok().flatten().is_some()
    }
    // A compaction only moves forward: a late save with an older seq is ignored.
    pub fn save_compaction(
        &self,
        session: &str,
        summary: &str,
        upto_seq: i64,
        tokens: usize,
        limit: usize,
    ) -> Result<()> {
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "INSERT INTO compactions(session_id,summary,upto_seq,updated_at) VALUES(?,?,?,?)
             ON CONFLICT(session_id) DO UPDATE SET summary=excluded.summary,upto_seq=excluded.upto_seq,updated_at=excluded.updated_at
             WHERE excluded.upto_seq>compactions.upto_seq",
            params![session, summary, upto_seq, now()],
        )?;
        if changed == 1 {
            tx.execute(
                "INSERT INTO session_context(session_id,tokens,limit_tokens,updated_at) VALUES(?,?,?,?)
                 ON CONFLICT(session_id) DO UPDATE SET tokens=excluded.tokens,limit_tokens=excluded.limit_tokens,updated_at=excluded.updated_at",
                params![session, tokens as i64, limit as i64, now()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn save_context_tokens(&self, session: &str, tokens: usize, limit: usize) -> Result<()> {
        self.conn()?.execute(
            "INSERT INTO session_context(session_id,tokens,limit_tokens,updated_at) VALUES(?,?,?,?)
             ON CONFLICT(session_id) DO UPDATE SET tokens=excluded.tokens,limit_tokens=excluded.limit_tokens,updated_at=excluded.updated_at",
            params![session, tokens as i64, limit as i64, now()],
        )?;
        Ok(())
    }
    pub fn context_tokens(&self, session: &str) -> Result<Option<usize>> {
        let tokens: Option<i64> = self
            .conn()?
            .query_row(
                "SELECT tokens FROM session_context WHERE session_id=?",
                [session],
                |r| r.get(0),
            )
            .optional()?;
        Ok(tokens.map(|n| n.max(0) as usize))
    }
    pub fn context_state(&self, session: &str) -> Result<Value> {
        let (tokens, limit): (i64, i64) = self
            .conn()?
            .query_row(
                "SELECT tokens,limit_tokens FROM session_context WHERE session_id=?",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, 0));
        Ok(json!({
            "tokens": tokens.max(0) as usize,
            "limit": limit.max(0) as usize,
            "compacted": self.compacted(session)
        }))
    }
    // Queued messages are not part of the model context until they are sent.
    // Compacted messages are replaced by one summary item; boundaries map the
    // remaining replay items back to stored messages for the next compaction.
    pub fn context(
        &self,
        session: &str,
        store: &attachments::Store,
    ) -> Result<(Vec<Value>, Vec<compact::Boundary>)> {
        let compaction = self.compaction(session)?;
        let after = compaction.as_ref().map(|c| c.1).unwrap_or(-1);
        let mut items = vec![];
        let mut bounds = vec![];
        if let Some((summary, _)) = &compaction {
            items.push(types::summary_message(summary));
        }
        for m in self.read(session, true, after)? {
            if m.status == "queued" {
                continue;
            }
            let start = items.len();
            if m.role == "user" {
                items.push(types::user_input(&m.parts, |id| {
                    store.read_data_url(id).ok()
                }))
            } else {
                runner::replay(&mut items, &m.parts)
            }
            if items.len() > start {
                bounds.push(compact::Boundary {
                    start,
                    seq: Some(m.seq),
                    user: m.role == "user",
                });
            }
        }
        Ok((items, bounds))
    }
    // File changes are journaled per assistant run. The first write in a turn
    // keeps the state from before the turn; later writes in the same turn only
    // refresh the final state. A file that ends up unchanged is not journaled.
    pub fn record_file_undo(
        &self,
        session: &str,
        run: &str,
        path: &str,
        target: &str,
        original: Option<&[u8]>,
        final_data: Option<&[u8]>,
    ) -> Result<()> {
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing: Option<(i64, Option<Vec<u8>>)> = tx
            .query_row(
                "SELECT id,original FROM file_undo WHERE run_id=? AND target=?",
                params![run, target],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, first)) = existing {
            if first.as_deref() == final_data {
                tx.execute("DELETE FROM file_undo WHERE id=?", [id])?;
            } else {
                tx.execute(
                    "UPDATE file_undo SET path=?,final=? WHERE id=?",
                    params![path, final_data, id],
                )?;
            }
        } else if original != final_data {
            tx.execute(
                "INSERT INTO file_undo(session_id,run_id,path,target,original,final,created_at) VALUES(?,?,?,?,?,?,?)",
                params![session, run, path, target, original, final_data, now()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn latest_undo(&self, session: &str) -> Result<Vec<UndoRecord>> {
        let db = self.conn()?;
        let run: Option<String> = db
            .query_row(
                "SELECT run_id FROM file_undo WHERE session_id=? ORDER BY id DESC LIMIT 1",
                [session],
                |r| r.get(0),
            )
            .optional()?;
        let Some(run) = run else {
            return Ok(vec![]);
        };
        let mut q = db.prepare(
            "SELECT id,run_id,path,target,original,final FROM file_undo WHERE session_id=? AND run_id=? ORDER BY id",
        )?;
        let rows = q
            .query_map(params![session, run], |r| {
                Ok(UndoRecord {
                    id: r.get(0)?,
                    run_id: r.get(1)?,
                    path: r.get(2)?,
                    target: r.get(3)?,
                    original: r.get(4)?,
                    final_data: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn delete_undo_rows(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for id in ids {
            tx.execute("DELETE FROM file_undo WHERE id=?", [id])?;
        }
        tx.commit()?;
        Ok(())
    }
    // Copies a chat into a new session in the same folder, keeping its model,
    // effort and access mode. Only sent messages (up to `upto`, inclusive) are
    // copied; queued messages, todos, compaction, context and undo history stay
    // with the source chat. Attachments get new ids and files so the chats are
    // independent after one of them is deleted.
    pub fn fork(
        &self,
        session: &str,
        upto: Option<&str>,
        store: &attachments::Store,
    ) -> Result<String> {
        let mut db = self.conn()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let source: Option<(Option<String>, String, String, String, String)> = tx
            .query_row(
                "SELECT workspace_id,title,model,effort,access FROM sessions WHERE id=? AND kind='chat'",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((workspace, title, model, effort, access)) = source else {
            return Err(err("Чат не найден"));
        };
        let new_id = id();
        let mut title = format!("Копия: {}", title.trim());
        if title.chars().count() > FORK_TITLE_LIMIT {
            title = title
                .chars()
                .take(FORK_TITLE_LIMIT)
                .collect::<String>()
                .trim_end()
                .to_owned();
        }
        tx.execute(
            "INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at,effort,access,title_locked,title_ready)
             VALUES(?,?,?,?,?,?,?,?,1,1)",
            params![
                new_id,
                workspace,
                title,
                model,
                now(),
                now(),
                effort,
                access
            ],
        )?;
        let mut copied = Vec::new();
        let result = fork_copy(&tx, session, &new_id, upto, store, &mut copied);
        match result {
            Ok(()) => {
                tx.commit()?;
                Ok(new_id)
            }
            Err(error) => {
                drop(tx);
                for file in copied {
                    store.remove_file(&file);
                }
                Err(error)
            }
        }
    }
    #[cfg(test)]
    pub fn input(&self, session: &str, store: &attachments::Store) -> Result<Vec<Value>> {
        Ok(self.context(session, store)?.0)
    }
}

fn fork_copy(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    new_id: &str,
    upto: Option<&str>,
    store: &attachments::Store,
    copied: &mut Vec<String>,
) -> Result<()> {
    let target = match upto {
        Some(message_id) => tx
            .query_row(
                "SELECT seq FROM messages WHERE id=? AND session_id=? AND status='sent'",
                params![message_id, source],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .ok_or_else(|| err("Сообщение не найдено"))?,
        None => i64::MAX,
    };
    struct SourceMessage {
        id: String,
        role: String,
        seq: i64,
        created_at: i64,
        model: Option<String>,
    }
    let messages = {
        let mut q = tx.prepare(
            "SELECT id,role,seq,created_at,model FROM messages
             WHERE session_id=? AND status='sent' AND seq<=? ORDER BY seq",
        )?;
        let rows = q.query_map(params![source, target], |r| {
            Ok(SourceMessage {
                id: r.get(0)?,
                role: r.get(1)?,
                seq: r.get(2)?,
                created_at: r.get(3)?,
                model: r.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for message in messages {
        let message_id = id();
        tx.execute(
            "INSERT INTO messages(id,session_id,role,seq,created_at,status,model) VALUES(?,?,?,?,?,'sent',?)",
            params![
                message_id,
                new_id,
                message.role,
                message.seq,
                message.created_at,
                message.model
            ],
        )?;
        let parts = {
            let mut q =
                tx.prepare("SELECT seq,type,data FROM parts WHERE message_id=? ORDER BY seq")?;
            let rows = q.query_map([&message.id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (seq, kind, data) in parts {
            let mut value: Value = serde_json::from_str(&data)?;
            if kind == "image" {
                let old_attachment = value["attachmentId"]
                    .as_str()
                    .ok_or_else(|| err("Некорректное вложение"))?;
                let attachment: Option<(String, String, String, i64, i64, i64)> = tx
                    .query_row(
                        "SELECT file,name,media_type,width,height,size FROM attachments
                         WHERE id=? AND message_id=?",
                        params![old_attachment, message.id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((file, name, media_type, width, height, size)) = attachment else {
                    return Err(err("Не удалось скопировать вложение"));
                };
                let new_attachment = id();
                let new_file = store
                    .copy_file(&file, &new_attachment, &media_type)
                    .map_err(|e| err(format!("{e:#}")))?;
                copied.push(new_file.clone());
                value["attachmentId"] = json!(new_attachment);
                tx.execute(
                    "INSERT INTO parts VALUES(?,?,?,?,?)",
                    params![id(), message_id, seq, kind, value.to_string()],
                )?;
                tx.execute(
                    "INSERT INTO attachments(id,message_id,file,name,media_type,width,height,size,created_at)
                     VALUES(?,?,?,?,?,?,?,?,?)",
                    params![
                        new_attachment,
                        message_id,
                        new_file,
                        name,
                        media_type,
                        width,
                        height,
                        size,
                        now()
                    ],
                )?;
            } else {
                tx.execute(
                    "INSERT INTO parts VALUES(?,?,?,?,?)",
                    params![id(), message_id, seq, kind, data],
                )?;
            }
        }
    }
    Ok(())
}

pub struct UndoRecord {
    pub id: i64,
    pub run_id: String,
    pub path: String,
    pub target: String,
    pub original: Option<Vec<u8>>,
    pub final_data: Option<Vec<u8>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_store() -> attachments::Store {
        attachments::Store::new(PathBuf::new())
    }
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
        assert_eq!(db.input("s", &test_store()).unwrap().len(), 1);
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
        let store = test_store();
        let context = serde_json::to_string(&db.input(&s, &store).unwrap()).unwrap();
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
        assert_eq!(db.mark_sent(&s, "q1", None).unwrap(), Some(false));
        assert_eq!(db.mark_sent(&s, "q1", None).unwrap(), None);
        let order: Vec<String> = db.messages(&s).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(order, ["u1", "q2", "q1"]);
        let context = serde_json::to_string(&db.input(&s, &store).unwrap()).unwrap();
        assert!(context.contains("second edited"));
        assert!(!context.contains("third"));
        assert!(db.delete_queued(&s, "q2").unwrap());
        assert!(!db.delete_queued(&s, "q2").unwrap());
        assert!(db.queued(&s).unwrap().is_empty());
        assert_eq!(db.mark_sent(&s, "a1", None).unwrap(), None);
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
        let input = db.input(&s, &test_store()).unwrap();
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
    #[test]
    fn images_are_bound_to_messages_and_replayed_to_the_model() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s = db.create(Some(&w)).unwrap();
        let store = attachments::Store::new(d.path().join("attachments"));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 4))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let image_part = |store: &attachments::Store, name: &str| {
            let image = store.add(name, &png).unwrap();
            json!({
                "type": "image",
                "attachmentId": image.id,
                "name": image.name,
                "mediaType": image.media_type,
                "width": image.width,
                "height": image.height,
                "size": image.size
            })
        };
        let first = image_part(&store, "photo.png");
        db.append_message(
            "img-1",
            &s,
            "user",
            std::slice::from_ref(&first),
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        // The first message with only an image gets a meaningful session title.
        assert_eq!(db.sessions().unwrap()[0]["title"], "Изображение");
        let files = db.attachment_files().unwrap();
        assert_eq!(files.len(), 1);
        assert!(files.contains(&format!("{}.png", first["attachmentId"].as_str().unwrap())));
        assert_eq!(db.files_for_message("img-1").unwrap().len(), 1);
        assert_eq!(db.files_for_session(&s).unwrap().len(), 1);
        let input = db.input(&s, &store).unwrap();
        assert_eq!(input[0]["content"][0]["type"], "input_image");
        assert_eq!(
            db.compaction_requests(&s, 0).unwrap(),
            ["[Вложение: photo.png]"]
        );
        assert!(
            input[0]["content"][0]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        // A queued image-only message can receive a caption through edit_queued.
        let second = image_part(&store, "queued.png");
        db.append_message(
            "img-q",
            &s,
            "user",
            std::slice::from_ref(&second),
            "gpt-5.5",
            "queued",
        )
        .unwrap();
        assert!(db.edit_queued(&s, "img-q", "подпись").unwrap());
        let queued = db.queued(&s).unwrap();
        assert_eq!(queued[0].parts.len(), 2);
        assert_eq!(queued[0].parts[1]["text"], "подпись");
        // Reusing the same attachment id for another message is rejected.
        let duplicate = db.append_message(
            "img-2",
            &s,
            "user",
            std::slice::from_ref(&first),
            "gpt-5.5",
            "queued",
        );
        assert!(duplicate.is_err());
        assert!(db.queued(&s).unwrap().len() == 1);
        // Removing the message removes its attachment binding.
        assert!(db.delete_queued(&s, "img-q").unwrap());
        let files = db.attachment_files().unwrap();
        assert_eq!(files.len(), 1);
        assert!(files.contains(&format!("{}.png", first["attachmentId"].as_str().unwrap())));
        assert!(!files.contains(&format!("{}.png", second["attachmentId"].as_str().unwrap())));
        db.conn()
            .unwrap()
            .execute("DELETE FROM messages WHERE id='img-1'", [])
            .unwrap();
        assert!(db.attachment_files().unwrap().is_empty());
    }
    #[test]
    fn compaction_replaces_old_messages_with_summary_and_tracks_context() {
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
            "u2",
            &s,
            "user",
            &[json!({"type":"text","text":"later"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        assert_eq!(db.message_seq("u1").unwrap(), Some(0));
        assert_eq!(db.message_seq("a1").unwrap(), Some(1));
        assert_eq!(db.message_seq("u2").unwrap(), Some(2));
        assert_eq!(db.message_seq("missing").unwrap(), None);
        assert!(!db.compacted(&s));
        assert_eq!(
            db.context_state(&s).unwrap(),
            json!({"tokens": 0, "limit": 0, "compacted": false})
        );
        db.save_compaction(&s, "краткая сводка", 1, 1200, 128_000)
            .unwrap();
        assert!(db.compacted(&s));
        assert_eq!(
            db.context_state(&s).unwrap(),
            json!({"tokens": 1200, "limit": 128_000, "compacted": true})
        );
        let store = test_store();
        let (items, bounds) = db.context(&s, &store).unwrap();
        let text = serde_json::to_string(&items).unwrap();
        assert!(text.contains("краткая сводка"));
        assert!(text.contains("later"));
        assert!(!text.contains("first"));
        assert!(!text.contains("reply"));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["role"], "developer");
        assert_eq!(bounds.len(), 1);
        assert_eq!(bounds[0].seq, Some(2));
        assert!(bounds[0].user);
        // Older compactions arriving late cannot move the split backwards.
        db.save_compaction(&s, "устаревшая", 0, 5, 1).unwrap();
        assert_eq!(db.compaction(&s).unwrap().unwrap().0, "краткая сводка");
        assert_eq!(db.context_tokens(&s).unwrap(), Some(1200));
        db.save_context_tokens(&s, 2400, 128_000).unwrap();
        assert_eq!(db.context_tokens(&s).unwrap(), Some(2400));
        assert_eq!(
            db.messages(&s).unwrap().len(),
            2,
            "visible transcript is not hidden by compaction"
        );
    }
    #[test]
    fn quotes_are_original_sent_user_parts_through_the_exact_cut() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s = db.create(Some(&w)).unwrap();
        let parts = [
            json!({"type":"text","text":"  1. Проверь @a.rs\r\n"}),
            json!({"type":"file","path":"a.rs","content":"not a request"}),
        ];
        db.append_message("q", &s, "user", &parts, "offline", "queued")
            .unwrap();
        db.append_message("u", &s, "user", &parts, "offline", "sent")
            .unwrap();
        db.append_message("a", &s, "assistant", &parts[..1], "offline", "sent")
            .unwrap();
        db.append_message("tail", &s, "user", &parts[..1], "offline", "sent")
            .unwrap();
        let expected = ["  1. Проверь @a.rs\r\n\n@a.rs"];
        assert_eq!(db.compaction_requests(&s, 2).unwrap(), expected);
        db.save_compaction(&s, "старая сводка", 1, 10, 10_000)
            .unwrap();
        assert_eq!(db.compaction_requests(&s, 2).unwrap(), expected);
    }

    #[test]
    fn search_matches_titles_and_cyrillic_text_and_sorts_by_recency() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s1 = db.create(Some(&w)).unwrap();
        let s2 = db.create(Some(&w)).unwrap();
        let s3 = db.create(Some(&w)).unwrap();
        db.append_message(
            "f1",
            &s1,
            "user",
            &[json!({"type":"text","text":"Сборка проекта"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        db.append_message(
            "f2",
            &s2,
            "user",
            &[json!({"type":"text","text":"Отчёт"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        db.append_message(
            "f3",
            &s2,
            "assistant",
            &[json!({"type":"text","text":"Исправь ошибку в СБОРКЕ и пришли 100% результат"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        db.append_message(
            "f4",
            &s3,
            "user",
            &[json!({"type":"text","text":"Другое"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        for (session, at) in [(&s1, 100), (&s2, 200), (&s3, 300)] {
            db.conn()
                .unwrap()
                .execute(
                    "UPDATE sessions SET updated_at=? WHERE id=?",
                    params![at, session],
                )
                .unwrap();
        }
        let ids = |items: Vec<Value>| -> Vec<String> {
            items
                .into_iter()
                .map(|s| s["id"].as_str().unwrap().to_owned())
                .collect()
        };
        let found = db.search("сБоРк").unwrap();
        assert_eq!(ids(found.clone()), [s2.as_str(), s1.as_str()]);
        assert!(found[0]["snippet"].as_str().unwrap().contains("СБОРКЕ"));
        // Title-only match has no snippet; case-insensitive Cyrillic works.
        db.conn()
            .unwrap()
            .execute(
                "UPDATE sessions SET title='Квартальный отчёт' WHERE id=?",
                [&s2],
            )
            .unwrap();
        let title = db.search("кВаРтАлЬн").unwrap();
        assert_eq!(ids(title.clone()), [s2.as_str()]);
        assert!(title[0]["snippet"].is_null());
        let text = db.search("оТЧЁт").unwrap();
        assert_eq!(ids(text.clone()), [s2.as_str()]);
        assert!(text[0]["snippet"].as_str().unwrap().contains("Отчёт"));
        let error = db.search("ОШИБКУ").unwrap();
        assert_eq!(ids(error.clone()), [s2.as_str()]);
        assert!(error[0]["snippet"].as_str().unwrap().contains("ошибку"));
        // Wildcards are plain characters, not LIKE patterns.
        assert_eq!(ids(db.search("100%").unwrap()), vec![s2.clone()]);
        assert!(db.search("100_").unwrap().is_empty());
        assert!(db.search("   ").unwrap().is_empty());
        assert!(db.search("нет такого").unwrap().is_empty());
        // A long message gets a clipped snippet around the match.
        let long = format!("начало {} конец", "слово ".repeat(80) + "Иголка");
        db.append_message(
            "f5",
            &s1,
            "user",
            &[json!({"type":"text","text":long})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        let hit = db.search("иголка").unwrap();
        let snippet = hit.iter().find(|s| s["id"] == s1.as_str()).unwrap()["snippet"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(snippet.starts_with('…'), "{snippet}");
        assert!(snippet.contains("Иголка"), "{snippet}");
        assert!(snippet.chars().count() < 130, "{snippet}");
        // Results are capped.
        for i in 0..55 {
            let id = db.create(Some(&w)).unwrap();
            db.append_message(
                &format!("limit-{i}"),
                &id,
                "user",
                &[json!({"type":"text","text":format!("лимит поиска {i}")})],
                "gpt-5.5",
                "sent",
            )
            .unwrap();
        }
        assert_eq!(db.search("лимит поиска").unwrap().len(), SEARCH_LIMIT);
    }
    #[test]
    fn title_generation_tracks_source_and_manual_rename_wins() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s = db.create(Some(&w)).unwrap();
        assert_eq!(db.title_source(&s).unwrap(), None);
        db.append_message(
            "q0",
            &s,
            "user",
            &[json!({"type":"text","text":"черновик в очереди"})],
            "gpt-5.5",
            "queued",
        )
        .unwrap();
        db.append_message(
            "u0",
            &s,
            "user",
            &[json!({"type":"text","text":"Привет, помоги со сборкой"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        db.append_message(
            "a0",
            &s,
            "assistant",
            &[json!({"type":"text","text":"Конечно, начнём со сборки."})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        assert_eq!(
            db.title_source(&s).unwrap(),
            Some((
                "Привет, помоги со сборкой".into(),
                "Конечно, начнём со сборки.".into()
            ))
        );
        assert!(db.claim_title_generation(&s).unwrap());
        assert!(!db.claim_title_generation(&s).unwrap());
        assert!(db.set_generated_title(&s, "Сборка проекта").unwrap());
        assert_eq!(db.sessions().unwrap()[0]["title"], "Сборка проекта");
        // A manually renamed or forked chat never receives a generated title.
        let manual = db.create(Some(&w)).unwrap();
        db.conn()
            .unwrap()
            .execute(
                "UPDATE sessions SET title='Ручное имя', title_locked=1 WHERE id=?",
                [&manual],
            )
            .unwrap();
        assert!(!db.claim_title_generation(&manual).unwrap());
        assert!(!db.set_generated_title(&manual, "Другое").unwrap());
        assert_eq!(
            db.sessions()
                .unwrap()
                .iter()
                .find(|row| row["id"] == manual.as_str())
                .unwrap()["title"],
            "Ручное имя"
        );
        // The first-message fallback does not overwrite a locked title.
        db.append_message(
            "m0",
            &manual,
            "user",
            &[json!({"type":"text","text":"новое сообщение"})],
            "gpt-5.5",
            "sent",
        )
        .unwrap();
        assert_eq!(
            db.sessions()
                .unwrap()
                .iter()
                .find(|row| row["id"] == manual.as_str())
                .unwrap()["title"],
            "Ручное имя"
        );
    }
    #[test]
    fn fork_copies_messages_attachments_and_independent_files() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s = db.create(Some(&w)).unwrap();
        db.conn()
            .unwrap()
            .execute(
                "UPDATE sessions SET model='gpt-6.3-astra', effort='high', access='auto' WHERE id=?",
                [&s],
            )
            .unwrap();
        let store = attachments::Store::new(d.path().join("attachments"));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(4, 4))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let image = store.add("photo.png", &png).unwrap();
        let image_part = json!({
            "type": "image",
            "attachmentId": image.id,
            "name": image.name,
            "mediaType": image.media_type,
            "width": image.width,
            "height": image.height,
            "size": image.size
        });
        db.append_message(
            "fu1",
            &s,
            "user",
            &[
                json!({"type":"text","text":"Первое сообщение"}),
                image_part.clone(),
            ],
            "gpt-6.3-astra",
            "sent",
        )
        .unwrap();
        db.append_message(
            "fa1",
            &s,
            "assistant",
            &[
                json!({"type":"text","text":"Ответ"}),
                json!({"type":"raw_output","items":[]}),
            ],
            "gpt-6.3-astra",
            "sent",
        )
        .unwrap();
        db.append_message(
            "fq1",
            &s,
            "user",
            &[json!({"type":"text","text":"В очереди"})],
            "gpt-6.3-astra",
            "queued",
        )
        .unwrap();
        db.save_todos(
            &s,
            &[json!({"id":"t","content":"план","status":"pending","priority":"high"})],
        )
        .unwrap();
        db.save_compaction(&s, "сводка", 1, 10, 100).unwrap();
        db.record_file_undo(
            &s,
            "run",
            "a.txt",
            "/a.txt",
            Some(&b"old"[..]),
            Some(&b"new"[..]),
        )
        .unwrap();
        let forked = db.fork(&s, None, &store).unwrap();
        assert_ne!(forked, s);
        let sessions = db.sessions().unwrap();
        let row = sessions
            .iter()
            .find(|row| row["id"] == forked.as_str())
            .unwrap();
        assert_eq!(row["title"], "Копия: Первое сообщение");
        assert_eq!(row["workspaceId"], w.as_str());
        assert_eq!(row["model"], "gpt-6.3-astra");
        assert_eq!(row["effort"], "high");
        assert_eq!(row["access"], "auto");
        assert!(!db.claim_title_generation(&forked).unwrap());
        assert!(!db.set_generated_title(&forked, "Не должно").unwrap());
        let messages = db.messages(&forked).unwrap();
        assert_eq!(messages.len(), 2);
        assert!(messages.iter().all(|m| m.id != "fu1" && m.id != "fa1"));
        assert!(messages.iter().all(|m| m.status == "sent"));
        assert!(db.queued(&forked).unwrap().is_empty());
        assert!(db.todos(&forked).unwrap().is_empty());
        assert!(!db.compacted(&forked));
        assert_eq!(
            db.context_state(&forked).unwrap(),
            json!({"tokens": 0, "limit": 0, "compacted": false})
        );
        assert!(db.latest_undo(&forked).unwrap().is_empty());
        let copied_image = messages[0].parts[1]["attachmentId"].as_str().unwrap();
        assert_ne!(copied_image, image.id);
        assert_eq!(db.files_for_session(&forked).unwrap().len(), 1);
        let all = db.attachment_files().unwrap();
        assert!(all.contains(&format!("{}.png", image.id)));
        assert!(all.contains(&format!("{copied_image}.png")));
        assert!(store.exists(copied_image, "image/png"));
        let context = serde_json::to_string(&db.input(&forked, &store).unwrap()).unwrap();
        assert!(context.contains("input_image"));
        // Forking up to a single message copies only the prefix.
        let partial = db.fork(&s, Some("fu1"), &store).unwrap();
        assert_eq!(db.messages(&partial).unwrap().len(), 1);
        assert!(db.fork(&s, Some("fq1"), &store).is_err());
        assert!(db.fork(&s, Some("missing"), &store).is_err());
        assert!(db.fork("missing", None, &store).is_err());
        // Deleting the source chat keeps the fork readable.
        db.conn()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id=?", [&s])
            .unwrap();
        assert_eq!(db.messages(&forked).unwrap().len(), 2);
        assert!(store.exists(copied_image, "image/png"));
        let remaining = db.attachment_files().unwrap();
        assert!(remaining.contains(&format!("{copied_image}.png")));
        assert!(!remaining.contains(&format!("{}.png", image.id)));
    }
}
