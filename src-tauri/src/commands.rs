use crate::{
    Backend,
    auth::oauth,
    db::{self, Account},
    error::{Result, err},
    events::Events,
    llm::{catalog, types},
    tools::access::{Access, Decision},
};
use tauri::{AppHandle, Emitter, State};
use tokio_util::sync::CancellationToken;

#[tauri::command]
pub fn accounts_list(state: State<Backend>) -> Result<Vec<Account>> {
    state.db.accounts()
}

#[tauri::command]
pub async fn accounts_add_oauth(app: AppHandle, state: State<'_, Backend>) -> Result<String> {
    sign_in(app, &state, None).await
}
#[tauri::command]
pub async fn accounts_relogin(
    app: AppHandle,
    state: State<'_, Backend>,
    id: String,
) -> Result<String> {
    sign_in(app, &state, Some(id)).await
}
async fn sign_in(app: AppHandle, state: &Backend, id: Option<String>) -> Result<String> {
    let pending = oauth::Pending::default();
    {
        let mut active = state.login.lock().await;
        if active.is_some() {
            return Err(err("Вход уже выполняется"));
        }
        *active = Some(pending.clone());
    }
    let result = oauth::login(&app, &state.client, &pending).await;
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
    let _ = app.emit("accounts-changed", ());
    Ok(grant.email)
}
#[tauri::command]
pub async fn reopen_oauth(app: AppHandle, state: State<'_, Backend>) -> Result<()> {
    let pending = state
        .login
        .lock()
        .await
        .clone()
        .ok_or_else(|| err("Вход завершён"))?;
    pending.open(&app).await
}
#[tauri::command]
pub fn accounts_remove(app: AppHandle, state: State<Backend>, id: String) -> Result<()> {
    state
        .db
        .conn()?
        .execute("DELETE FROM accounts WHERE id=?", [id])?;
    let _ = app.emit("accounts-changed", ());
    Ok(())
}
#[tauri::command]
pub fn accounts_move(
    app: AppHandle,
    state: State<Backend>,
    id: String,
    priority: usize,
) -> Result<()> {
    state.db.reorder(&id, priority)?;
    let _ = app.emit("accounts-changed", ());
    Ok(())
}
#[tauri::command]
pub fn accounts_set_enabled(
    app: AppHandle,
    state: State<Backend>,
    id: String,
    enabled: bool,
) -> Result<()> {
    state.db.conn()?.execute(
        "UPDATE accounts SET enabled=? WHERE id=?",
        rusqlite::params![enabled, id],
    )?;
    let _ = app.emit("accounts-changed", ());
    Ok(())
}
#[tauri::command]
pub async fn cancel_oauth(state: State<'_, Backend>) -> Result<()> {
    if let Some(c) = state.login.lock().await.as_ref() {
        c.cancel.cancel()
    }
    Ok(())
}

#[tauri::command]
pub async fn models(state: State<'_, Backend>, remote: bool) -> Result<Vec<catalog::Model>> {
    if !remote {
        return Ok(catalog::fallback());
    }
    let models = catalog::fetch(&state)
        .await
        .unwrap_or_else(catalog::fallback);
    *state.catalog.lock().await = models.clone();
    Ok(models)
}

#[tauri::command]
pub async fn sessions_model(
    state: State<'_, Backend>,
    session_id: String,
    model: String,
    effort: String,
) -> Result<()> {
    if !catalog::valid_id(&model) || !catalog::valid_effort(&effort) {
        return Err(err("Некорректная модель или мощность"));
    }
    state.db.conn()?.execute(
        "UPDATE sessions SET model=?,effort=? WHERE id=?",
        [model, effort, session_id],
    )?;
    Ok(())
}

