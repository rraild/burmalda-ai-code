mod agent;
mod attachments;
mod auth;
mod browser;
mod commands;
mod db;
mod error;
mod events;
mod git;
mod llm;
mod mcp;
mod pool;
mod tools;
mod undo;
mod voice;
use commands::*;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tauri::Manager;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use voice::{voice_cancel, voice_start, voice_stop};

struct Backend {
    mcp: mcp::Manager,
    catalog: Mutex<Vec<llm::catalog::Model>>,
    approvals: Mutex<HashMap<String, tokio::sync::oneshot::Sender<tools::access::Decision>>>,
    // Open `question` tool calls wait for the user's answers in the UI modal.
    questions: Mutex<HashMap<String, agent::question::Pending>>,
    grants: Mutex<HashMap<String, std::collections::HashSet<[u8; 32]>>>,
    runs: Mutex<HashMap<String, (String, CancellationToken)>>,
    db: db::Db,
    // Attachment files live in app data / attachments. Pending uploads are not in
    // the database until a message that references them is stored.
    attachments: attachments::Store,
    pending: Mutex<HashMap<String, (String, attachments::Attachment)>>,
    // One temporary Chrome/Edge profile per chat, removed after the turn.
    browsers: browser::Manager,
    client: reqwest::Client,
    login: Mutex<Option<auth::oauth::Pending>>,
    refresh: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            }
            let db = db::Db::new(rusqlite::Connection::open(dir.join("burmalda.sqlite3"))?)?;
            // Every chat lives in a real folder. The default folder is created
            // on first launch and legacy folderless chats are attached to it.
            let documents = dirs::document_dir()
                .or_else(dirs::home_dir)
                .ok_or("Не удалось определить папку документов")?;
            db.ensure_default_workspace(&documents.join("Burmalda AI Code"))?;
            let attachments = attachments::Store::new(dir.join("attachments"));
            attachments.cleanup(&db.attachment_files()?);
            let browsers = browser::Manager::new(dir.join("browser"));
            let mcp = mcp::Manager::new(db.clone())?;
            app.manage(Backend {
                mcp: mcp.clone(),
                catalog: Default::default(),
                approvals: Default::default(),
                questions: Default::default(),
                grants: Default::default(),
                runs: Mutex::default(),
                db,
                attachments,
                pending: Default::default(),
                browsers,
                client: reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(Duration::from_secs(20))
                    .read_timeout(Duration::from_secs(150))
                    .user_agent(llm::codex::user_agent())
                    .build()?,
                login: Mutex::default(),
                refresh: Mutex::default(),
            });
            mcp.start(app.handle().clone());
            pool::timer(app.handle().clone());
            app.manage(voice::Voice::new(dir.join("models"))?);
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
            git::git_status,
            git::git_diff,
            git::git_stage,
            git::git_unstage,
            git::git_branch_create,
            git::git_branch_switch,
            git::git_commit,
            git::git_push,
            git::git_suggest_message,
            mcp::commands::mcp_servers_list,
            mcp::commands::mcp_import,
            mcp::commands::mcp_server_save,
            mcp::commands::mcp_server_set_enabled,
            mcp::commands::mcp_server_set_tool_enabled,
            mcp::commands::mcp_server_reconnect,
            mcp::commands::mcp_server_delete,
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
                app.state::<Backend>().mcp.shutdown();
            }
        });
}
