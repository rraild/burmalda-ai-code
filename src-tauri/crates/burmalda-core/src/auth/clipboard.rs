//! Copy only the active authorization URL. Never pass it as a process argument.
use crate::{Result, err};
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

async fn write(mut cmd: Command, text: &str) -> std::io::Result<bool> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    input.write_all(text.as_bytes()).await?;
    drop(input);
    Ok(child.wait().await?.success())
}

pub(super) async fn copy(url: &str) -> Result<()> {
    #[cfg(windows)]
    let commands = {
        // The authorization URL is ASCII (including percent escapes). Avoid PATH
        // resolution in a potentially untrusted project directory.
        let root =
            std::env::var_os("SystemRoot").ok_or_else(|| err("Не найден каталог Windows"))?;
        let mut cmd = Command::new(std::path::PathBuf::from(root).join("System32/clip.exe"));
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        [cmd]
    };
    #[cfg(target_os = "macos")]
    let commands = [Command::new("/usr/bin/pbcopy")];
    #[cfg(not(any(windows, target_os = "macos")))]
    let commands = {
        let mut xclip = Command::new("xclip");
        xclip.args(["-selection", "clipboard"]);
        let mut xsel = Command::new("xsel");
        xsel.args(["--clipboard", "--input"]);
        [Command::new("wl-copy"), xclip, xsel]
    };
    for cmd in commands {
        if matches!(
            timeout(Duration::from_secs(3), write(cmd, url)).await,
            Ok(Ok(true))
        ) {
            return Ok(());
        }
    }
    Err(err(
        "Не удалось скопировать ссылку. Проверьте доступ к буферу обмена.",
    ))
}
