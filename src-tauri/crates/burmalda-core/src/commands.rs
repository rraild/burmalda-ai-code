use crate::{
    Engine,
    attachments::{self, Attachment, Store},
    auth::oauth,
    db::{self, Account},
    error::{Result, err},
    events::Events,
    llm::{catalog, types},
    tools::access::{Access, Decision},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

impl Engine {
    pub fn accounts_list(&self) -> Result<Vec<Account>> {
        self.db.accounts()
    }

    pub async fn accounts_add_oauth(&self) -> Result<String> {
        sign_in(self, None).await
    }

    pub async fn accounts_relogin(&self, id: String) -> Result<String> {
        sign_in(self, Some(id)).await
    }
}
async fn sign_in(state: &Engine, id: Option<String>) -> Result<String> {
    let pending = oauth::Pending::default();
    {
        let mut active = state.login.lock().await;
        if active.is_some() {
            return Err(err("Вход уже выполняется"));
        }
        *active = Some(pending.clone());
    }
    let result = oauth::login(
        state.opener.as_ref(),
        state.events.as_ref(),
        &state.client,
        &pending,
    )
    .await;
    let mut active = state.login.lock().await;
    active.take();
    if pending.cancel.is_cancelled() {
        return Err(crate::error::Error::Cancelled);
    }
    let grant = result?;
    if let Some(id) = id {
        state.db.update_grant(&id, &grant, None)?;
    } else {
        state.db.save_login(&grant)?;
    }
    state.events.emit("accounts-changed", Value::Null);
    Ok(grant.email)
}
impl Engine {
    async fn pending_login(&self) -> Result<oauth::Pending> {
        self.login
            .lock()
            .await
            .clone()
            .ok_or_else(|| err("Вход завершён"))
    }

    pub async fn reopen_oauth(&self) -> Result<()> {
        self.pending_login().await?.open(self.opener.as_ref()).await
    }

    pub async fn copy_oauth_link(&self) -> Result<()> {
        self.pending_login().await?.copy().await
    }

    pub fn accounts_remove(&self, id: String) -> Result<()> {
        self.db
            .conn()?
            .execute("DELETE FROM accounts WHERE id=?", [id])?;
        self.events.emit("accounts-changed", Value::Null);
        Ok(())
    }

    pub fn accounts_move(&self, id: String, priority: usize) -> Result<()> {
        self.db.reorder(&id, priority)?;
        self.events.emit("accounts-changed", Value::Null);
        Ok(())
    }

    pub fn accounts_set_enabled(&self, id: String, enabled: bool) -> Result<()> {
        self.db.conn()?.execute(
            "UPDATE accounts SET enabled=? WHERE id=?",
            rusqlite::params![enabled, id],
        )?;
        self.events.emit("accounts-changed", Value::Null);
        Ok(())
    }

    pub async fn limits_refresh(&self, id: Option<String>) -> Result<()> {
        let accounts = self.db.accounts()?;
        let targets: Vec<Account> = match id {
            Some(id) => accounts.into_iter().filter(|a| a.id == id).collect(),
            None => accounts
                .into_iter()
                .filter(|a| a.enabled && a.status == "ok")
                .collect(),
        };
        if targets.is_empty() {
            return Err(err("Нет доступных аккаунтов для получения лимитов"));
        }
        let mut updated = 0;
        let mut last_error = String::new();
        for account in targets {
            match self.refresh_limits(&account.id).await {
                Ok(_) => updated += 1,
                Err(e) => last_error = e.to_string(),
            }
        }
        if updated == 0 {
            return Err(err(if last_error.is_empty() {
                "Не удалось получить лимиты аккаунтов".into()
            } else {
                last_error
            }));
        }
        self.events.emit("limits-changed", Value::Null);
        Ok(())
    }

    pub async fn cancel_oauth(&self) -> Result<()> {
        if let Some(c) = self.login.lock().await.as_ref() {
            c.cancel.cancel()
        }
        Ok(())
    }

    pub async fn models(&self, remote: bool) -> Result<Vec<catalog::Model>> {
        if !remote {
            return Ok(catalog::fallback());
        }
        let models = catalog::fetch(self).await.unwrap_or_else(catalog::fallback);
        *self.catalog.lock().await = models.clone();
        Ok(models)
    }

    pub async fn sessions_model(
        &self,
        session_id: String,
        model: String,
        effort: String,
    ) -> Result<()> {
        if !catalog::valid_id(&model) || !catalog::valid_effort(&effort) {
            return Err(err("Некорректная модель или мощность"));
        }
        self.db.conn()?.execute(
            "UPDATE sessions SET model=?,effort=? WHERE id=?",
            [&model, &effort, &session_id],
        )?;
        if session_id == crate::assistant::ID {
            self.assistant_changed();
        }
        Ok(())
    }
}

use serde_json::json;
use std::sync::Arc;

impl Engine {
    pub(crate) async fn approve(
        &self,
        e: &Events,
        root: &std::path::Path,
        name: &str,
        args: &serde_json::Value,
        stop: &CancellationToken,
        catalog: &crate::mcp::Catalog,
    ) -> bool {
        let Some(key) = catalog.grant_key(root, name, args) else {
            return false;
        };
        if self
            .grants
            .lock()
            .await
            .get(&e.session)
            .is_some_and(|set| set.contains(&key))
        {
            return true;
        }
        let request = db::id();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.approvals.lock().await.insert(request.clone(), tx);
        let mut payload = json!({"requestId":request,"root":root,"name":name,"args":args});
        if let Some(reference) = catalog.reference(name) {
            payload["mcp"] = reference;
        }
        self.waiting(e, Some(("waiting_approval", name))).await;
        e.emit("approval", payload);
        let result = tokio::select! { biased; _=stop.cancelled()=>Decision::Deny, answer=rx=>answer.unwrap_or(Decision::Deny) };
        self.approvals.lock().await.remove(&request);
        self.waiting(e, None).await;
        match result {
            Decision::Allow => true,
            Decision::Deny => false,
            Decision::Always => {
                let mut grants = self.grants.lock().await;
                if crate::mcp::is_tool(name) && !self.mcp.available(catalog, name) {
                    return false;
                }
                grants.entry(e.session.clone()).or_default().insert(key);
                true
            }
        }
    }
    // A cancelled run or dismissed question resolves with a plain tool result.
    pub(crate) async fn ask(
        &self,
        e: &Events,
        args: &Value,
        stop: &CancellationToken,
    ) -> crate::tools::Output {
        let questions = match crate::agent::question::parse(args) {
            Ok(questions) => questions,
            Err(error) => return crate::tools::Output::fail(format!("{error:#}")),
        };
        let request = db::id();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.questions.lock().await.insert(
            request.clone(),
            crate::agent::question::Pending {
                questions: questions.clone(),
                tx,
            },
        );
        self.waiting(
            e,
            Some((
                "waiting_question",
                questions[0]["question"].as_str().unwrap_or("Вопрос"),
            )),
        )
        .await;
        e.emit(
            "question",
            json!({"requestId": request, "questions": questions}),
        );
        let result = tokio::select! {
            biased;
            _ = stop.cancelled() => None,
            answer = rx => answer.ok().flatten(),
        };
        self.questions.lock().await.remove(&request);
        self.waiting(e, None).await;
        match result {
            Some(output) => crate::tools::Output {
                output,
                ..Default::default()
            },
            None => crate::tools::Output {
                output: "Пользователь не ответил на вопрос (вопрос отменён).".into(),
                ..Default::default()
            },
        }
    }
}
impl Engine {
    pub async fn approve_command(&self, request_id: String, decision: Decision) -> Result<()> {
        if let Some(tx) = self.approvals.lock().await.remove(&request_id) {
            let _ = tx.send(decision);
        }
        Ok(())
    }

    pub async fn answer_question(&self, request_id: String, answers: Option<Value>) -> Result<()> {
        crate::agent::question::answer(&self.questions, &request_id, answers).await
    }
}

use serde_json::Value;
impl Engine {
    pub fn workspace_add(&self, path: String) -> Result<Value> {
        self.add_workspace_path(std::path::Path::new(&path))
    }
    pub fn add_workspace_path(&self, path: &std::path::Path) -> Result<Value> {
        self.db.workspace(path)
    }

    pub fn workspace_list(&self) -> Result<Vec<Value>> {
        self.db.workspaces()
    }

    pub fn sessions_list(&self) -> Result<Vec<Value>> {
        self.db.sessions()
    }

    pub fn sessions_search(&self, query: String) -> Result<Vec<Value>> {
        self.db.search(&query)
    }

    pub fn sessions_create(&self, workspace_id: Option<String>) -> Result<String> {
        self.db.create(workspace_id.as_deref())
    }

    pub async fn sessions_access(&self, session_id: String, access: Access) -> Result<()> {
        crate::assistant::target(&session_id)?;
        let runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Остановите генерацию перед сменой доступа"));
        }
        let _lock = self.lock_session(&session_id)?;
        if access==Access::Full && self.db.conn()?.prepare("SELECT 1 FROM messages WHERE session_id=? AND status='queued' AND assistant_task_id IS NOT NULL")?.exists([&session_id])? {
            return Err(err("Перед включением полного доступа отправьте или удалите бриф ассистента из очереди"));
        }

        if self.db.conn()?.execute(
            "UPDATE sessions SET access=? WHERE id=?",
            [access.as_str(), &session_id],
        )? == 0
        {
            return Err(err("Чат не найден"));
        }
        self.grants.lock().await.remove(&session_id);
        Ok(())
    }

    pub async fn sessions_workspace(
        &self,
        session_id: String,
        workspace_id: Option<String>,
    ) -> Result<()> {
        crate::assistant::target(&session_id)?;
        let runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Остановите генерацию перед сменой папки"));
        }
        let workspace_id = match workspace_id {
            Some(id) => id,
            None => self.db.default_workspace_id()?,
        };
        let _lock = self.lock_session(&session_id)?;
        if self.db.conn()?.execute(
            "UPDATE sessions SET workspace_id=? WHERE id=?",
            rusqlite::params![workspace_id, session_id],
        )? == 0
        {
            return Err(err("Чат не найден"));
        }
        self.grants.lock().await.remove(&session_id);
        Ok(())
    }

    pub fn sessions_rename(&self, session_id: String, title: String) -> Result<()> {
        crate::assistant::target(&session_id)?;
        if title.trim().is_empty() {
            return Err(err("Введите название чата"));
        }
        self.db.conn()?.execute(
            "UPDATE sessions SET title=?,title_locked=1,title_ready=1 WHERE id=?",
            [title.trim(), &session_id],
        )?;
        Ok(())
    }

    pub async fn sessions_fork(
        &self,
        session_id: String,
        message_id: Option<String>,
    ) -> Result<String> {
        let runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Дождитесь окончания ответа или остановите генерацию"));
        }
        self.db
            .fork(&session_id, message_id.as_deref(), &self.attachments)
    }

    pub async fn sessions_delete(&self, session_id: String) -> Result<()> {
        crate::assistant::target(&session_id)?;
        let runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Сначала остановите генерацию"));
        }
        let _lock = self.lock_session(&session_id)?;
        self.browsers.close(&session_id).await;
        self.browsers.cleanup(&session_id);
        let files = self.db.files_for_session(&session_id)?;
        self.delete_chat(&session_id)?;
        for file in files {
            self.attachments.remove_file(&file);
        }
        // Unsent uploads of this chat are no longer reachable from any message.
        let pending: Vec<Attachment> = {
            let mut map = self.pending.lock().await;
            let ids: Vec<String> = map
                .iter()
                .filter(|(_, (owner, _))| owner == &session_id)
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter()
                .filter_map(|id| map.remove(id).map(|(_, a)| a))
                .collect()
        };
        for a in pending {
            self.attachments.remove_id(&a.id);
        }
        self.grants.lock().await.remove(&session_id);
        Ok(())
    }

    pub async fn sessions_messages(&self, session_id: String) -> Result<Vec<db::Message>> {
        self.db.messages(&session_id)
    }

    pub fn todos_list(&self, session_id: String) -> Result<Vec<Value>> {
        self.db.todos(&session_id)
    }

    pub fn context_get(&self, session_id: String) -> Result<Value> {
        self.db.context_state(&session_id)
    }

    pub fn commands_list(&self, session_id: String) -> Result<Vec<crate::agent::slash::Command>> {
        if session_id == crate::assistant::ID {
            return Ok(Vec::new());
        }
        let (root, _) = self.db.root(&session_id)?;
        Ok(crate::agent::slash::Command::load(&root))
    }

    pub fn commands_expand(
        &self,
        session_id: String,
        name: String,
        arguments: String,
    ) -> Result<String> {
        crate::assistant::target(&session_id)?;
        let (root, _) = self.db.root(&session_id)?;
        crate::agent::slash::expand_command(&root, &name, &arguments)
    }
}
// File paths for `@` autocomplete. The walk respects .gitignore and runs off
// the async runtime because a large workspace can take a while to list.
impl Engine {
    pub async fn workspace_files(&self, session_id: String) -> Result<Vec<String>> {
        if session_id == crate::assistant::ID {
            return Ok(Vec::new());
        }
        let (root, _) = self.db.root(&session_id)?;
        tokio::task::spawn_blocking(move || crate::agent::mentions::workspace_files(&root))
            .await
            .map_err(|_| err("Не удалось получить список файлов"))?
    }

