use burmalda_core::{
    Access, Account, Attachment, Command, Decision, Engine, GitDiff, GitStatus, ImportResult,
    McpImportResult, Message, Model, Result, ServerInput, ServerView, Settings, UndoInfo,
    UndoResult, err,
};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub fn accounts_list(state: State<'_, Arc<Engine>>) -> Result<Vec<Account>> {
    state.accounts_list()
}

#[tauri::command]
pub async fn accounts_add_oauth(state: State<'_, Arc<Engine>>) -> Result<String> {
    state.accounts_add_oauth().await
}

#[tauri::command]
pub async fn accounts_relogin(state: State<'_, Arc<Engine>>, id: String) -> Result<String> {
    state.accounts_relogin(id).await
}

#[tauri::command]
pub async fn reopen_oauth(state: State<'_, Arc<Engine>>) -> Result<()> {
    state.reopen_oauth().await
}

#[tauri::command]
pub async fn copy_oauth_link(state: State<'_, Arc<Engine>>) -> Result<()> {
    state.copy_oauth_link().await
}

#[tauri::command]
pub fn accounts_remove(state: State<'_, Arc<Engine>>, id: String) -> Result<()> {
    state.accounts_remove(id)
}

#[tauri::command]
pub fn accounts_move(state: State<'_, Arc<Engine>>, id: String, priority: usize) -> Result<()> {
    state.accounts_move(id, priority)
}

#[tauri::command]
pub fn accounts_set_enabled(
    state: State<'_, Arc<Engine>>,
    id: String,
    enabled: bool,
) -> Result<()> {
    state.accounts_set_enabled(id, enabled)
}

#[tauri::command]
pub async fn limits_refresh(state: State<'_, Arc<Engine>>, id: Option<String>) -> Result<()> {
    state.limits_refresh(id).await
}

#[tauri::command]
pub async fn cancel_oauth(state: State<'_, Arc<Engine>>) -> Result<()> {
    state.cancel_oauth().await
}

#[tauri::command]
pub async fn models(state: State<'_, Arc<Engine>>, remote: bool) -> Result<Vec<Model>> {
    state.models(remote).await
}

#[tauri::command]
pub async fn sessions_model(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    model: String,
    effort: String,
) -> Result<()> {
    state.sessions_model(session_id, model, effort).await
}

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

#[tauri::command]
pub async fn approve_command(
    state: State<'_, Arc<Engine>>,
    request_id: String,
    decision: Decision,
) -> Result<()> {
    state.approve_command(request_id, decision).await
}

#[tauri::command]
pub async fn answer_question(
    state: State<'_, Arc<Engine>>,
    request_id: String,
    answers: Option<Value>,
) -> Result<()> {
    state.answer_question(request_id, answers).await
}

#[tauri::command]
pub async fn workspace_pick(
    app: AppHandle,
    state: State<'_, Arc<Engine>>,
) -> Result<Option<serde_json::Value>> {
    let Some(folder) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let root = dunce::canonicalize(folder.into_path().map_err(|_| err("Некорректный путь"))?)?;
    Ok(Some(state.add_workspace_path(&root)?))
}

#[tauri::command]
pub fn workspace_add(state: State<'_, Arc<Engine>>, path: String) -> Result<Value> {
    state.workspace_add(path)
}

#[tauri::command]
pub fn workspace_list(state: State<'_, Arc<Engine>>) -> Result<Vec<Value>> {
    state.workspace_list()
}

#[tauri::command]
pub fn sessions_list(state: State<'_, Arc<Engine>>) -> Result<Vec<Value>> {
    state.sessions_list()
}

#[tauri::command]
pub fn sessions_search(state: State<'_, Arc<Engine>>, query: String) -> Result<Vec<Value>> {
    state.sessions_search(query)
}

#[tauri::command]
pub fn sessions_create(
    state: State<'_, Arc<Engine>>,
    workspace_id: Option<String>,
) -> Result<String> {
    state.sessions_create(workspace_id)
}

#[tauri::command]
pub async fn sessions_access(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    access: Access,
) -> Result<()> {
    state.sessions_access(session_id, access).await
}

#[tauri::command]
pub async fn sessions_workspace(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    workspace_id: Option<String>,
) -> Result<()> {
    state.sessions_workspace(session_id, workspace_id).await
}

#[tauri::command]
pub fn sessions_rename(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    title: String,
) -> Result<()> {
    state.sessions_rename(session_id, title)
}

#[tauri::command]
pub async fn sessions_fork(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    message_id: Option<String>,
) -> Result<String> {
    state.sessions_fork(session_id, message_id).await
}

#[tauri::command]
pub async fn sessions_delete(state: State<'_, Arc<Engine>>, session_id: String) -> Result<()> {
    state.sessions_delete(session_id).await
}