use serde_json::json;
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub fn open_link(app: AppHandle, url: String) -> Result<()> {
    let link = reqwest::Url::parse(&url).map_err(|_| err("Некорректная ссылка"))?;
    if link.scheme() != "https"
        || link.host_str().is_none()
        || !link.username().is_empty()
        || link.password().is_some()
    {
        return Err(err("Можно открывать только ссылки HTTPS без данных входа"));
    }
    app.opener()
        .open_url(link.as_str(), None::<&str>)
        .map_err(|_| err("Не удалось открыть ссылку в браузере"))
}

impl Backend {
    pub(crate) async fn approve(
        &self,
        e: &Events,
        root: &std::path::Path,
        name: &str,
        args: &serde_json::Value,
        stop: &CancellationToken,
    ) -> bool {
        use sha2::{Digest, Sha256};
        let key: [u8; 32] = Sha256::digest(json!([root, name, args]).to_string()).into();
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
        e.emit(
            "approval",
            json!({"requestId":request,"root":root,"name":name,"args":args}),
        );
        let result = tokio::select! { biased; _=stop.cancelled()=>Decision::Deny, answer=rx=>answer.unwrap_or(Decision::Deny) };
        self.approvals.lock().await.remove(&request);
        match result {
            Decision::Allow => true,
            Decision::Deny => false,
            Decision::Always => {
                self.grants
                    .lock()
                    .await
                    .entry(e.session.clone())
                    .or_default()
                    .insert(key);
                true
            }
        }
    }
}
#[tauri::command]
pub async fn approve_command(
    state: State<'_, Backend>,
    request_id: String,
    decision: Decision,
) -> Result<()> {
    if let Some(tx) = state.approvals.lock().await.remove(&request_id) {
        let _ = tx.send(decision);
    }
    Ok(())
}

#[tauri::command]
pub async fn workspace_pick(
    app: AppHandle,
    state: State<'_, Backend>,
) -> Result<Option<serde_json::Value>> {
    let Some(folder) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let root = dunce::canonicalize(folder.into_path().map_err(|_| err("Некорректный путь"))?)?;
    Ok(Some(state.db.workspace(&root)?))
}

use serde_json::Value;
#[tauri::command]
pub fn workspace_add(state: State<Backend>, path: String) -> Result<Value> {
    state.db.workspace(std::path::Path::new(&path))
}
#[tauri::command]
pub fn workspace_list(state: State<Backend>) -> Result<Vec<Value>> {
    state.db.workspaces()
}
#[tauri::command]
pub fn sessions_list(state: State<Backend>) -> Result<Vec<Value>> {
    state.db.sessions()
}
#[tauri::command]
pub fn sessions_create(state: State<Backend>, workspace_id: Option<String>) -> Result<String> {
    state.db.create(workspace_id.as_deref())
}
#[tauri::command]
pub async fn sessions_access(
    state: State<'_, Backend>,
    session_id: String,
    access: Access,
) -> Result<()> {
    let runs = state.runs.lock().await;
    if runs.values().any(|(id, _)| id == &session_id) {
        return Err(err("Остановите генерацию перед сменой доступа"));
    }
    if state.db.conn()?.execute(
        "UPDATE sessions SET access=? WHERE id=?",
        [access.as_str(), &session_id],
    )? == 0
    {
        return Err(err("Чат не найден"));
    }
    state.grants.lock().await.remove(&session_id);
    Ok(())
}
#[tauri::command]
pub async fn sessions_workspace(
    state: State<'_, Backend>,
    session_id: String,
    workspace_id: Option<String>,
) -> Result<()> {
    let runs = state.runs.lock().await;
    if runs.values().any(|(s, _)| s == &session_id) {
        return Err(err("Остановите генерацию перед сменой папки"));
    }
    let workspace_id = match workspace_id {
        Some(id) => id,
        None => state.db.default_workspace_id()?,
    };
    if state.db.conn()?.execute(
        "UPDATE sessions SET workspace_id=? WHERE id=?",
        rusqlite::params![workspace_id, session_id],
    )? == 0
    {
        return Err(err("Чат не найден"));
    }
    state.grants.lock().await.remove(&session_id);
    Ok(())
}
#[tauri::command]
pub fn sessions_rename(state: State<Backend>, session_id: String, title: String) -> Result<()> {
    if title.trim().is_empty() {
        return Err(err("Введите название чата"));
    }
    state.db.conn()?.execute(
        "UPDATE sessions SET title=? WHERE id=?",
        [title.trim(), &session_id],
    )?;
    Ok(())
}
#[tauri::command]
pub async fn sessions_delete(state: State<'_, Backend>, session_id: String) -> Result<()> {
    let runs = state.runs.lock().await;
    if runs.values().any(|(s, _)| s == &session_id) {
        return Err(err("Сначала остановите генерацию"));
    }
    state
        .db
        .conn()?
        .execute("DELETE FROM sessions WHERE id=?", [&session_id])?;
    state.grants.lock().await.remove(&session_id);
    Ok(())
}
#[tauri::command]
pub async fn sessions_messages(
    state: State<'_, Backend>,
    session_id: String,
) -> Result<Vec<db::Message>> {
    state.db.messages(&session_id)
}
#[tauri::command]
pub fn settings_get(state: State<Backend>) -> Result<db::Settings> {
    state.db.settings()
}
#[tauri::command]
pub fn settings_set(state: State<Backend>, settings: db::Settings) -> Result<()> {
    state.db.save_settings(&settings)
}