    pub fn settings_get(&self) -> Result<db::Settings> {
        self.db.settings()
    }

    pub fn settings_set(&self, settings: db::Settings) -> Result<()> {
        self.db.save_settings(&settings)
    }

    pub async fn cancel_run(&self, run_id: String) -> Result<()> {
        if let Some(run) = self.runs.lock().await.get(&run_id) {
            run.token.cancel()
        }
        Ok(())
    }
}
pub(crate) struct ActiveRun {
    pub(crate) session: String,
    pub(crate) waiting: Option<Value>,
    pub(crate) token: CancellationToken,
    model: String,
    inbox: Option<tokio::sync::mpsc::UnboundedSender<String>>,
}
pub(crate) type Runs = std::collections::HashMap<String, ActiveRun>;
// Runs and their inboxes are process-local. Keep the same OS lock through
// queue promotion, so another client cannot start the same chat, complete our
// delegation, or change access underneath an in-flight message. Never remove
// a lock file: replacing it would let two processes lock different inodes.
impl Engine {
    pub(crate) fn lock_session(&self, session: &str) -> Result<Arc<std::fs::File>> {
        use sha2::{Digest, Sha256};
        let name = format!("{:x}.lock", Sha256::digest(session.as_bytes()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.turn_locks.join(name))?;
        file.try_lock()
            .map_err(|_| err("Чат занят в другом окне или CLI. Дождитесь окончания ответа"))?;
        Ok(Arc::new(file))
    }

    fn lock_if_idle(&self, runs: &Runs, session: &str) -> Result<Option<Arc<std::fs::File>>> {
        if runs.values().any(|run| run.session == session) {
            Ok(None)
        } else {
            self.lock_session(session).map(Some)
        }
    }
}

type RunOptions = crate::agent::runner::Options;
type Bounds = Vec<crate::agent::compact::Boundary>;

// Builds the model context from already sent messages. Callers hold the runs lock
// and push the new user message afterwards so it is never duplicated.
async fn prepare(
    state: &Engine,
    session_id: &str,
    model: &str,
    guard: Option<Arc<std::fs::File>>,
) -> Result<(std::path::PathBuf, bool, RunOptions, Vec<Value>, Bounds)> {
    let info = state
        .catalog
        .lock()
        .await
        .iter()
        .find(|m| m.id == model)
        .cloned()
        .unwrap_or_else(|| catalog::Model::fallback(model));
    let turn_lock = match guard {
        Some(lock) => lock,
        None => state.lock_session(session_id)?,
    };
    let (root, default_workspace) = state.db.root(session_id)?;
    let (effort, access): (String, String) = state.db.conn()?.query_row(
        "SELECT effort,access FROM sessions WHERE id=?",
        [session_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let options = RunOptions {
        turn_lock,
        wake: None,
        effort: info.effort(&effort),
        access: Access::from_db(&access),
        model: info,
    };
    let (input, bounds) = state.db.context(session_id, &state.attachments)?;
    Ok((root, default_workspace, options, input, bounds))
}

// Appends the new user message to the model input and tracks its stored seq so
// a later compaction can replace it with a summary.
pub(crate) fn push_user(
    state: &Engine,
    input: &mut Vec<Value>,
    bounds: &mut Bounds,
    parts: &[Value],
    seq: Option<i64>,
) {
    let start = input.len();
    input.push(types::user_input(parts, |id| {
        state.attachments.read_data_url(id).ok()
    }));
    bounds.push(crate::agent::compact::Boundary {
        start,
        seq,
        user: true,
    });
}

struct Started {
    run_id: String,
    message_id: String,
    model: String,
    events: Events,
    token: CancellationToken,
    inbox: tokio::sync::mpsc::UnboundedReceiver<String>,
    root: std::path::PathBuf,
    default_workspace: bool,
    options: RunOptions,
    input: Vec<Value>,
    bounds: Bounds,
}

struct Launch {
    session_id: String,
    message_id: String,
    model: String,
    root: std::path::PathBuf,
    default_workspace: bool,
    options: RunOptions,
    input: Vec<Value>,
    bounds: Bounds,
}

fn register(state: &Engine, runs: &mut Runs, turn: Launch) -> Started {
    let Launch {
        session_id,
        message_id,
        model,
        root,
        default_workspace,
        options,
        input,
        bounds,
    } = turn;
    let run_id = db::id();
    let token = CancellationToken::new();
    let (tx, inbox) = tokio::sync::mpsc::unbounded_channel();
    runs.insert(
        run_id.clone(),
        ActiveRun {
            session: session_id.clone(),
            waiting: None,
            token: token.clone(),
            model: model.clone(),
            inbox: options.wake.is_none().then_some(tx),
        },
    );
    Started {
        events: Events {
            sink: state.events.clone(),
            session: session_id,
            run: run_id.clone(),
            task: None,
        },
        run_id,
        message_id,
        model,
        token,
        inbox,
        root,
        default_workspace,
        options,
        input,
        bounds,
    }
}

fn launch(state: Arc<Engine>, started: Started) {
    let Started {
        run_id,
        message_id,
        model,
        events: e,
        token: stop,
        inbox,
        root,
        default_workspace,
        options,
        input,
        bounds,
    } = started;
    e.emit(
        "run_started",
        json!({"runId": run_id, "messageId": options.wake.is_none().then_some(message_id), "model": model}),
    );
    tokio::spawn(async move {
        let result = crate::agent::runner::run(
            &state,
            &e,
            &root,
            default_workspace,
            &options,
            input,
            bounds,
            &stop,
            inbox,
        )
        .await;
        // The agent browser lives for one turn only: close it and remove its
        // temporary profile and downloads before the turn is reported finished.
        state.browsers.close(&e.session).await;
        state.browsers.cleanup(&e.session);
        let payload = match &result {
            Ok(()) => json!({"runId": run_id, "status": "ok"}),
            Err(crate::error::Error::Cancelled) => {
                json!({"runId": run_id, "status": "cancelled"})
            }
            Err(err) => json!({"runId": run_id, "status": "error", "error": err.to_string()}),
        };
        if let Err(reason) = result.as_ref()
            && options.wake.is_none()
        {
            let _ = state.db.append(
                &e.session,
                "assistant",
                &[json!({"type":"error","text":reason.to_string()})],
                &model,
            );
        }
        let title_job = result
            .is_ok()
            .then(|| (e.session.clone(), options.model.clone()));
        // Remove the finished run and, after a successful turn, promote the
        // oldest queued message while still holding the runs lock. A stop or an
        // error leaves the queue untouched for manual send, edit or delete.
        let mut runs = state.runs.lock().await;
        runs.remove(&run_id);
        let proactive = options.wake.is_some();
        if let Some(batch) = &options.wake {
            if result.is_err() {
                let _ = batch.release(&state, matches!(result, Err(crate::Error::Cancelled)));
            }
            state.assistant_changed();
        }
        // Finish the current owner's task before the next message is accepted.
        // Unrelated queue entries must neither hold nor complete a delegation.
        state.task_status(
            &e.session,
            match &result {
                Ok(()) => "done",
                Err(crate::Error::Cancelled) => "cancelled",
                Err(_) => "error",
            },
        );
        let next = if (result.is_ok() || proactive) && !state.stop.is_cancelled() {
            promote_next(&state, &e.session, &mut runs, options.turn_lock.clone())
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        drop(options.turn_lock);
        drop(runs);
        e.emit("run_finished", payload);
        if let Some((session, model)) = title_job {
            let state = state.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = state.stop.cancelled() => (),
                    _ = crate::agent::title::generate(&state, &session, &model) => (),
                }
            });
        }
        if let Some(started) = next {
            launch(state, started)
        }
    });
}

async fn promote_next(
    state: &Engine,
    session_id: &str,
    runs: &mut Runs,
    turn_lock: Arc<std::fs::File>,
) -> Result<Option<Started>> {
    let queued = state.db.queued(session_id)?;
    let Some(item) = queued.into_iter().next() else {
        return Ok(None);
    };
    let model = item
        .model
        .filter(|m| catalog::valid_id(m))
        .ok_or_else(|| err("Модель сообщения недоступна"))?;
    let (root, default_workspace, options, mut input, mut bounds) =
        prepare(state, session_id, &model, Some(turn_lock)).await?;
    if !state.deliver_queued(session_id, &item.id, None)? {
        return Ok(None);
    }
    let seq = state.db.message_seq(&item.id)?;
    push_user(state, &mut input, &mut bounds, &item.parts, seq);
    Ok(Some(register(
        state,
        runs,
        Launch {
            session_id: session_id.to_owned(),
            message_id: item.id,
            model,
            root,
            default_workspace,
            options,
            input,
            bounds,
        },
    )))
}

fn image_part(a: &Attachment) -> Value {
    json!({
        "type": "image",
        "attachmentId": a.id,
        "name": a.name,
        "mediaType": a.media_type,
        "width": a.width,
        "height": a.height,
        "size": a.size,
    })
}

fn user_parts(text: &str, files: &[Attachment]) -> Vec<Value> {
    let mut parts = vec![];
    if !text.trim().is_empty() {
        parts.push(json!({"type":"text","text":text}));
    }
    parts.extend(files.iter().map(image_part));
    parts
}

impl Engine {
    pub async fn send_message(
        self: &Arc<Self>,
        session_id: String,
        message_id: String,
        text: String,
        model: String,
        attachments: Option<Vec<String>>,
    ) -> Result<Value> {
        self.send_message_inner(session_id, message_id, text, model, attachments, false)
            .await
    }

