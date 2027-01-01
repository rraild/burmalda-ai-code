mod accounts;
mod app;
mod editor;
#[cfg(test)]
mod integration;
mod jobs;
mod menu;
mod render;
mod services;
mod state;
mod terminal;

use anyhow::{Context, Result, ensure};
use burmalda_core::{Engine, EngineConfig, LinkOpener};
use clap::{CommandFactory, Parser, Subcommand};
use serde_json::Value;
use std::{
    io::{self, IsTerminal},
    process::{Command, ExitCode, Stdio},
    sync::Arc,
};
use tokio::sync::mpsc;

type Event = (String, Value);
type Events = mpsc::UnboundedReceiver<Event>;

#[derive(Parser)]
#[command(
    name = "burmalda",
    version,
    about = "Burmalda AI Code · без аргументов запускает интерактивный терминал"
)]
struct Args {
    #[command(subcommand)]
    command: Option<Mode>,
}
#[derive(Subcommand)]
enum Mode {
    /// Интерактивный чат
    Tui,
    /// Управление аккаунтами ChatGPT
    Accounts {
        #[command(subcommand)]
        action: Option<accounts::Action>,
    },
}

struct Browser(Option<mpsc::UnboundedSender<Event>>);
impl LinkOpener for Browser {
    fn open_url(&self, url: &str) -> burmalda_core::Result<()> {
        // Never interpolate a URL into shell code (in particular OAuth's '&').
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -FilePath $env:BURMALDA_LOGIN_URL -ErrorAction Stop",
            ])
            .env("BURMALDA_LOGIN_URL", url);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new(if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            });
            c.arg(url);
            c
        };
        let tx = self.0.clone();
        let url = url.to_owned();
        std::thread::spawn(move || {
            if !cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
            {
                if let Some(tx) = tx {
                    let _ = tx.send(("login-url".into(), Value::String(url)));
                } else {
                    eprintln!(
                        "Не удалось открыть браузер. Откройте ссылку вручную на этом компьютере:\n{url}"
                    );
                }
            }
        });
        Ok(())
    }
}

// Tauri PathResolver::app_data_dir uses dirs::data_dir + bundle identifier.
const IDENTIFIER: &str = "com.burmalda.aicode";
fn engine(interactive: bool) -> Result<(Arc<Engine>, Events)> {
    let (tx, rx) = mpsc::unbounded_channel();
    let config = EngineConfig {
        data_dir: dirs::data_dir()
            .context("Нет папки данных приложений")?
            .join(IDENTIFIER),
        documents_dir: dirs::document_dir()
            .or_else(dirs::home_dir)
            .context("Не удалось определить папку документов")?,
        opener: Arc::new(Browser(interactive.then(|| tx.clone()))),
        events: Arc::new(tx),
    };
    Ok((Arc::new(Engine::new(config)?), rx))
}

async fn run(args: Args) -> Result<()> {
    match args.command {
        Some(Mode::Accounts { action: None }) => {
            Args::command()
                .find_subcommand_mut("accounts")
                .unwrap()
                .print_help()?;
            Ok(())
        }
        Some(Mode::Accounts {
            action: Some(action),
        }) => {
            let (engine, _rx) = engine(false)?;
            let result = accounts::run(&engine, action).await;
            engine.shutdown().await;
            result
        }
        _ => {
            ensure!(
                io::stdin().is_terminal() && io::stdout().is_terminal(),
                "Для чата нужен интерактивный терминал. Справка: burmalda --help"
            );
            let (engine, events) = engine(true)?;
            engine.start_background_tasks().await;
            let result = terminal::run(engine.clone(), events).await;
            engine.shutdown().await;
            result
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(error) if error.use_stderr() => {
            eprintln!(
                "Неверная команда или аргументы. Справка: burmalda --help или burmalda accounts --help"
            );
            return ExitCode::from(2);
        }
        Err(help) => {
            let _ = help.print();
            return ExitCode::SUCCESS;
        }
    };
    match run(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Ошибка: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn profile_matches_desktop() {
    let config: Value = serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    assert_eq!(config["identifier"], IDENTIFIER);
}
