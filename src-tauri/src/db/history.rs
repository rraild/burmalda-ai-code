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
    parts: Vec<Value>,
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
        let key:String=db.query_row("INSERT INTO workspaces VALUES(?,?,?,?) ON CONFLICT(path) DO UPDATE SET name=excluded.name RETURNING id",params![id(),name,path,now()],|r|r.get(0))?;
        Ok(json!({"id":key,"name":name,"path":path}))
    }
    pub fn workspaces(&self) -> Result<Vec<Value>> {
        let db = self.conn()?;
        let mut q = db.prepare("SELECT id,name,path FROM workspaces ORDER BY rowid DESC")?;
        Ok(q.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"path":r.get::<_,String>(2)?})))?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn root(&self, session: &str) -> Result<Option<PathBuf>> {
        let p: Option<String> = self.conn()?.query_row(
            "SELECT path FROM sessions s LEFT JOIN workspaces w ON w.id=s.workspace_id WHERE s.id=?",
            [session],
            |r| r.get(0),
        )?;
        let Some(p) = p else { return Ok(None) };
        let root = PathBuf::from(p);
        if !root.is_dir() || dunce::canonicalize(&root)? != root {
            return Err(err("Папка проекта перемещена или недоступна"));
        }
        Ok(Some(root))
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
    pub fn create(&self, w: Option<&str>) -> Result<String> {
        let key = id();
        let settings = self.settings()?;
        self.conn()?.execute(
            "INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at,effort,access) VALUES(?,?,'Новый чат',?,?,?,?,?)",
            params![key, w, settings.model, now(), now(), settings.effort,settings.access.as_str()],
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
        let mut db = self.conn()?;
        let tx = db.transaction()?;
        let key = id();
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
            "INSERT INTO messages(id,session_id,role,seq,created_at,model) VALUES(?,?,?,?,?,?)",
            params![
                key,
                session,
                role,
                seq,
                now(),
                (role == "assistant").then_some(model)
            ],
        )?;
        for (idx, v) in parts.iter().enumerate() {
            tx.execute(
                "INSERT INTO parts VALUES(?,?,?,?,?)",
                params![id(), key, idx, v["type"].as_str(), v.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(key)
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
        let mut q=db.prepare("SELECT m.id,m.role,m.created_at,p.data,m.model FROM messages m JOIN parts p ON p.message_id=m.id WHERE m.session_id=? AND (? OR p.type!='raw_output') ORDER BY m.seq,p.seq")?;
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
    pub fn input(&self, session: &str) -> Result<Vec<Value>> {
        let mut items = vec![];
        for m in self.read(session, true)? {
            if m.role == "user" {
                items.push(types::message(
                    "user",
                    m.parts[0]["text"].as_str().unwrap_or_default(),
                ))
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
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(&include_str!("schema.sql").replace(
            "workspace_id TEXT REFERENCES",
            "workspace_id TEXT NOT NULL REFERENCES",
        ))
        .unwrap();
        c.execute_batch("INSERT INTO workspaces VALUES('w','folder','.',1);
            INSERT INTO sessions(id,workspace_id,title,model,created_at,updated_at) VALUES('s','w','test','gpt-5.5',1,1);
            INSERT INTO messages(id,session_id,role,seq,created_at) VALUES('m','s','user',0,1);
            INSERT INTO parts VALUES('p','m',0,'text','{\"type\":\"text\",\"text\":\"hello\"}');").unwrap();
        let db = Db::new(c).unwrap();
        let id = db.create(None).unwrap();
        assert!(db.root(&id).unwrap().is_none());
        assert_eq!(db.sessions().unwrap().len(), 2);
        assert_eq!(db.messages("s").unwrap()[0].parts[0]["text"], "hello");
        assert!(db.create(Some("missing")).is_err());
        db.conn()
            .unwrap()
            .execute("DELETE FROM workspaces", [])
            .unwrap();
        assert!(db.root("s").unwrap().is_none());
        assert_eq!(db.messages("s").unwrap().len(), 1);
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
        assert!(messages[0].model.is_none());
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
