use super::{ID, safe, target};
use crate::{
    Engine, Result,
    db::{id, now},
    err,
    events::Events,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior::Immediate, params};
use serde_json::{Value, json};

pub(crate) struct Delegation<'a> {
    pub brief: &'a str,
    pub queued: bool,
}

fn active(db: &Connection, session: &str) -> Result<Option<String>> {
    Ok(db.query_row("SELECT id FROM assistant_tasks WHERE target_session=? AND status IN ('queued','running','waiting_approval','waiting_question')",
        [session],|row|row.get(0)).optional()?)
}

// All text here is application-owned. Never copy a command, question, model
// error or another chat's reply into the timeline or a notification.
fn record(db: &Connection, task: &str, session: &str, kind: &str) -> Result<()> {
    let text = match kind {
        "brief" => "Бриф отправлен",
        "queued" => "В очереди",
        "running" => "В работе",
        "waiting_approval" => "Нужно разрешение пользователя",
        "waiting_question" => "Нужен ответ пользователя",
        "done" => "Работа завершена",
        "cancelled" => "Выполнение отменено",
        "error" => "Ошибка выполнения",
        "lost" => "Чат удалён",
        _ => return Err(err("Неизвестное состояние поручения")),
    };
    let key = id();
    db.execute("INSERT INTO assistant_activity(id,task_id,session_id,kind,text,created_at) VALUES(?,?,?,?,?,?)",
        params![key,task,session,kind,text,now()])?;
    if !matches!(kind, "running" | "brief" | "queued") {
        let payload = json!({"taskId":task,"sessionId":session,"event":kind});
        db.execute(
            "INSERT INTO assistant_inbox(id,kind,target_session,payload,created_at)
            SELECT ?,?,?,?,? FROM assistant_settings WHERE proactive_updates=1",
            params![key, kind, session, payload.to_string(), now()],
        )?;
    }
    Ok(())
}

fn transition(
    db: &Connection,
    task: &str,
    session: &str,
    status: &str,
    reason: Option<&str>,
) -> Result<bool> {
    let changed = db.execute(
        "UPDATE assistant_tasks SET status=?1,waiting_reason=?2,updated_at=?3
        WHERE id=?4 AND (status!=?1 OR waiting_reason IS NOT ?2)",
        params![status, reason, now(), task],
    )? != 0;
    if changed {
        record(db, task, session, status)?;
    }
    Ok(changed)
}

impl Delegation<'_> {
    // Called inside the transaction inserting the user message. A failed
    // send cannot leave a phantom task (or a message without its task).
    pub(crate) fn store(&self, db: &Connection, session: &str, message: &str) -> Result<String> {
        target(session)?;
        let title: String = db
            .query_row(
                "SELECT title FROM sessions WHERE id=? AND kind='chat' AND access!='full'",
                [session],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| err("Чат не найден или имеет полный доступ"))?;
        let current = active(db, session)?;
        let new_task = current.is_none();
        let task = current.unwrap_or_else(id);
        db.execute("INSERT INTO assistant_tasks(id,target_session,target_title_snapshot,brief,status,created_at,updated_at)
            VALUES(?1,?2,?3,?4,'queued',?5,?5) ON CONFLICT(id) DO UPDATE SET brief=excluded.brief,
            target_title_snapshot=excluded.target_title_snapshot,updated_at=excluded.updated_at",
            params![task,session,safe(&title,160),safe(self.brief,16000),now()])?;
        db.execute(
            "UPDATE messages SET assistant_task_id=? WHERE id=? AND session_id=?",
            params![task, message, session],
        )?;
        record(db, &task, session, "brief")?;
        // A follow-up does not replace the current run's waiting state. A new
        // queued task belongs to no run until its own message is accepted.
        if !self.queued {
            transition(db, &task, session, "running", None)?;
        } else if new_task {
            record(db, &task, session, "queued")?;
        }
        Ok(task)
    }
}

fn wait_label(status: &str) -> Option<&'static str> {
    match status {
        "waiting_question" => Some("Вопрос"),
        "waiting_approval" => Some("Подтверждение"),
        _ => None,
    }
}

// Run inside the same transaction as the queued -> sent update. Only the
// exact delegated message can give a run ownership of a queued task.
pub(crate) fn accept_brief(
    db: &Connection,
    session: &str,
    message: &str,
    waiting: Option<&str>,
) -> Result<bool> {
    let task: Option<String> = db
        .query_row(
            "SELECT t.id FROM assistant_tasks t JOIN messages m ON m.assistant_task_id=t.id
         WHERE m.id=? AND t.target_session=? AND t.status='queued'",
            params![message, session],
            |r| r.get(0),
        )
        .optional()?;
    let Some(task) = task else { return Ok(false) };
    let status = waiting.unwrap_or("running");
    transition(db, &task, session, status, wait_label(status))
}