    pub(crate) async fn send_message_inner(
        self: &Arc<Self>,
        session_id: String,
        message_id: String,
        text: String,
        model: String,
        attachments: Option<Vec<String>>,
        delegated: bool,
    ) -> Result<Value> {
        use crate::assistant::{Delegation, ID};
        let ids = attachments.unwrap_or_default();
        if !catalog::valid_id(&model) || (text.trim().is_empty() && ids.is_empty()) {
            return Err(err(
                "Выберите модель и введите сообщение или прикрепите изображение",
            ));
        }
        let (root, _) = self.db.root(&session_id)?;
        // Mentioned files are read once when the message is sent and stored as
        // `file` parts, so queued messages keep the same snapshot of their context.
        let mentioned = if session_id == ID || delegated {
            Vec::new()
        } else {
            crate::agent::mentions::file_parts(&root, &text)
        };
        let mut runs = self.runs.lock().await;
        let active_run = runs.iter().find(|(_, r)| r.session == session_id);
        let active = active_run.map(|(_, r)| r);
        let lock = self.lock_if_idle(&runs, &session_id)?;
        let busy = active.is_some() || !self.db.queued(&session_id)?.is_empty();
        let files = self.take_pending(&session_id, &ids).await?;
        let mut parts = user_parts(&text, &files);
        parts.extend(mentioned);
        let store = |delivery: &str| {
            let task = self.db.store_message(
                &message_id,
                &session_id,
                "user",
                &parts,
                &model,
                delivery,
                |db| {
                    delegated
                        .then_some(Delegation {
                            brief: &text,
                            queued: delivery == "queued",
                        })
                        .map(|brief| brief.store(db, &session_id, &message_id))
                        .transpose()
                },
            )?;
            let mut receipt = json!({"messageId":message_id,"status":delivery});
            if let Some(task) = task {
                receipt["taskId"] = json!(task);
                receipt["runId"] = json!(active_run.map(|(id, _)| id));
                self.assistant_changed();
            }
            Ok::<_, crate::Error>(receipt)
        };
        if busy {
            let mut receipt = match store("queued") {
                Ok(receipt) => receipt,
                Err(e) => {
                    self.restore_pending(&session_id, files).await;
                    return Err(e);
                }
            };
            // SQLite owns the message until the running agent accepts it. If the
            // worker has exited, normal end-of-run promotion still handles it.
            if let Some(run) = active
                && run.model == model
                && !run.token.is_cancelled()
                && let Some(tx) = &run.inbox
                && tx.send(message_id.clone()).is_ok()
            {
                receipt["status"] = json!("forwarded");
            }
            return Ok(receipt);
        }
        let (root, default_workspace, options, mut input, mut bounds) =
            match prepare(self, &session_id, &model, lock).await {
                Ok(prepared) => prepared,
                Err(e) => {
                    self.restore_pending(&session_id, files).await;
                    return Err(e);
                }
            };
        let start = input.len();
        input.push(types::user_input(&parts, |id| {
            self.attachments.read_data_url(id).ok()
        }));
        let mut receipt = match store("sent") {
            Ok(receipt) => receipt,
            Err(e) => {
                self.restore_pending(&session_id, files).await;
                return Err(e);
            }
        };
        let seq = self.db.message_seq(&message_id)?;
        bounds.push(crate::agent::compact::Boundary {
            start,
            seq,
            user: true,
        });
        let started = register(
            self,
            &mut runs,
            Launch {
                session_id,
                message_id: message_id.clone(),
                model,
                root,
                default_workspace,
                options,
                input,
                bounds,
            },
        );
        let run_id = started.run_id.clone();
        drop(runs);
        launch(self.clone(), started);
        receipt["runId"] = json!(run_id);
        Ok(receipt)
    }
}

impl Engine {
    pub(crate) async fn wake_assistant(self: &Arc<Self>) -> Result<()> {
        use crate::assistant::ID;
        let mut runs = self.runs.lock().await;
        if self.stop.is_cancelled()
            || runs.values().any(|r| r.session == ID)
            || !self.db.queued(ID)?.is_empty()
        {
            return Ok(());
        }
        let model = self.assistant_session()?["model"]
            .as_str()
            .filter(|m| catalog::valid_id(m))
            .ok_or_else(|| err("Модель ассистента недоступна"))?
            .to_owned();
        let (root, default_workspace, mut options, input, bounds) =
            prepare(self, ID, &model, None).await?;
        let Some(batch) = self.claim_updates()? else {
            return Ok(());
        };
        options.wake = Some(batch);
        let started = register(
            self,
            &mut runs,
            Launch {
                session_id: ID.into(),
                message_id: String::new(),
                model,
                root,
                default_workspace,
                options,
                input,
                bounds,
            },
        );
        drop(runs);
        launch(self.clone(), started);
        Ok(())
    }
}

// Manual `/compact`: summarizes the old part of the chat with the current model
// without generating a chat reply. The turn is registered in `runs` so new
// messages are queued and a second compaction cannot start concurrently.
impl Engine {
    pub async fn compact_session(&self, session_id: String, model: String) -> Result<Value> {
        if !catalog::valid_id(&model) {
            return Err(err("Выберите модель и введите сообщение"));
        }
        let mut runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Дождитесь окончания ответа или остановите генерацию"));
        }
        let (root, default_workspace, options, mut input, mut bounds) =
            prepare(self, &session_id, &model, None).await?;
        let developer = if session_id == crate::assistant::ID {
            self.assistant_prompt()?
        } else {
            crate::agent::runner::developer_prompt(&root, default_workspace, &options)
        };
        let run_id = db::id();
        let token = CancellationToken::new();
        runs.insert(
            run_id.clone(),
            ActiveRun {
                session: session_id.clone(),
                waiting: None,
                token: token.clone(),
                model,
                inbox: None,
            },
        );
        drop(runs);
        let events = Events {
            sink: self.events.clone(),
            session: session_id.clone(),
            run: run_id.clone(),
            task: None,
        };
        input.insert(0, types::message("developer", &developer));
        for bound in &mut bounds {
            bound.start += 1;
        }
        let limit = options.model.context_window.max(1);
        let mut compacted = self.db.compacted(&session_id);
        let outcome = crate::agent::runner::compact_now(
            self,
            &events,
            &options,
            &token,
            &mut input,
            &mut bounds,
            limit,
            false,
            &mut compacted,
        )
        .await;
        self.runs.lock().await.remove(&run_id);
        match outcome? {
            crate::agent::runner::CompactOutcome::Compacted(tokens) => {
                Ok(json!({"status": "compacted", "tokens": tokens}))
            }
            crate::agent::runner::CompactOutcome::Skipped => {
                Err(err("Недостаточно истории для сжатия контекста"))
            }
            crate::agent::runner::CompactOutcome::Failed(reason) => Err(err(reason)),
        }
    }

