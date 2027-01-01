use super::{ServerView, config::ServerInput};
use crate::{Backend, error::Result};
use tauri::State;

#[tauri::command]
pub async fn mcp_servers_list(state: State<'_, Backend>) -> Result<Vec<ServerView>> {
    state.mcp.list()
}
#[tauri::command]
pub async fn mcp_server_save(state: State<'_, Backend>, input: ServerInput) -> Result<ServerView> {
    let mut grants = state.grants.lock().await;
    let view = state.mcp.change(|_| Ok(input))?;
    grants.clear();
    Ok(view)
}
#[tauri::command]
pub async fn mcp_server_set_enabled(
    state: State<'_, Backend>,
    id: String,
    enabled: bool,
) -> Result<ServerView> {
    let mut grants = state.grants.lock().await;
    let view = state.mcp.toggle(&id, Some(enabled))?;
    grants.clear();
    Ok(view)
}
#[tauri::command]
pub async fn mcp_server_set_tool_enabled(
    state: State<'_, Backend>,
    id: String,
    tool: String,
    enabled: bool,
) -> Result<ServerView> {
    let mut grants = state.grants.lock().await;
    let view = state.mcp.set_tool_enabled(&id, &tool, enabled)?;
    grants.clear();
    Ok(view)
}
#[tauri::command]
pub async fn mcp_server_reconnect(state: State<'_, Backend>, id: String) -> Result<ServerView> {
    let mut grants = state.grants.lock().await;
    let view = state.mcp.toggle(&id, None)?;
    grants.clear();
    Ok(view)
}
#[tauri::command]
pub async fn mcp_server_delete(state: State<'_, Backend>, id: String) -> Result<()> {
    let mut grants = state.grants.lock().await;
    state.mcp.delete(&id)?;
    grants.clear();
    Ok(())
}