#[tauri::command]
pub async fn sessions_messages(
    state: State<'_, Arc<Engine>>,
    session_id: String,
) -> Result<Vec<Message>> {
    state.sessions_messages(session_id).await
}

#[tauri::command]
pub fn assistant_info(state: State<'_, Arc<Engine>>) -> Result<Value> {
    state.assistant_info()
}

#[tauri::command]
pub fn assistant_session(state: State<'_, Arc<Engine>>) -> Result<Value> {
    state.assistant_session()
}

#[tauri::command]
pub fn assistant_notes(state: State<'_, Arc<Engine>>) -> Result<Vec<Value>> {
    state.assistant_notes()
}

#[tauri::command]
pub fn assistant_note_save(
    state: State<'_, Arc<Engine>>,
    id: Option<String>,
    kind: String,
    text: String,
) -> Result<Value> {
    state.assistant_note_save(id, kind, text)
}

#[tauri::command]
pub fn assistant_note_delete(state: State<'_, Arc<Engine>>, id: String) -> Result<()> {
    state.assistant_note_delete(id)
}

#[tauri::command]
pub fn assistant_settings_get(state: State<'_, Arc<Engine>>) -> Result<Value> {
    state.assistant_settings_get()
}

#[tauri::command]
pub fn assistant_settings_set(
    state: State<'_, Arc<Engine>>,
    proactive_updates: bool,
) -> Result<()> {
    state.assistant_settings_set(proactive_updates)
}

#[tauri::command]
pub fn assistant_tasks(state: State<'_, Arc<Engine>>) -> Result<Vec<Value>> {
    state.assistant_tasks()
}

#[tauri::command]
pub fn assistant_activity(
    state: State<'_, Arc<Engine>>,
    task_id: Option<String>,
) -> Result<Vec<Value>> {
    state.assistant_activity(task_id)
}

#[tauri::command]
pub fn assistant_mark_read(state: State<'_, Arc<Engine>>) -> Result<()> {
    state.assistant_mark_read()
}

#[tauri::command]
pub async fn assistant_cancel_task(
    state: State<'_, Arc<Engine>>,
    task_id: String,
) -> Result<Value> {
    state.assistant_cancel_task(task_id).await
}

#[tauri::command]
pub fn todos_list(state: State<'_, Arc<Engine>>, session_id: String) -> Result<Vec<Value>> {
    state.todos_list(session_id)
}

#[tauri::command]
pub fn context_get(state: State<'_, Arc<Engine>>, session_id: String) -> Result<Value> {
    state.context_get(session_id)
}

#[tauri::command]
pub fn commands_list(state: State<'_, Arc<Engine>>, session_id: String) -> Result<Vec<Command>> {
    state.commands_list(session_id)
}

#[tauri::command]
pub fn commands_expand(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    name: String,
    arguments: String,
) -> Result<String> {
    state.commands_expand(session_id, name, arguments)
}

#[tauri::command]
pub async fn workspace_files(
    state: State<'_, Arc<Engine>>,
    session_id: String,
) -> Result<Vec<String>> {
    state.workspace_files(session_id).await
}

#[tauri::command]
pub fn settings_get(state: State<'_, Arc<Engine>>) -> Result<Settings> {
    state.settings_get()
}

#[tauri::command]
pub fn settings_set(state: State<'_, Arc<Engine>>, settings: Settings) -> Result<()> {
    state.settings_set(settings)
}

#[tauri::command]
pub async fn cancel_run(state: State<'_, Arc<Engine>>, run_id: String) -> Result<()> {
    state.cancel_run(run_id).await
}

#[tauri::command]
pub async fn send_message(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    message_id: String,
    text: String,
    model: String,
    attachments: Option<Vec<String>>,
) -> Result<Value> {
    state
        .send_message(session_id, message_id, text, model, attachments)
        .await
}

#[tauri::command]
pub async fn compact_session(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    model: String,
) -> Result<Value> {
    state.compact_session(session_id, model).await
}

#[tauri::command]
pub fn undo_info(state: State<'_, Arc<Engine>>, session_id: String) -> Result<UndoInfo> {
    state.undo_info(session_id)
}

#[tauri::command]
pub async fn undo_turn(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    run_id: Option<String>,
) -> Result<UndoResult> {
    state.undo_turn(session_id, run_id).await
}

#[tauri::command]
pub async fn queue_send(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    message_id: String,
) -> Result<Value> {
    state.queue_send(session_id, message_id).await
}

#[tauri::command]
pub async fn queue_delete(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    message_id: String,
) -> Result<()> {
    state.queue_delete(session_id, message_id).await
}

#[tauri::command]
pub async fn queue_edit(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    message_id: String,
    text: String,
) -> Result<()> {
    state.queue_edit(session_id, message_id, text).await
}