    pub fn undo_info(&self, session_id: String) -> Result<crate::undo::UndoInfo> {
        crate::undo::info(&self.db, &session_id)
    }
}

// Reverts files changed by the latest assistant turn. The runs lock keeps a
// new turn from starting between the snapshot check and the restore.
impl Engine {
    pub async fn undo_turn(
        &self,
        session_id: String,
        run_id: Option<String>,
    ) -> Result<crate::undo::UndoResult> {
        let runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Дождитесь окончания ответа или остановите генерацию"));
        }
        crate::undo::apply(&self.db, &session_id, run_id.as_deref())
    }

    pub async fn queue_send(
        self: &Arc<Self>,
        session_id: String,
        message_id: String,
    ) -> Result<Value> {
        let mut runs = self.runs.lock().await;
        if runs.values().any(|run| run.session == session_id) {
            return Err(err("Дождитесь окончания текущего ответа"));
        }
        let lock = self.lock_session(&session_id)?;
        let queued = self.db.queued(&session_id)?;
        let Some(item) = queued.into_iter().find(|q| q.id == message_id) else {
            return Err(err("Сообщение уже отправлено или удалено"));
        };
        let model = item
            .model
            .filter(|m| catalog::valid_id(m))
            .ok_or_else(|| err("Модель сообщения недоступна"))?;
        let (root, default_workspace, options, mut input, mut bounds) =
            prepare(self, &session_id, &model, Some(lock)).await?;
        if !self.deliver_queued(&session_id, &message_id, None)? {
            return Err(err("Сообщение уже отправлено или удалено"));
        }
        let seq = self.db.message_seq(&message_id)?;
        push_user(self, &mut input, &mut bounds, &item.parts, seq);
        let started = register(
            self,
            &mut runs,
            Launch {
                session_id,
                message_id: message_id.clone(),
                model,
                root,
                default_workspace,
                options,
                input,
                bounds,
            },
        );
        let run_id = started.run_id.clone();
        drop(runs);
        launch(self.clone(), started);
        Ok(json!({"messageId": message_id, "status": "sent", "runId": run_id}))
    }

    pub async fn queue_delete(&self, session_id: String, message_id: String) -> Result<()> {
        let runs = self.runs.lock().await;
        let _lock = self.lock_if_idle(&runs, &session_id)?;
        let files = self.db.files_for_message(&message_id)?;
        let delegated = self.has_active_task(&session_id)?;
        if !self.db.delete_queued(&session_id, &message_id)? {
            return Err(err("Сообщение уже отправлено или удалено"));
        }
        for file in files {
            self.attachments.remove_file(&file);
        }
        if delegated {
            self.assistant_changed();
        }
        Ok(())
    }

    pub async fn queue_edit(
        &self,
        session_id: String,
        message_id: String,
        text: String,
    ) -> Result<()> {
        let runs = self.runs.lock().await;
        let _lock = self.lock_if_idle(&runs, &session_id)?;
        if text.trim().is_empty() {
            return Err(err("Введите сообщение"));
        }
        if !self.db.edit_queued(&session_id, &message_id, text.trim())? {
            return Err(err("Сообщение уже отправлено или удалено"));
        }
        if self.has_active_task(&session_id)? {
            self.assistant_changed();
        }
        Ok(())
    }
}

