mod agent;
mod assistant;
mod attachments;
mod auth;
mod browser;
mod commands;
mod db;
mod error;
mod events;
mod git;
mod llm;
#[cfg(target_os = "macos")]
mod macos;
mod mcp;
mod pool;
#[cfg(test)]
mod tests;
mod tools;
mod undo;
mod voice;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub use agent::slash::Command;
pub use attachments::Attachment;
pub use commands::ImportResult;
pub use db::{Account, Message, Settings};
pub use error::{Error, Result, err};
pub use events::EventSink;
pub use git::{GitDiff, GitStatus};
pub use llm::catalog::Model;
pub use mcp::{McpImportResult, ServerInput, ServerView};
use std::path::PathBuf;
pub use tools::access::{Access, Decision};
pub use undo::{UndoInfo, UndoResult};

pub trait LinkOpener: Send + Sync + 'static {
    fn open_url(&self, url: &str) -> Result<()>;
}

pub struct EngineConfig {
    pub data_dir: PathBuf,
    pub documents_dir: PathBuf,
    pub events: Arc<dyn EventSink>,
    pub opener: Arc<dyn LinkOpener>,
}

pub struct Engine {
    #[cfg(test)]
    model_requests: Option<tokio::sync::mpsc::UnboundedSender<tests::ModelRequest>>,
    inner: Arc<EngineState>,
}

// Workers keep a Weak reference between ticks, preserving the &self startup
// API for clients that have not yet put the Engine into an Arc.
impl std::ops::Deref for Engine {
    type Target = EngineState;
    fn deref(&self) -> &EngineState {
        &self.inner
    }
}

#[doc(hidden)]
pub struct EngineState {
    turn_locks: PathBuf,
    events: Arc<dyn EventSink>,
    opener: Arc<dyn LinkOpener>,
    voice: voice::Voice,
    background: Mutex<Option<Vec<tokio::task::JoinHandle<()>>>>,
    stop: CancellationToken,
    mcp: mcp::Manager,
    catalog: Mutex<Vec<llm::catalog::Model>>,
    approvals: Mutex<HashMap<String, tokio::sync::oneshot::Sender<tools::access::Decision>>>,
    // Pending questions wait for a frontend response or run cancellation.
    questions: Mutex<HashMap<String, agent::question::Pending>>,
    grants: Mutex<HashMap<String, std::collections::HashSet<[u8; 32]>>>,
    runs: Mutex<commands::Runs>,
    db: db::Db,
    // Attachment files live in app data / attachments. Pending uploads are not in
    // the database until a message that references them is stored.
    attachments: attachments::Store,
    pending: Mutex<HashMap<String, (String, attachments::Attachment)>>,
    // One temporary Chrome/Edge profile per chat, removed after the turn.
    browsers: browser::Manager,
    // A secondary client must not clean another process's live browser profiles.
    secondary_browser_dir: Option<tempfile::TempDir>,
    client: reqwest::Client,
    login: Mutex<Option<auth::oauth::Pending>>,
    refresh: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl Engine {
    pub fn new(config: EngineConfig) -> anyhow::Result<Self> {
        Self::open(config, false)
    }

    /// Open the same persistent profile alongside a primary client. Skip the
    /// orphan sweep: the other process may have attachments awaiting submission.
    /// Run state is process-local; use separate chats for concurrent turns.
    pub fn open_shared(config: EngineConfig) -> anyhow::Result<Self> {
        Self::open(config, true)
    }

    fn open(config: EngineConfig, secondary: bool) -> anyhow::Result<Self> {
        let EngineConfig {
            data_dir: dir,
            documents_dir: documents,
            events,
            opener,
        } = config;
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join("burmalda.sqlite3");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .custom_flags(libc::O_NOFOLLOW)
                .mode(0o600)
                .open(&path)?;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        let db = db::Db::new(rusqlite::Connection::open(path)?)?;

        // Every chat lives in a real folder. The default folder is created
        // on first launch and legacy folderless chats are attached to it.
        let workspace = db.ensure_default_workspace(&documents.join("Burmalda AI Code"));
        #[cfg(target_os = "macos")]
        let workspace = workspace.or_else(|e| macos::fallback_workspace(&db, &documents, e));
        workspace?;
        let attachments = attachments::Store::new(dir.join("attachments"));
        let browser_dir = if secondary {
            Some(
                tempfile::Builder::new()
                    .prefix("browser-")
                    .tempdir_in(&dir)?,
            )
        } else {
            attachments.cleanup(&db.attachment_files()?);
            None
        };
        let browsers = browser::Manager::new(
            browser_dir
                .as_ref()
                .map_or_else(|| dir.join("browser"), |temp| temp.path().to_owned()),
        );
        let mcp = mcp::Manager::new(db.clone())?;
        let turn_locks = dir.join("turn-locks");
        std::fs::create_dir_all(&turn_locks)?;
        let engine = Self {
            #[cfg(test)]
            model_requests: None,
            inner: Arc::new(EngineState {
                turn_locks,
                events,
                opener,
                voice: voice::Voice::new(dir.join("models"))?,
                background: Default::default(),
                stop: CancellationToken::new(),
                mcp,
                catalog: Default::default(),
                approvals: Default::default(),
                questions: Default::default(),
                grants: Default::default(),
                runs: Mutex::default(),
                db,
                attachments,
                pending: Default::default(),
                browsers,
                secondary_browser_dir: browser_dir,
                client: reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(Duration::from_secs(20))
                    .read_timeout(Duration::from_secs(150))
                    .user_agent(llm::codex::user_agent())
                    .build()?,
                login: Mutex::default(),
                refresh: Mutex::default(),
            }),
        };
        engine.recover_tasks()?;
        Ok(engine)
    }

    /// Start once on the caller's Tokio runtime. Shutdown is terminal.
    pub async fn start_background_tasks(&self) {
        let mut jobs = self.background.lock().await;
        if jobs.is_none() && !self.stop.is_cancelled() {
            *jobs = Some(vec![
                self.mcp.start(self.events.clone()),
                self.assistant_worker(),
                pool::timer(self.db.clone(), self.events.clone(), self.stop.clone()),
            ]);
        }
    }

    pub async fn shutdown(&self) {
        let mut jobs = self.background.lock().await;
        self.stop.cancel();
        self.voice.shutdown().await;
        let _ = self.cancel_oauth().await;
        for run in self.runs.lock().await.values() {
            run.token.cancel();
        }
        for job in jobs.take().unwrap_or_default() {
            let _ = job.await;
        }
        self.mcp.shutdown();
    }
}

impl Drop for EngineState {
    fn drop(&mut self) {
        self.stop.cancel();
        if self.secondary_browser_dir.is_some() {
            // No startup sweep for shared clients. Discard only our own drafts.
            for id in self.pending.get_mut().keys() {
                self.attachments.remove_id(id);
            }
        }
    }
}
