mod commands;
use burmalda_core::{Engine, EngineConfig, EventSink, LinkOpener};
use commands::*;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

struct Desktop(AppHandle);
impl EventSink for Desktop {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        let _ = self.0.emit(event, payload);
    }
}
impl LinkOpener for Desktop {
    fn open_url(&self, url: &str) -> burmalda_core::Result<()> {
        self.0
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|_| burmalda_core::err("Не удалось открыть браузер"))
    }
}
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let documents = dirs::document_dir()
                .or_else(dirs::home_dir)
                .ok_or("Не удалось определить папку документов")?;
            let desktop = Arc::new(Desktop(app.handle().clone()));
            let engine = Arc::new(Engine::new(EngineConfig {
                data_dir: app.path().app_data_dir()?,
                documents_dir: documents,
                events: desktop.clone(),
                opener: desktop,
            })?);
            tauri::async_runtime::block_on(engine.start_background_tasks());
            app.manage(engine);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            accounts_list,
            accounts_add_oauth,
            accounts_remove,
            accounts_move,
            accounts_set_enabled,
            accounts_relogin,
            limits_refresh,
            cancel_oauth,
            reopen_oauth,
            copy_oauth_link,
            models,
            sessions_model,
            open_link,
            voice_start,
            voice_stop,
            voice_cancel,
            approve_command,
            answer_question,
            todos_list,
            context_get,
            commands_list,
            commands_expand,
            workspace_files,
            compact_session,
            workspace_pick,
            workspace_add,
            workspace_list,
            sessions_list,
            sessions_search,
            sessions_create,
            sessions_workspace,
            sessions_access,
            sessions_rename,
            sessions_fork,
            sessions_delete,
            sessions_messages,
            assistant_info,
            assistant_session,
            assistant_notes,
            assistant_note_save,
            assistant_note_delete,
            assistant_settings_get,
            assistant_settings_set,
            assistant_tasks,
            assistant_activity,
            assistant_mark_read,
            assistant_cancel_task,
            git_status,
            git_diff,
            git_stage,
            git_unstage,
            git_branch_create,
            git_branch_switch,
            git_commit,
            git_push,
            git_suggest_message,
            mcp_servers_list,
            mcp_import,
            mcp_server_save,
            mcp_server_set_enabled,
            mcp_server_set_tool_enabled,
            mcp_server_reconnect,
            mcp_server_delete,
            settings_get,
            settings_set,
            send_message,
            undo_info,
            undo_turn,
            queue_send,
            queue_delete,
            queue_edit,
            attachments_pick,
            attachments_add_files,
            attachments_add_bytes,
            attachments_remove,
            attachment_data,
            cancel_run
        ])
        .build(tauri::generate_context!())
        .expect("Не удалось запустить Burmalda AI Code")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                tauri::async_runtime::block_on(app.state::<Arc<Engine>>().shutdown());
            }
        });
}
