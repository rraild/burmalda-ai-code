use crate::{
    Engine, Result,
    db::{id, now},
    err,
};
use regex::Regex;
use rusqlite::{Connection, TransactionBehavior::Immediate, params};
use serde_json::{Value, json};
use std::sync::LazyLock;
mod lifecycle;
mod queries;
mod wake;
pub(crate) use lifecycle::{Delegation, accept_brief, reconcile_queue};
pub(crate) use wake::Batch;
mod tools;
pub(crate) use tools::{arguments, schemas};

#[cfg(test)]
mod tests;

pub(crate) const ID: &str = "assistant";
const MAX_NOTES: usize = 40;
const NOTE_LEN: usize = 1500;

pub(crate) fn target(session: &str) -> Result<()> {
    if session == ID
        || session.is_empty()
        || session.len() > 128
        || session.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(err("Укажите id обычного чата"));
    }
    Ok(())
}

// Never log tool arguments in Activity. Reject likely credentials in memory;
// omit the entire field instead of exposing the remainder of a multi-line key.
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?i)-----BEGIN [^-]*PRIVATE KEY|\bbearer\s+\S+|://[^/\s]+:[^/\s]+@|",
    r"\b(sk-|gh[pousr]_|github_pat_|xox[baprs]-|AKIA|eyJ)[a-z0-9._-]{6,}|",
    r#"(password|passwd|парол[ья]|токен|секрет|token|api[-_ ]?key|secret|authorization|cookie)[\s'\":=]+\S+|"#,
    r"[A-Za-z0-9+/=_-]{48,}"
)).unwrap()
});

fn safe(text: &str, limit: usize) -> String {
    if SECRET.is_match(text) {
        return "[скрыто]".into();
    }
    text.chars().take(limit).collect()
}

fn notes(db: &Connection) -> Result<Vec<Value>> {
    let mut q = db.prepare("SELECT id,kind,text,created_at,updated_at FROM assistant_notes ORDER BY kind,updated_at DESC,rowid DESC")?;
    Ok(q.query_map([],|r| Ok(json!({"id":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?,
        "createdAt":r.get::<_,i64>(3)?,"updatedAt":r.get::<_,i64>(4)?})))?.collect::<rusqlite::Result<_>>()?)
}

