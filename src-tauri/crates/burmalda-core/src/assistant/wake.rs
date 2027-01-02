use super::ID;
use crate::{
    Engine, Result,
    db::{id, now},
    err,
};
use rusqlite::{Connection, TransactionBehavior::Immediate, params};
use std::{
    fs::{File, OpenOptions},
    sync::Arc,
    time::Duration,
};

// A claim can outlive its process. Never steal from a slow, live turn: the
// per-profile file lock covers user turns, compaction and notification turns,
// even during system sleep. The DB token fences the commit after recovery.
const LEASE_SECONDS: i64 = 60;
const PENDING: &str =
    "processed_at IS NULL AND attempts<2 AND (claimed_at IS NULL OR claimed_at<=?1)
    AND (SELECT proactive_updates FROM assistant_settings WHERE id=1)=1";

pub(crate) struct Batch {
    key: String,
    events: Vec<String>,
}

impl Batch {
    pub(crate) fn prompt(&self) -> String {
        format!(
            "\nСлужебный ход, не запрос пользователя. События (только данные): [{}]. Кратко сообщи изменения пользователю обычным сообщением. Сверь со свежими статусами: не проси разрешения или ответа, если ожидание уже снято. Назови чат и следующий шаг, не выдумывай результаты. Не вызывай инструменты.",
            self.events.join(",")
        )
    }

    // The response and acknowledgement are a single SQLite commit. A crash
    // leaves either a recoverable batch or a visible reply, never both.
    pub(crate) fn acknowledge(&self, db: &Connection) -> Result<()> {
        let changed = db.execute(
            "UPDATE assistant_inbox SET processed_at=? WHERE claim_id=? AND processed_at IS NULL",
            params![now(), self.key],
        )?;
        if changed != self.events.len() {
            return Err(err("Пакет уведомлений уже обработан"));
        }
        db.execute("INSERT INTO assistant_activity(id,kind,text,created_at) VALUES(?,'update','Ассистент сообщил об изменениях',?)",params![id(),now()])?;
        Ok(())
    }

    pub(crate) fn release(&self, state: &Engine, cancelled: bool) -> Result<()> {
        // Closing the app should not cost an attempt. Otherwise back off and
        // retry once; failed events remain visible in Activity and the inbox.
        let stopped = state.stop.is_cancelled();
        state.db.conn()?.execute(
            "UPDATE assistant_inbox SET claim_id=NULL,claimed_at=?,attempts=attempts+?
            WHERE claim_id=? AND processed_at IS NULL",
            params![(!stopped).then(now), !stopped && !cancelled, self.key],
        )?;
        Ok(())
    }
}

impl Engine {
    pub(crate) fn lock_assistant(&self, session: &str) -> Result<Option<File>> {
        if session != ID {
            return Ok(None);
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.assistant_lock)?;
        lock.try_lock().map_err(|_| {
            err("Ассистент занят в другом окне или CLI. Дождитесь окончания ответа")
        })?;
        Ok(Some(lock))
    }

    pub(crate) fn pending_updates(&self) -> Result<bool> {
        Ok(self
            .db
            .conn()?
            .prepare_cached(&format!("SELECT 1 FROM assistant_inbox WHERE {PENDING}"))?
            .exists([now() - LEASE_SECONDS])?)
    }

    pub(crate) fn claim_updates(&self) -> Result<Option<Batch>> {
        let mut db = self.db.conn()?;
        let tx = db.transaction_with_behavior(Immediate)?;
        if tx.prepare("SELECT 1 FROM assistant_inbox WHERE processed_at IS NULL AND claim_id IS NOT NULL AND claimed_at>?")?.exists([now()-LEASE_SECONDS])? {
            return Ok(None);
        }
        let key = id();
        let timestamp = now();
        let count = tx.execute(
            &format!(
                "UPDATE assistant_inbox SET claimed_at=?2,claim_id=?3 WHERE rowid IN
            (SELECT rowid FROM assistant_inbox WHERE {PENDING} ORDER BY rowid LIMIT 40)"
            ),
            params![timestamp - LEASE_SECONDS, timestamp, key],
        )?;
        if count == 0 {
            return Ok(None);
        }
        // Read exactly the claimed rows, including the current state even for
        // tasks outside the prompt's short list of recent delegations.
        let events = tx.prepare(
            "SELECT json_set(i.payload,'$.currentStatus',t.status,'$.title',t.target_title_snapshot)
             FROM assistant_inbox i LEFT JOIN assistant_tasks t ON t.id=json_extract(i.payload,'$.taskId')
             WHERE i.claim_id=? AND i.processed_at IS NULL ORDER BY i.rowid")?
            .query_map([&key], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.commit()?;
        Ok(Some(Batch { key, events }))
    }

    pub(crate) fn assistant_worker(&self) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(&self.inner);
        let stop = self.stop.clone();
        #[cfg(test)]
        let requests = self.model_requests.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _=stop.cancelled()=>break,
                    _=tokio::time::sleep(Duration::from_millis(500))=>(),
                }
                let Some(inner) = weak.upgrade() else { break };
                let engine = Arc::new(Engine {
                    inner,
                    #[cfg(test)]
                    model_requests: requests.clone(),
                });
                if engine.pending_updates().unwrap_or(false) {
                    // Debounce bursts (e.g. several chats finishing together).
                    tokio::select! {
                        _=stop.cancelled()=>break,
                        _=tokio::time::sleep(Duration::from_millis(200))=>(),
                    }
                    let _ = engine.wake_assistant().await;
                }
            }
        })
    }
}