impl Engine {
    async fn take_pending(&self, session_id: &str, ids: &[String]) -> Result<Vec<Attachment>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        if ids.len() > attachments::MAX_PER_MESSAGE {
            return Err(err(
                "К одному сообщению можно прикрепить не больше 8 изображений",
            ));
        }
        let mut pending = self.pending.lock().await;
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            if !seen.insert(id.as_str()) {
                return Err(err("Вложение уже добавлено"));
            }
            let Some(entry) = pending.get(id) else {
                return Err(err("Вложение не найдено. Прикрепите изображение заново"));
            };
            if entry.0 != session_id {
                return Err(err("Вложение относится к другому чату"));
            }
            if !self.attachments.exists(&entry.1.id, &entry.1.media_type) {
                return Err(err(
                    "Файл вложения не найден. Прикрепите изображение заново",
                ));
            }
        }
        Ok(ids
            .iter()
            .filter_map(|id| pending.remove(id).map(|(_, a)| a))
            .collect())
    }

    async fn restore_pending(&self, session_id: &str, files: Vec<Attachment>) {
        if files.is_empty() {
            return;
        }
        let mut pending = self.pending.lock().await;
        for a in files {
            pending.insert(a.id.clone(), (session_id.to_owned(), a));
        }
    }

    async fn import_attachment(
        &self,
        session_id: &str,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<Attachment> {
        let full = || err("К одному сообщению можно прикрепить не больше 8 изображений");
        {
            let pending = self.pending.lock().await;
            if pending
                .values()
                .filter(|(owner, _)| owner == session_id)
                .count()
                >= attachments::MAX_PER_MESSAGE
            {
                return Err(full());
            }
        }
        let store: Store = self.attachments.clone();
        let name = name.to_owned();
        let added = tokio::task::spawn_blocking(move || store.add(&name, &bytes))
            .await
            .map_err(|_| err("Не удалось обработать изображение"))?
            .map_err(|e| err(format!("{e:#}")))?;
        let mut pending = self.pending.lock().await;
        let exists = self.db.conn().and_then(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)",
                [session_id],
                |row| row.get::<_, bool>(0),
            )?)
        });
        if !matches!(exists, Ok(true)) {
            self.attachments.remove_id(&added.id);
            return Err(exists.err().unwrap_or_else(|| err("Чат уже удалён")));
        }
        if pending
            .values()
            .filter(|(owner, _)| owner == session_id)
            .count()
            >= attachments::MAX_PER_MESSAGE
        {
            drop(pending);
            self.attachments.remove_id(&added.id);
            return Err(full());
        }
        pending.insert(added.id.clone(), (session_id.to_owned(), added.clone()));
        Ok(added)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub added: Vec<Attachment>,
    pub errors: Vec<String>,
}