#[tauri::command]
pub async fn attachments_pick(app: AppHandle) -> Result<Vec<String>> {
    let Some(files) = app
        .dialog()
        .file()
        .add_filter("Изображения", &["png", "jpeg", "jpg", "webp", "gif"])
        .blocking_pick_files()
    else {
        return Ok(vec![]);
    };
    let mut paths = Vec::with_capacity(files.len());
    for file in files {
        let path = file.into_path().map_err(|_| err("Некорректный путь"))?;
        paths.push(
            path.to_str()
                .ok_or_else(|| err("Путь должен быть в UTF-8"))?
                .to_owned(),
        );
    }
    Ok(paths)
}

#[tauri::command]
pub async fn attachments_add_files(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    paths: Vec<String>,
) -> Result<ImportResult> {
    state.attachments_add_files(session_id, paths).await
}

#[tauri::command]
pub async fn attachments_add_bytes(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    name: String,
    data_base64: String,
) -> Result<Attachment> {
    state
        .attachments_add_bytes(session_id, name, data_base64)
        .await
}

#[tauri::command]
pub async fn attachments_remove(state: State<'_, Arc<Engine>>, id: String) -> Result<()> {
    state.attachments_remove(id).await
}

#[tauri::command]
pub async fn attachment_data(state: State<'_, Arc<Engine>>, id: String) -> Result<String> {
    state.attachment_data(id).await
}

#[tauri::command]
pub async fn git_status(state: State<'_, Arc<Engine>>, session_id: String) -> Result<GitStatus> {
    state.git_status(session_id).await
}

#[tauri::command]
pub async fn git_diff(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    path: String,
    staged: bool,
) -> Result<GitDiff> {
    state.git_diff(session_id, path, staged).await
}

#[tauri::command]
pub async fn git_stage(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    paths: Vec<String>,
) -> Result<GitStatus> {
    state.git_stage(session_id, paths).await
}

#[tauri::command]
pub async fn git_unstage(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    paths: Vec<String>,
) -> Result<GitStatus> {
    state.git_unstage(session_id, paths).await
}

#[tauri::command]
pub async fn git_branch_create(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    name: String,
) -> Result<GitStatus> {
    state.git_branch_create(session_id, name).await
}

#[tauri::command]
pub async fn git_branch_switch(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    name: String,
) -> Result<GitStatus> {
    state.git_branch_switch(session_id, name).await
}

#[tauri::command]
pub async fn git_commit(
    state: State<'_, Arc<Engine>>,
    session_id: String,
    message: String,
) -> Result<GitStatus> {
    state.git_commit(session_id, message).await
}

#[tauri::command]
pub async fn git_push(state: State<'_, Arc<Engine>>, session_id: String) -> Result<GitStatus> {
    state.git_push(session_id).await
}

#[tauri::command]
pub async fn git_suggest_message(
    state: State<'_, Arc<Engine>>,
    session_id: String,
) -> Result<String> {
    state.git_suggest_message(session_id).await
}

#[tauri::command]
pub async fn mcp_servers_list(state: State<'_, Arc<Engine>>) -> Result<Vec<ServerView>> {
    state.mcp_servers_list().await
}

#[tauri::command]
pub async fn mcp_import(state: State<'_, Arc<Engine>>, json: String) -> Result<McpImportResult> {
    state.mcp_import(json).await
}

#[tauri::command]
pub async fn mcp_server_save(
    state: State<'_, Arc<Engine>>,
    input: ServerInput,
) -> Result<ServerView> {
    state.mcp_server_save(input).await
}

#[tauri::command]
pub async fn mcp_server_set_enabled(
    state: State<'_, Arc<Engine>>,
    id: String,
    enabled: bool,
) -> Result<ServerView> {
    state.mcp_server_set_enabled(id, enabled).await
}

#[tauri::command]
pub async fn mcp_server_set_tool_enabled(
    state: State<'_, Arc<Engine>>,
    id: String,
    tool: String,
    enabled: bool,
) -> Result<ServerView> {
    state.mcp_server_set_tool_enabled(id, tool, enabled).await
}

#[tauri::command]
pub async fn mcp_server_reconnect(state: State<'_, Arc<Engine>>, id: String) -> Result<ServerView> {
    state.mcp_server_reconnect(id).await
}

#[tauri::command]
pub async fn mcp_server_delete(state: State<'_, Arc<Engine>>, id: String) -> Result<()> {
    state.mcp_server_delete(id).await
}

#[tauri::command]
pub fn voice_start(state: State<'_, Arc<Engine>>, id: String) -> Result<()> {
    state.voice_start(id)
}

#[tauri::command]
pub fn voice_stop(state: State<'_, Arc<Engine>>) {
    state.voice_stop()
}

#[tauri::command]
pub fn voice_cancel(state: State<'_, Arc<Engine>>) {
    state.voice_cancel()
}
