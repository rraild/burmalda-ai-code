use crate::{
    Backend,
    auth::{oauth, tokens::Credentials},
    db::{Account, ActiveGrant, now},
    error::{Result, err},
    events::Events,
    llm::{
        codex,
        limits::AccountLimits,
        types::{Failure, Step},
    },
};
use chrono::{Local, TimeZone};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex;

pub fn timer(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            if app
                .state::<Backend>()
                .db
                .reset_limits(now())
                .unwrap_or(false)
            {
                let _ = app.emit("accounts-changed", ());
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
}

fn exhausted(accounts: &[Account]) -> String {
    if let Some(reset) = accounts
        .iter()
        .filter(|a| a.enabled && a.status == "limited")
        .filter_map(|a| a.limited_until)
        .min()
    {
        let mins = (reset.saturating_sub(now()).max(1).saturating_add(59)) / 60;
        let at = Local
            .timestamp_opt(reset, 0)
            .single()
            .map(|d| d.format("%H:%M").to_string())
            .unwrap_or_default();
        return format!(
            "Все аккаунты в лимите. Ближайший сброс в {at} (через {} ч {} мин).",
            mins / 60,
            mins % 60
        );
    }
    if accounts.is_empty() {
        "Войдите в ChatGPT-аккаунт".into()
    } else if accounts.iter().all(|a| !a.enabled) {
        "Включите аккаунт в настройках".into()
    } else {
        "Нет доступных аккаунтов. Повторите вход в настройках.".into()
    }
}

pub enum AccountPolicy {
    Normal,
    ReadOnly,
}

trait Transport {
    async fn send(&mut self, c: &Credentials) -> std::result::Result<(), Failure>;
    /// Quota snapshot observed in the last response headers, if any.
    fn take_limits(&mut self) -> Option<AccountLimits> {
        None
    }
}
struct ResponseStream<'a> {
    client: &'a reqwest::Client,
    events: &'a Events,
    body: &'a Value,
    step: &'a mut Step,
    turn: &'a mut codex::TurnState,
}
impl Transport for ResponseStream<'_> {
    async fn send(&mut self, c: &Credentials) -> std::result::Result<(), Failure> {
        codex::stream(
            self.client,
            c,
            &self.events.session,
            self.body,
            self.step,
            self.turn,
            |k, d| self.events.delta(k, d),
        )
        .await
    }
    fn take_limits(&mut self) -> Option<AccountLimits> {
        self.turn.take_limits()
    }
}

impl Backend {
    async fn account_lock(&self, id: &str) -> Arc<Mutex<()>> {
        self.refresh
            .lock()
            .await
            .entry(id.to_owned())
            .or_default()
            .clone()
    }

    async fn credential<F>(
        &self,
        id: &str,
        rejected: Option<i64>,
        changed: impl FnOnce() + Send + 'static,
        refresh: impl FnOnce(Credentials) -> F,
    ) -> Result<ActiveGrant>
    where
        F: Future<Output = Result<Credentials>> + Send + 'static,
    {
        let guard = self.account_lock(id).await.lock_owned().await;
        let old = self.db.active_grant(id)?;
        if rejected.map_or(
            old.credentials.expires.saturating_sub(now()) >= 60,
            |version| version != old.version,
        ) {
            return Ok(old);
        }
        // Stop may drop the caller while OpenAI is rotating the refresh token.
        // Finish the exchange and persist its result with the account lock held.
        let db = self.db.clone();
        let id = id.to_owned();
        let request = refresh(old.credentials);
        tokio::spawn(async move {
            let _guard = guard;
            match request.await {
                Ok(c) => db.update_grant(&id, &c, Some(old.version))?,
                Err(e) => db.mark(&id, old.version, None, &e.to_string())?,
            }
            changed();
            db.active_grant(&id)
        })
        .await
        .map_err(|_| err("Не удалось обновить данные входа"))?
    }