#[tauri::command]
pub async fn cancel_run(state: State<'_, Backend>, run_id: String) -> Result<()> {
    if let Some((_, token)) = state.runs.lock().await.get(&run_id) {
        token.cancel()
    }
    Ok(())
}
#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    state: State<'_, Backend>,
    session_id: String,
    text: String,
    model: String,
) -> Result<String> {
    if !catalog::valid_id(&model) || text.trim().is_empty() {
        return Err(err("Выберите модель и введите сообщение"));
    }
    let info = state
        .catalog
        .lock()
        .await
        .iter()
        .find(|m| m.id == model)
        .cloned()
        .unwrap_or_else(|| catalog::Model::fallback(&model));
    let mut runs = state.runs.lock().await;
    if runs.values().any(|(id, _)| id == &session_id) {
        return Err(err("В этом чате уже выполняется задача"));
    }
    let (root, default_workspace) = state.db.root(&session_id)?;
    let (effort, access): (String, String) = state.db.conn()?.query_row(
        "SELECT effort,access FROM sessions WHERE id=?",
        [&session_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let turn = crate::agent::runner::Options {
        effort: info.effort(&effort),
        access: Access::from_db(&access),
        model: info,
    };
    let mut input = state.db.input(&session_id)?;
    state.db.append(
        &session_id,
        "user",
        &[json!({"type":"text","text":text})],
        &model,
    )?;
    input.push(types::message("user", &text));
    let stop = CancellationToken::new();
    let run = db::id();
    runs.insert(run.clone(), (session_id.clone(), stop.clone()));
    let e = Events {
        app,
        session: session_id,
        run: run.clone(),
    };
    e.emit("run_started", json!({}));
    tauri::async_runtime::spawn(async move {
        let state = e.app.state::<Backend>();
        let result =
            crate::agent::runner::run(&state, &e, &root, default_workspace, &turn, input, &stop)
                .await;
        let payload = match &result {
            Ok(()) => json!({"status":"ok"}),
            Err(crate::error::Error::Cancelled) => json!({"status":"cancelled"}),
            Err(err) => json!({"status":"error","error":err.to_string()}),
        };
        if let Err(reason) = result.as_ref() {
            let _ = state.db.append(
                &e.session,
                "assistant",
                &[json!({"type":"error","text":reason.to_string()})],
                &model,
            );
        }
        state.runs.lock().await.remove(&e.run);
        e.emit("run_finished", payload);
    });
    Ok(run)
}