// Recompute the brief after editing/removing queued messages. Never report a
// task as done merely because an unrelated, older run finished after deletion.
pub(crate) fn reconcile_queue(db: &Connection, session: &str) -> Result<()> {
    let Some(task) = active(db, session)? else {
        return Ok(());
    };
    let latest: Option<String> = db
        .query_row(
            "SELECT json_extract(p.data,'$.text') FROM messages m JOIN parts p ON p.message_id=m.id
         WHERE m.assistant_task_id=? AND p.type='text' ORDER BY m.rowid DESC,p.seq LIMIT 1",
            [&task],
            |r| r.get(0),
        )
        .optional()?;
    let emptied = db
        .prepare(
            "SELECT 1 FROM assistant_tasks WHERE id=?1 AND status='queued' AND NOT EXISTS
         (SELECT 1 FROM messages WHERE assistant_task_id=?1 AND status='queued')",
        )?
        .exists([&task])?;
    if let Some(brief) = latest.filter(|_| !emptied) {
        db.execute(
            "UPDATE assistant_tasks SET brief=?1,updated_at=?2 WHERE id=?3 AND brief!=?1",
            params![safe(&brief, 16000), now(), task],
        )?;
    } else {
        transition(db, &task, session, "cancelled", None)?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn deliver_queued(
        &self,
        session: &str,
        message: &str,
        waiting: Option<&Value>,
    ) -> Result<bool> {
        let waiting = waiting.and_then(|w| w["status"].as_str());
        let Some(task_started) = self.db.mark_sent(session, message, waiting)? else {
            return Ok(false);
        };
        if task_started {
            self.assistant_changed();
        }
        Ok(true)
    }

    pub(crate) fn recover_tasks(&self) -> Result<()> {
        // Only repair a crashed owner's state if no other Engine holds the
        // session. A paused queue remains resumable; never re-run a sent brief.
        let sessions=self.db.conn()?.prepare("SELECT target_session FROM assistant_tasks WHERE status IN ('running','waiting_approval','waiting_question') AND target_session IS NOT NULL")?
            .query_map([], |r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for session in sessions {
            if let Ok(_guard) = self.lock_session(&session) {
                self.change_task(&session, "error", None)?;
            }
        }
        Ok(())
    }

    pub(crate) fn has_active_task(&self, session: &str) -> Result<bool> {
        Ok(active(&*self.db.conn()?, session)?.is_some())
    }

    fn change_task(&self, session: &str, status: &str, reason: Option<&str>) -> Result<bool> {
        let mut db = self.db.conn()?;
        if active(&db, session)?.is_none() {
            return Ok(false);
        }
        let tx = db.transaction_with_behavior(Immediate)?;
        let task: Option<String> = tx.query_row(
            "SELECT id FROM assistant_tasks WHERE target_session=? AND status IN ('running','waiting_approval','waiting_question')",
            [session], |r| r.get(0)).optional()?;
        let Some(task) = task else { return Ok(false) };
        let queued = matches!(status, "done" | "error" | "cancelled")
            && tx
                .prepare("SELECT 1 FROM messages WHERE assistant_task_id=? AND status='queued'")?
                .exists([&task])?;
        let changed = transition(
            &tx,
            &task,
            session,
            if queued { "queued" } else { status },
            reason,
        )?;
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn task_status(&self, session: &str, status: &str) {
        if session != ID && self.change_task(session, status, None).unwrap_or(false) {
            self.assistant_changed();
        }
    }

    pub(crate) async fn waiting(&self, e: &Events, wait: Option<(&str, &str)>) {
        if e.session == ID {
            return;
        }
        let mut runs = self.runs.lock().await;
        let Some(run) = runs.get_mut(&e.run) else {
            return;
        };
        let (status, reason) = match wait {
            Some((status, text)) => (status, Some(safe(text, 240))),
            None => ("running", None),
        };
        run.waiting = reason
            .as_ref()
            .map(|text| json!({"status":status,"text":text}));
        // Do not persist arbitrary question text. It is available only while pending.
        let label = wait_label(status);
        if self.change_task(&e.session, status, label).unwrap_or(false) {
            self.assistant_changed();
        }
    }

    pub(crate) fn delete_chat(&self, session: &str) -> Result<()> {
        let mut db = self.db.conn()?;
        let tx = db.transaction_with_behavior(Immediate)?;
        let ids = tx
            .prepare("SELECT id FROM assistant_tasks WHERE target_session=?")?
            .query_map([session], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for task in &ids {
            transition(&tx, task, session, "lost", None)?;
        }
        tx.execute("DELETE FROM sessions WHERE id=? AND kind='chat'", [session])?;
        tx.commit()?;
        drop(db);
        if !ids.is_empty() {
            self.assistant_changed();
        }
        Ok(())
    }

    pub async fn assistant_cancel_task(&self, task_id: String) -> Result<Value> {
        let session:String=self.db.conn()?.query_row("SELECT target_session FROM assistant_tasks WHERE id=? AND target_session IS NOT NULL",[&task_id],|r|r.get(0))
            .optional()?.ok_or_else(||err("Поручение или чат не найден"))?;
        self.cancel_chat(&session, Some(&task_id)).await
    }

    pub(super) async fn cancel_chat(&self, session: &str, expected: Option<&str>) -> Result<Value> {
        target(session)?;
        let runs = self.runs.lock().await;
        let db = self.db.conn()?;
        if !db
            .prepare("SELECT 1 FROM sessions WHERE id=? AND kind='chat'")?
            .exists([session])?
        {
            return Err(err("Чат не найден"));
        }
        if let Some(task) = expected {
            if active(&db, session)?.as_deref() != Some(task) {
                return Ok(json!({"status":"idle"}));
            }
            if db
                .prepare("SELECT 1 FROM assistant_tasks WHERE id=? AND status='queued'")?
                .exists([task])?
            {
                return Ok(json!({"status":"queued"}));
            }
        }
        if let Some((id, run)) = runs.iter().find(|(_, run)| run.session == session) {
            run.token.cancel();
            return Ok(json!({"status":"cancelling","runId":id}));
        }
        let _guard = self.lock_session(session)?;
        Ok(json!({"status":"idle"}))
    }
}
