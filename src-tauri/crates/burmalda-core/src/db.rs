use crate::auth::tokens::{self, Credentials};
use crate::error::{Result, err};
use crate::llm::limits::AccountLimits;
use rusqlite::{Connection, params};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;
mod history;
pub use history::{Message, Settings, UndoRecord};

// All pool mutations, including the timer and UI commands, share this mutex.
// Network requests run outside the lock and commit against the grant they used.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);
pub struct ActiveGrant {
    pub credentials: Credentials,
    pub version: i64,
}
pub fn id() -> String {
    Uuid::new_v4().to_string()
}
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub email: String,
    pub plan: String,
    pub enabled: bool,
    pub priority: i64,
    pub status: String,
    pub limited_until: Option<i64>,
    pub last_error: Option<String>,
    pub limits: Option<AccountLimits>,
}

impl Db {
    pub fn new(mut c: Connection) -> Result<Self> {
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        c.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode=WAL; PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS accounts(id TEXT PRIMARY KEY,email TEXT NOT NULL,chatgpt_account_id TEXT NOT NULL,
            plan TEXT,access_token TEXT,refresh_token TEXT,expires_at INTEGER,priority INTEGER,enabled INTEGER DEFAULT 1,
            status TEXT DEFAULT 'ok',limited_until INTEGER,last_error TEXT,created_at INTEGER, UNIQUE(email,chatgpt_account_id));")?;
        if !c
            .prepare("SELECT * FROM accounts")?
            .column_names()
            .contains(&"grant_version")
        {
            c.execute_batch(
                "ALTER TABLE accounts ADD COLUMN grant_version INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        if !c
            .prepare("SELECT * FROM accounts")?
            .column_names()
            .contains(&"limits")
        {
            c.execute_batch("ALTER TABLE accounts ADD COLUMN limits TEXT")?;
        }
        c.execute_batch(include_str!("db/schema.sql"))?;
        if c.query_row(
            "SELECT [notnull] FROM pragma_table_info('sessions') WHERE name='workspace_id'",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            // Rebuild the parent without cascading deletes into messages and parts.
            c.pragma_update(None, "foreign_keys", false)?;
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute_batch("CREATE TABLE sessions_new(
                id TEXT PRIMARY KEY, workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
                title TEXT NOT NULL, model TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
            ); INSERT INTO sessions_new SELECT id,workspace_id,title,model,created_at,updated_at FROM sessions ORDER BY rowid;
            DROP TABLE sessions; ALTER TABLE sessions_new RENAME TO sessions;
            CREATE INDEX by_workspace ON sessions(workspace_id,updated_at DESC);")?;
            if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
                return Err(err("Нарушена целостность истории чатов"));
            }
            tx.commit()?;
            c.pragma_update(None, "foreign_keys", true)?;
        }
        if !c
            .prepare("SELECT * FROM messages")?
            .column_names()
            .contains(&"model")
        {
            // Older messages have no reliable source model; leave them unlabelled.
            c.execute_batch("ALTER TABLE messages ADD COLUMN model TEXT")?;
        }
        if !c
            .prepare("SELECT * FROM sessions")?
            .column_names()
            .contains(&"effort")
        {
            c.execute_batch(
                "ALTER TABLE sessions ADD COLUMN effort TEXT NOT NULL DEFAULT 'medium'",
            )?;
        }
        if !c
            .prepare("SELECT * FROM sessions")?
            .column_names()
            .contains(&"access")
        {
            c.execute_batch("ALTER TABLE sessions ADD COLUMN access TEXT NOT NULL DEFAULT 'ask' CHECK(access IN ('ask','auto','full'))")?;
        }
        if !c
            .prepare("SELECT * FROM sessions")?
            .column_names()
            .contains(&"title_locked")
        {
            c.execute_batch(
                "ALTER TABLE sessions ADD COLUMN title_locked INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        if !c
            .prepare("SELECT * FROM sessions")?
            .column_names()
            .contains(&"title_ready")
        {
            // Existing chats keep their historical titles; only chats created
            // after this migration get a model-generated title.
            c.execute_batch(
                "ALTER TABLE sessions ADD COLUMN title_ready INTEGER NOT NULL DEFAULT 0; UPDATE sessions SET title_ready=1",
            )?;
        }
        if !c
            .prepare("SELECT * FROM workspaces")?
            .column_names()
            .contains(&"is_default")
        {
            c.execute_batch(
                "ALTER TABLE workspaces ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        if !c
            .prepare("SELECT * FROM messages")?
            .column_names()
            .contains(&"status")
        {
            c.execute_batch("ALTER TABLE messages ADD COLUMN status TEXT NOT NULL DEFAULT 'sent' CHECK(status IN ('queued','sent'))")?;
        }
        if !c
            .prepare("SELECT * FROM session_context")?
            .column_names()
            .contains(&"limit_tokens")
        {
            c.execute_batch(
                "ALTER TABLE session_context ADD COLUMN limit_tokens INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !tx
            .prepare("SELECT * FROM sessions")?
            .column_names()
            .contains(&"kind")
        {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat' CHECK(kind IN ('chat','assistant'))")?;
        }
        tx.execute_batch(include_str!("db/assistant.sql"))?;
        if !tx
            .prepare("SELECT * FROM messages")?
            .column_names()
            .contains(&"assistant_task_id")
        {
            tx.execute_batch("ALTER TABLE messages ADD COLUMN assistant_task_id TEXT REFERENCES assistant_tasks(id)")?;
        }
        tx.execute_batch("CREATE INDEX IF NOT EXISTS delegated_messages ON messages(assistant_task_id) WHERE assistant_task_id IS NOT NULL")?;
        // A fresh profile gets its first workspace in ensure_default_workspace.
        let defaults = Settings::default();
        tx.execute("INSERT INTO sessions(id,kind,workspace_id,title,model,effort,created_at,updated_at,title_locked,title_ready)
            VALUES ('assistant','assistant',(SELECT id FROM workspaces WHERE is_default=1 LIMIT 1),
                    'Burmalda Assistant',?1,?2,?3,?3,1,1) ON CONFLICT(id) DO NOTHING",
            params![defaults.model,defaults.effort,now()])?;
        if !tx
            .prepare("SELECT 1 FROM sessions WHERE id='assistant' AND kind='assistant'")?
            .exists([])?
        {
            return Err(err("Зарезервированный идентификатор ассистента уже занят"));
        }
        tx.commit()?;
        Ok(Self(Arc::new(Mutex::new(c))))
    }
    pub fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.0.lock().map_err(|_| err("База данных недоступна"))
    }
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let db = self.conn()?;
        let mut q = db.prepare("SELECT id,email,plan,enabled,priority,status,limited_until,last_error,limits FROM accounts ORDER BY priority,created_at,id")?;
        let rows = q.query_map([], |r| {
            let limits: Option<String> = r.get(8)?;
            Ok(Account {
                id: r.get(0)?,
                email: r.get(1)?,
                plan: r.get(2)?,
                enabled: r.get(3)?,
                priority: r.get(4)?,
                status: r.get(5)?,
                limited_until: r.get(6)?,
                last_error: r.get(7)?,
                limits: limits.and_then(|json| serde_json::from_str(&json).ok()),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn save_limits(&self, id: &str, limits: &AccountLimits) -> Result<bool> {
        use rusqlite::OptionalExtension;
        let json = serde_json::to_string(limits)?;
        let db = self.conn()?;
        let old: Option<Option<String>> = db
            .query_row("SELECT limits FROM accounts WHERE id=?", [id], |r| r.get(0))
            .optional()?;
        let Some(old) = old else {
            return Ok(false);
        };
        if old.as_deref() == Some(json.as_str()) {
            return Ok(false);
        }
        db.execute("UPDATE accounts SET limits=? WHERE id=?", params![json, id])?;
        Ok(true)
    }
    pub fn save_login(&self, c: &Credentials) -> Result<()> {
        self.conn()?.execute("INSERT INTO accounts(id,email,chatgpt_account_id,plan,access_token,refresh_token,expires_at,priority,created_at)
            VALUES(?,?,?,?,?,?,?,(SELECT COALESCE(MAX(priority),-1)+1 FROM accounts),?) ON CONFLICT(email,chatgpt_account_id) DO UPDATE SET
            access_token=excluded.access_token,refresh_token=excluded.refresh_token,plan=excluded.plan,expires_at=excluded.expires_at,
            status=CASE WHEN status='limited' THEN status ELSE 'ok' END,last_error=NULL,grant_version=grant_version+1",
            params![id(),c.email,c.account,c.plan,tokens::seal(&c.access)?,tokens::seal(&c.refresh)?,c.expires,now()])?;
        Ok(())
    }
    pub fn active_grant(&self, id: &str) -> Result<ActiveGrant> {
        self.load_grant(id, true)
    }
    pub(crate) fn load_grant(&self, id: &str, mark_failure: bool) -> Result<ActiveGrant> {
        use rusqlite::OptionalExtension;
        let (mut c, version) = self.conn()?.query_row(
            "SELECT email,chatgpt_account_id,plan,access_token,refresh_token,expires_at,grant_version
             FROM accounts WHERE id=? AND enabled=1 AND status='ok'",[id],|r| Ok((Credentials{
                email:r.get(0)?,account:r.get(1)?,plan:r.get(2)?,access:r.get(3)?,refresh:r.get(4)?,expires:r.get(5)?}, r.get(6)?)))
            .optional()?.ok_or_else(||err("Аккаунт недоступен"))?;
        let open = |s: &str| {
            tokens::open(s).inspect_err(|e| {
                if mark_failure {
                    let _ = self.mark(id, version, None, &e.to_string());
                }
            })
        };
        c.access = open(&c.access)?;
        c.refresh = open(&c.refresh)?;
        Ok(ActiveGrant {
            credentials: c,
            version,
        })
    }
    pub fn update_grant(&self, id: &str, c: &Credentials, expected: Option<i64>) -> Result<()> {
        let rows=self.conn()?.execute("UPDATE accounts SET access_token=?,refresh_token=?,expires_at=?,plan=?,
            status=CASE WHEN status='limited' THEN status ELSE 'ok' END,last_error=NULL,grant_version=grant_version+1
            WHERE id=? AND chatgpt_account_id=? AND email=? AND (? IS NULL OR grant_version=?)",
            params![tokens::seal(&c.access)?,tokens::seal(&c.refresh)?,c.expires,c.plan,id,c.account,c.email,expected,expected])?;
        if rows != 1 && expected.is_none() {
            return Err(err(
                "Аккаунт не совпадает. Войдите с исходным адресом почты.",
            ));
        }
        Ok(())
    }
    pub fn reset_limits(&self, at: i64) -> Result<bool> {
        Ok(self.conn()?.execute("UPDATE accounts SET status='ok',limited_until=NULL,last_error=NULL WHERE status='limited' AND limited_until<=?",[at])?>0)
    }
    pub fn mark(&self, id: &str, version: i64, until: Option<i64>, message: &str) -> Result<()> {
        let status = if until.is_some() {
            "limited"
        } else {
            "needs_relogin"
        };
        self.conn()?.execute(
            "UPDATE accounts SET status=?,limited_until=?,last_error=? WHERE id=? AND grant_version=? AND status='ok'",
            params![status, until, message, id, version],
        )?;
        Ok(())
    }
    pub fn reorder(&self, key: &str, priority: usize) -> Result<()> {
        let mut db = self.conn()?;
        let tx = db.transaction()?;
        let mut ids = tx
            .prepare("SELECT id FROM accounts ORDER BY priority,created_at,id")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let from = ids
            .iter()
            .position(|id| id == key)
            .ok_or_else(|| err("Аккаунт удалён"))?;
        let item = ids.remove(from);
        ids.insert(priority.min(ids.len()), item);
        for (i, id) in ids.iter().enumerate() {
            tx.execute("UPDATE accounts SET priority=? WHERE id=?", params![i, id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::limits::LimitWindow;

    #[test]
    fn migrates_limits_column_and_roundtrips_snapshot() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE accounts(id TEXT PRIMARY KEY,email TEXT NOT NULL,chatgpt_account_id TEXT NOT NULL,
                plan TEXT,access_token TEXT,refresh_token TEXT,expires_at INTEGER,priority INTEGER,
                enabled INTEGER DEFAULT 1,status TEXT DEFAULT 'ok',limited_until INTEGER,last_error TEXT,
                created_at INTEGER, UNIQUE(email,chatgpt_account_id));",
            )
            .unwrap();
        let db = Db::new(connection).unwrap();
        db.save_login(&Credentials {
            email: "dev@example.com".into(),
            account: "org".into(),
            access: "example".into(),
            refresh: "example".into(),
            plan: "plus".into(),
            expires: now() + 500,
        })
        .unwrap();
        let account = &db.accounts().unwrap()[0];
        assert!(account.limits.is_none());
        let snapshot = AccountLimits {
            session: Some(LimitWindow {
                used_percent: 55.0,
                window_minutes: Some(300),
                resets_at: Some(1_700_003_600),
            }),
            weekly: Some(LimitWindow {
                used_percent: 28.0,
                window_minutes: Some(10080),
                resets_at: Some(1_700_600_000),
            }),
            plan: Some("plus".into()),
            credits: Some("$5.00".into()),
            updated_at: 1_700_000_000,
        };
        assert!(db.save_limits(&account.id, &snapshot).unwrap());
        assert!(!db.save_limits(&account.id, &snapshot).unwrap());
        let loaded = db.accounts().unwrap().remove(0).limits.unwrap();
        assert_eq!(loaded, snapshot);
        assert!(!db.save_limits("missing", &snapshot).unwrap());
        db.conn()
            .unwrap()
            .execute(
                "UPDATE accounts SET limits='not json' WHERE id=?",
                [&account.id],
            )
            .unwrap();
        assert!(db.accounts().unwrap()[0].limits.is_none());
    }
}