    async fn rotate(
        &self,
        mut transport: impl Transport,
        changed: impl Fn() + Clone + Send + 'static,
        limits_changed: impl Fn(),
        mut switch: impl FnMut(&str, &str, &str),
    ) -> Result<()> {
        let mut exclude = HashSet::new();
        let mut previous = None::<(String, &str)>;
        let max = self.db.accounts()?.len();
        let refresh = |unauthorized| {
            let client = self.client.clone();
            move |c: Credentials| async move { oauth::refresh(&client, &c, unauthorized).await }
        };
        while exclude.len() < max {
            if self.db.reset_limits(now())? {
                changed()
            }
            let Some(a) = self
                .db
                .accounts()?
                .into_iter()
                .find(|a| a.enabled && a.status == "ok" && !exclude.contains(&a.id))
            else {
                break;
            };
            exclude.insert(a.id.clone());
            let Ok(mut c) = self
                .credential(&a.id, None, changed.clone(), refresh(false))
                .await
            else {
                changed();
                previous.get_or_insert((a.email, "Требуется вход"));
                continue;
            };
            if let Some((from, reason)) = previous.take() {
                switch(&from, &a.email, reason)
            }
            let mut result = transport.send(&c.credentials).await;
            self.save_observed(&a.id, &mut transport, &limits_changed);
            if matches!(result, Err(Failure::Unauthorized)) {
                match self
                    .credential(&a.id, Some(c.version), changed.clone(), refresh(true))
                    .await
                {
                    Ok(fresh) => {
                        c = fresh;
                        result = transport.send(&c.credentials).await;
                        self.save_observed(&a.id, &mut transport, &limits_changed);
                    }
                    Err(_) => {
                        changed();
                        previous = Some((a.email, "Требуется вход"));
                        continue;
                    }
                }
            }
            let reason = match result {
                Ok(()) => return Ok(()),
                Err(Failure::Limit(s)) => {
                    self.db.mark(
                        &a.id,
                        c.version,
                        Some(now().saturating_add(s)),
                        "Достигнут лимит ChatGPT",
                    )?;
                    "Лимит"
                }
                Err(Failure::Unauthorized) => {
                    self.db
                        .mark(&a.id, c.version, None, "Повторите вход в ChatGPT")?;
                    "Требуется вход"
                }
                Err(other) => return Err(err(other.description())),
            };
            changed();
            previous = Some((a.email, reason));
        }
        Err(err(exhausted(&self.db.accounts()?)))
    }
    fn save_observed(&self, id: &str, transport: &mut impl Transport, limits_changed: &impl Fn()) {
        let Some(snapshot) = transport.take_limits() else {
            return;
        };
        if self.db.save_limits(id, &snapshot).unwrap_or(false) {
            limits_changed();
        }
    }

    /// Fetches the account quota by hand. Uses the same refresh lock as
    /// streaming requests, so a rotating token is refreshed only once.
    pub async fn refresh_limits(&self, id: &str) -> Result<AccountLimits> {
        let client = self.client.clone();
        let first = client.clone();
        let mut grant = self
            .credential(
                id,
                None,
                || {},
                move |c| async move { oauth::refresh(&first, &c, false).await },
            )
            .await?;
        let snapshot = match codex::usage(&client, &grant.credentials).await {
            Ok(snapshot) => snapshot,
            Err(Failure::Unauthorized) => {
                let retry = client.clone();
                grant = self
                    .credential(
                        id,
                        Some(grant.version),
                        || {},
                        move |c| async move { oauth::refresh(&retry, &c, true).await },
                    )
                    .await?;
                codex::usage(&client, &grant.credentials)
                    .await
                    .map_err(|e| err(e.description()))?
            }
            Err(e) => return Err(err(e.description())),
        };
        self.db.save_limits(id, &snapshot)?;
        Ok(snapshot)
    }