fn read_source(path: &str) -> std::result::Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|_| "Не удалось открыть файл".to_owned())?;
    if !meta.is_file() {
        return Err("Это не файл".into());
    }
    if meta.len() > attachments::MAX_SOURCE_BYTES {
        return Err("Файл больше 20 МБ".into());
    }
    std::fs::read(path).map_err(|_| "Не удалось прочитать файл".to_owned())
}

impl Engine {
    pub async fn attachments_add_files(
        &self,
        session_id: String,
        paths: Vec<String>,
    ) -> Result<ImportResult> {
        let mut result = ImportResult {
            added: vec![],
            errors: vec![],
        };
        for path in paths {
            let name = attachments::name_from_path(&path);
            let source_path = path.clone();
            let read = tokio::task::spawn_blocking(move || read_source(&source_path))
                .await
                .map_err(|_| err("Не удалось прочитать файл"))?;
            let bytes = match read {
                Ok(bytes) => bytes,
                Err(reason) => {
                    result.errors.push(format!("{name}: {reason}"));
                    continue;
                }
            };
            match self.import_attachment(&session_id, &name, bytes).await {
                Ok(added) => result.added.push(added),
                Err(e) => result.errors.push(format!("{name}: {e}")),
            }
        }
        Ok(result)
    }

    pub async fn attachments_add_bytes(
        &self,
        session_id: String,
        name: String,
        data_base64: String,
    ) -> Result<Attachment> {
        let raw = data_base64
            .split_once(',')
            .map(|(_, body)| body)
            .unwrap_or(&data_base64);
        if raw.len() > 30 * 1024 * 1024 {
            return Err(err("Файл больше 20 МБ"));
        }
        let bytes = STANDARD
            .decode(raw)
            .map_err(|_| err("Некорректные данные изображения"))?;
        self.import_attachment(&session_id, &attachments::clean_name(&name), bytes)
            .await
    }

    pub async fn attachments_remove(&self, id: String) -> Result<()> {
        let removed = self.pending.lock().await.remove(&id);
        if removed.is_some() {
            let store = self.attachments.clone();
            let key = id.clone();
            let _ = tokio::task::spawn_blocking(move || store.remove_id(&key)).await;
        }
        Ok(())
    }

    pub async fn attachment_data(&self, id: String) -> Result<String> {
        let store = self.attachments.clone();
        tokio::task::spawn_blocking(move || store.read_data_url(&id))
            .await
            .map_err(|_| err("Не удалось прочитать вложение"))?
            .map_err(|e| err(format!("{e:#}")))
    }
}