fn tasks(db: &Connection, limit: i64, brief_len: usize) -> Result<Vec<Value>> {
    let mut q=db.prepare("SELECT id,target_session,target_title_snapshot,substr(brief,1,?),status,waiting_reason,created_at,updated_at
        FROM assistant_tasks ORDER BY status IN ('queued','running','waiting_approval','waiting_question') DESC,updated_at DESC,rowid DESC LIMIT ?")?;
    Ok(q.query_map(params![brief_len,limit],|r| Ok(json!({"id":r.get::<_,String>(0)?,"targetSession":r.get::<_,Option<String>>(1)?,
        "targetTitleSnapshot":safe(&r.get::<_,String>(2)?,160),"brief":r.get::<_,String>(3)?,"status":r.get::<_,String>(4)?,
        "waitingReason":r.get::<_,Option<String>>(5)?,"createdAt":r.get::<_,i64>(6)?,"updatedAt":r.get::<_,i64>(7)?})))?.collect::<rusqlite::Result<_>>()?)
}

fn activity(db: &Connection, task: Option<&str>, limit: i64) -> Result<Vec<Value>> {
    let mut q = db.prepare(
        "SELECT id,task_id,session_id,kind,text,created_at,read_at FROM assistant_activity
        WHERE (?1 IS NULL OR task_id=?1) ORDER BY rowid DESC LIMIT ?2",
    )?;
    Ok(q.query_map(params![task,limit], |r| Ok(json!({"id":r.get::<_,String>(0)?,"taskId":r.get::<_,Option<String>>(1)?,
        "sessionId":r.get::<_,Option<String>>(2)?,"kind":r.get::<_,String>(3)?,"text":r.get::<_,String>(4)?,
        "createdAt":r.get::<_,i64>(5)?,"readAt":r.get::<_,Option<i64>>(6)?})))?.collect::<rusqlite::Result<_>>()?)
}

impl Engine {
    pub fn assistant_session(&self) -> Result<Value> {
        Ok(self.db.conn()?.query_row("SELECT workspace_id,title,model,effort,updated_at FROM sessions WHERE kind='assistant'",[],|r|Ok(json!({
            "id":ID,"kind":"assistant","workspaceId":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"model":r.get::<_,String>(2)?,
            "effort":r.get::<_,String>(3)?,"updatedAt":r.get::<_,i64>(4)?,"access":"ask"
        })))?)
    }

    pub fn assistant_info(&self) -> Result<Value> {
        let session = self.assistant_session()?;
        let settings = self.assistant_settings_get()?;
        let mut db = self.db.conn()?;
        let tx = db.transaction()?;
        let unread: i64 = tx.query_row(
            "SELECT count(*) FROM assistant_activity WHERE read_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let mut recent = tasks(&tx, 20, 0)?;
        for task in &mut recent {
            task.as_object_mut().unwrap().remove("brief");
        }
        let info = json!({"session":session,"settings":settings,"tasks":recent,"activity":activity(&tx,None,20)?,"unread":unread});
        tx.commit()?;
        Ok(info)
    }

    pub(crate) fn assistant_changed(&self) {
        if let Ok(info) = self.assistant_info() {
            self.events.emit("assistant-changed", info);
        }
    }

    pub fn assistant_notes(&self) -> Result<Vec<Value>> {
        notes(&*self.db.conn()?)
    }

    pub fn assistant_note_save(
        &self,
        id_value: Option<String>,
        kind: String,
        text: String,
    ) -> Result<Value> {
        let text = text.trim();
        if !matches!(kind.as_str(), "instruction" | "note")
            || text.is_empty()
            || text.contains('\0')
            || text.chars().nth(NOTE_LEN).is_some()
        {
            return Err(err(format!(
                "Выберите instruction или note и укажите от 1 до {NOTE_LEN} символов"
            )));
        }
        if SECRET.is_match(text) {
            return Err(err("Не сохраняйте пароли, ключи и токены в памяти"));
        }
        let mut db = self.db.conn()?;
        let tx = db.transaction_with_behavior(Immediate)?;
        let key = if let Some(key) = id_value {
            if tx.execute(
                "UPDATE assistant_notes SET kind=?,text=?,updated_at=? WHERE id=?",
                params![kind, text, now(), key],
            )? == 0
            {
                return Err(err("Заметка не найдена"));
            }
            key
        } else {
            if tx.query_row("SELECT count(*) FROM assistant_notes", [], |r| {
                r.get::<_, usize>(0)
            })? >= MAX_NOTES
            {
                return Err(err("Достигнут лимит заметок"));
            }
            let key = id();
            tx.execute(
                "INSERT INTO assistant_notes VALUES(?1,?2,?3,?4,?4)",
                params![key, kind, text, now()],
            )?;
            key
        };
        let note = notes(&tx)?
            .into_iter()
            .find(|n| n["id"] == key)
            .ok_or_else(|| err("Заметка не найдена"))?;
        tx.commit()?;
        drop(db);
        self.assistant_changed();
        Ok(note)
    }

    pub fn assistant_note_delete(&self, id: String) -> Result<()> {
        if self
            .db
            .conn()?
            .execute("DELETE FROM assistant_notes WHERE id=?", [id])?
            == 0
        {
            return Err(err("Заметка не найдена"));
        }
        self.assistant_changed();
        Ok(())
    }

    pub fn assistant_settings_get(&self) -> Result<Value> {
        Ok(self.db.conn()?.query_row(
            "SELECT proactive_updates,updated_at FROM assistant_settings WHERE id=1",
            [],
            |r| {
                Ok(json!({
            "proactiveUpdates":r.get::<_,bool>(0)?,"updatedAt":r.get::<_,i64>(1)?}))
            },
        )?)
    }

    pub fn assistant_settings_set(&self, proactive_updates: bool) -> Result<()> {
        self.db.conn()?.execute(
            "UPDATE assistant_settings SET proactive_updates=?,updated_at=? WHERE id=1",
            params![proactive_updates, now()],
        )?;
        self.assistant_changed();
        Ok(())
    }

    pub fn assistant_tasks(&self) -> Result<Vec<Value>> {
        tasks(&*self.db.conn()?, -1, 16000)
    }
    pub fn assistant_activity(&self, task_id: Option<String>) -> Result<Vec<Value>> {
        activity(&*self.db.conn()?, task_id.as_deref(), -1)
    }
    pub fn assistant_mark_read(&self) -> Result<()> {
        if self.db.conn()?.execute(
            "UPDATE assistant_activity SET read_at=? WHERE read_at IS NULL",
            [now()],
        )? > 0
        {
            self.assistant_changed();
        }
        Ok(())
    }
}