    pub async fn respond(
        &self,
        events: &Events,
        body: &Value,
        step: &mut Step,
        turn: &mut codex::TurnState,
        policy: AccountPolicy,
    ) -> Result<()> {
        if matches!(policy, AccountPolicy::ReadOnly) {
            // A standalone Git draft must not rotate credentials, persist quota
            // snapshots or emit model deltas into the chat.
            let accounts = self.db.accounts()?;
            let mut last = None;
            for a in accounts.iter().filter(|a| a.enabled && a.status == "ok") {
                let grant = self.db.load_grant(&a.id, false)?;
                match codex::stream(
                    &self.client,
                    &grant.credentials,
                    &events.session,
                    body,
                    step,
                    turn,
                    |_, _| {},
                )
                .await
                {
                    Ok(()) => return Ok(()),
                    Err(f @ (Failure::Unauthorized | Failure::Limit(_))) => {
                        last = Some(f.description())
                    }
                    Err(f) => return Err(err(f.description())),
                }
            }
            return Err(err(last.unwrap_or_else(|| exhausted(&accounts))));
        }
        let app = events.app.clone();
        let limits_app = events.app.clone();
        self.rotate(
            ResponseStream {
                client: &self.client,
                events,
                body,
                step,
                turn,
            },
            move || {
                let _ = app.emit("accounts-changed", ());
            },
            move || {
                let _ = limits_app.emit("limits-changed", ());
            },
            |from, to, reason| {
                events.emit(
                    "account_switch",
                    json!({"fromEmail":from,"toEmail":to,"reason":reason}),
                )
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture<F>(F);
    impl<F: FnMut(&Credentials) -> std::result::Result<(), Failure>> Transport for Fixture<F> {
        async fn send(&mut self, c: &Credentials) -> std::result::Result<(), Failure> {
            (self.0)(c)
        }
    }
    fn fixture() -> Backend {
        let db = crate::db::Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let backend = Backend {
            mcp: crate::mcp::Manager::new(db.clone()).unwrap(),
            catalog: Default::default(),
            approvals: Default::default(),
            questions: Default::default(),
            grants: Default::default(),
            runs: Default::default(),
            db,
            attachments: crate::attachments::Store::new(std::env::temp_dir()),
            pending: Default::default(),
            browsers: crate::browser::Manager::new(
                std::env::temp_dir().join("burmalda-browser-test"),
            ),
            client: reqwest::Client::new(),
            login: Default::default(),
            refresh: Default::default(),
        };
        let db = &backend.db;
        for user in ["a", "b"] {
            db.save_login(&Credentials {
                access: "example".into(),
                refresh: "example".into(),
                email: user.into(),
                plan: "plus".into(),
                account: user.into(),
                expires: now() + 500,
            })
            .unwrap()
        }
        backend
    }

    #[tokio::test]
    async fn concurrent_401_refreshes_once_even_if_first_run_is_cancelled() {
        let backend = fixture();
        let id = &backend.db.accounts().unwrap()[0].id;
        let (start, started) = tokio::sync::oneshot::channel();
        let (finish, done) = tokio::sync::oneshot::channel();
        {
            let first = backend.credential(
                id,
                Some(0),
                || {},
                |mut c| async move {
                    start.send(()).unwrap();
                    done.await.unwrap();
                    c.refresh = "rotated".into();
                    Ok(c)
                },
            );
            tokio::select! { _ = first => panic!("finished prematurely"), _ = started => () }
        }
        finish.send(()).unwrap();
        let second = backend
            .credential(
                id,
                Some(0),
                || {},
                |_| async { panic!("duplicate refresh") },
            )
            .await
            .unwrap();
        assert_eq!(second.version, 1);
        assert!(second.credentials.refresh == "rotated");
    }

    #[tokio::test]
    async fn stale_refresh_and_error_cannot_overwrite_login() {
        let backend = fixture();
        let db = backend.db.clone();
        let id = &db.accounts().unwrap()[0].id;
        let current = backend
            .credential(
                id,
                Some(0),
                || {},
                |mut c| async move {
                    c.refresh = "new login".into();
                    db.save_login(&c)?;
                    c.refresh = "outdated".into();
                    Ok(c)
                },
            )
            .await
            .unwrap();
        backend.db.mark(id, 0, None, "late 401").unwrap();
        assert!(current.credentials.refresh == "new login");
        assert_eq!(backend.db.active_grant(id).unwrap().version, 1);
    }

    #[tokio::test]
    async fn disabled_during_refresh_saves_rotation_but_prevents_request() {
        let backend = fixture();
        let db = backend.db.clone();
        let id = &db.accounts().unwrap()[0].id;
        let result = backend
            .credential(
                id,
                Some(0),
                || {},
                |c| async move {
                    db.conn()?.execute("UPDATE accounts SET enabled=0", [])?;
                    Ok(c)
                },
            )
            .await;
        assert!(result.is_err());
        backend
            .db
            .conn()
            .unwrap()
            .execute("UPDATE accounts SET enabled=1", [])
            .unwrap();
        assert_eq!(backend.db.active_grant(id).unwrap().version, 1);
    }

    #[tokio::test]
    async fn observed_limits_are_saved_before_rotation() {
        struct Quota(Option<AccountLimits>);
        impl Transport for Quota {
            async fn send(&mut self, c: &Credentials) -> std::result::Result<(), Failure> {
                if c.email == "a" {
                    Err(Failure::Limit(60))
                } else {
                    Ok(())
                }
            }
            fn take_limits(&mut self) -> Option<AccountLimits> {
                self.0.take()
            }
        }
        let backend = fixture();
        let snapshot = AccountLimits {
            session: Some(crate::llm::limits::LimitWindow {
                used_percent: 100.0,
                window_minutes: Some(300),
                resets_at: Some(1_700_000_000),
            }),
            weekly: None,
            plan: None,
            credits: None,
            updated_at: 1_699_999_000,
        };
        let notified = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let flag = notified.clone();
        backend
            .rotate(
                Quota(Some(snapshot.clone())),
                || {},
                move || {
                    flag.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                },
                |_, _, _| {},
            )
            .await
            .unwrap();
        assert_eq!(notified.load(std::sync::atomic::Ordering::SeqCst), 1);
        let rows = backend.db.accounts().unwrap();
        assert_eq!(rows[0].status, "limited");
        assert_eq!(rows[0].limits.as_ref(), Some(&snapshot));
        assert!(rows[1].limits.is_none());
    }

    #[tokio::test]
    async fn rotation_cooldown_priority_and_no_retry_on_interruption() {
        let backend = fixture();
        let db = &backend.db;
        let mut attempts = vec![];
        let mut switches = 0;
        backend
            .rotate(
                Fixture(|c: &Credentials| {
                    attempts.push(c.email.clone());
                    if c.email == "a" {
                        Err(Failure::Limit(120))
                    } else {
                        Ok(())
                    }
                }),
                || {},
                || {},
                |from, to, _| {
                    assert_eq!((from, to), ("a", "b"));
                    switches += 1
                },
            )
            .await
            .unwrap();
        assert_eq!(attempts, ["a", "b"]);
        assert_eq!(switches, 1);
        let rows = db.accounts().unwrap();
        assert_eq!(rows[0].status, "limited");
        assert!(!db.reset_limits(now()).unwrap());
        db.mark(&rows[1].id, 0, Some(now() + 90), "лимит").unwrap();
        assert!(exhausted(&db.accounts().unwrap()).contains("Ближайший сброс"));
        assert!(db.reset_limits(now() + 200).unwrap());
        db.reorder(&rows[1].id, 0).unwrap();
        attempts.clear();
        assert!(
            backend
                .rotate(
                    Fixture(|c: &Credentials| {
                        attempts.push(c.email.clone());
                        Err(Failure::Other("прервано".into()))
                    }),
                    || {},
                    || {},
                    |_, _, _| panic!()
                )
                .await
                .is_err()
        );
        assert_eq!(attempts, ["b"]);
    }
}
