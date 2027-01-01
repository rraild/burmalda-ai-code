use crate::error::{Result, err};
use regex::Regex;
use std::{
    io,
    path::Path,
    process::{ExitStatus, Stdio},
    sync::LazyLock,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::timeout,
};

pub const READ: u64 = 15;
pub const CHANGE: u64 = 30;
pub const COMMIT: u64 = 60;
pub const PUSH: u64 = 120;
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

pub struct Output {
    pub status: ExitStatus,
    pub bytes: Vec<u8>,
    stderr: Vec<u8>,
    pub truncated: bool,
}

fn clean(text: &str) -> String {
    static ANSI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)?)").unwrap()
    });
    static AUTH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)([a-z][a-z0-9+.-]*://)[^/\s]+@").unwrap());
    let plain: String = ANSI
        .replace_all(text, "")
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .collect();
    AUTH.replace_all(&plain, "${1}***@")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(4096)
        .collect()
}

impl Output {
    pub fn not_repo(&self) -> bool {
        let message = String::from_utf8_lossy(&self.stderr);
        message.contains("not a git repository") || message.contains("must be run in a work tree")
    }
    pub fn checked(self, action: &str) -> Result<Self> {
        if self.status.success() {
            return Ok(self);
        }
        let detail = format!(
            "{} {}",
            String::from_utf8_lossy(&self.stderr),
            String::from_utf8_lossy(&self.bytes)
        );
        Err(err(clean(&format!("Не удалось {action}. {detail}"))))
    }
    pub fn text(self) -> Result<String> {
        if self.truncated {
            return Err(err("Слишком большой объём данных Git"));
        }
        String::from_utf8(self.bytes).map_err(|_| err("Git вернул данные не в кодировке UTF-8"))
    }
}

// Drain both pipes even after reaching the display limit so the child can exit.
async fn capture(mut pipe: impl AsyncRead + Unpin, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut buf = vec![0; 8192];
    let mut truncated = false;
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let keep = n.min(limit - bytes.len());
        bytes.extend_from_slice(&buf[..keep]);
        truncated |= n > keep;
    }
    Ok((bytes, truncated))
}

pub async fn run(
    root: &Path,
    args: &[&str],
    seconds: u64,
    limit: usize,
    action: &str,
) -> Result<Output> {
    let mut command = Command::new("git");
    #[cfg(target_os = "macos")]
    crate::macos::tool_path(&mut command);
    command
        .current_dir(root)
        .kill_on_drop(true)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_PAGER", "cat")
        .env("LC_ALL", "C")
        .args([
            "--literal-pathspecs",
            "-c",
            "core.quotepath=false",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(test)]
    let empty_config = tempfile::NamedTempFile::new()?;
    #[cfg(test)]
    command
        .env("GIT_CONFIG_GLOBAL", empty_config.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_AUTHOR_NAME")
        .env_remove("GIT_AUTHOR_EMAIL")
        .env_remove("GIT_COMMITTER_NAME")
        .env_remove("GIT_COMMITTER_EMAIL");
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound && root.is_dir() {
            err("Git не найден. Установите Git и перезапустите приложение.")
        } else {
            err(format!("Не удалось {action}. Ошибка запуска Git: {e}"))
        }
    })?;
    // Very short commands may already have exited before Windows assigns a job.
    let _group = crate::tools::bash::group(&child).ok();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (status, (bytes, truncated), (stderr, _)) = timeout(Duration::from_secs(seconds), async {
        tokio::try_join!(child.wait(), capture(stdout, limit), capture(stderr, 16384))
    })
    .await
    .map_err(|_| {
        err(format!(
            "Не удалось {action}. Git не ответил за {seconds} с."
        ))
    })?
    .map_err(|_| err(format!("Не удалось {action}. Ошибка чтения ответа Git.")))?;
    Ok(Output {
        status,
        bytes,
        stderr,
        truncated,
    })
}

pub async fn read(root: &Path, args: &[&str], action: &str) -> Result<String> {
    run(root, args, READ, MAX_OUTPUT, action)
        .await?
        .checked(action)?
        .text()
}
pub async fn apply(root: &Path, args: &[&str], seconds: u64, action: &str) -> Result<()> {
    run(root, args, seconds, 16384, action)
        .await?
        .checked(action)?;
    Ok(())
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn git_timeout_terminates_alias_descendants() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    apply(root, &["init"], CHANGE, "создать репозиторий")
        .await
        .unwrap();
    let alias = "alias.burmalda-wait=!(touch started; sleep 2; touch survived) & wait";
    let result = run(
        root,
        &["-c", alias, "burmalda-wait"],
        1,
        512,
        "запустить alias",
    )
    .await;
    let Err(error) = result else {
        panic!("Git did not time out")
    };
    assert!(error.to_string().contains("не ответил"));
    assert!(root.join("started").exists());
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert!(!root.join("survived").exists());
}

#[test]
fn strips_controls_and_url_credentials() {
    let msg = clean("\x1b[31mОшибка\x1b[0m\nhttps://alice:p%40ss@host/repo\0");
    assert_eq!(msg, "Ошибка https://***@host/repo");
    assert_eq!(clean(&"я".repeat(5000)).chars().count(), 4096);
}
