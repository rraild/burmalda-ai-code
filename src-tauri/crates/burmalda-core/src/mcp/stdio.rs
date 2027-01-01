use super::{
    client::{Client, LOST},
    protocol::{MAX_BYTES, Rpc},
};
use serde_json::Value;
use std::{path::PathBuf, process::Stdio};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
};

#[cfg(windows)]
fn executable(name: &str) -> PathBuf {
    let path = PathBuf::from(name);
    if path.extension().is_none() {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            for ext in exts.split(';').filter(|e| {
                [".exe", ".cmd", ".bat", ".com"]
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(e))
            }) {
                let candidate = dir.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    path
}
#[cfg(unix)]
fn executable(name: &str) -> PathBuf {
    name.into()
}

async fn line<R: AsyncBufRead + Unpin>(reader: &mut R, limit: usize) -> Rpc<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    loop {
        let buf = reader.fill_buf().await.map_err(|_| LOST)?;
        if buf.is_empty() {
            return Ok((!bytes.is_empty()).then_some(bytes));
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let n = newline.unwrap_or(buf.len());
        if bytes.len() + n > limit {
            return Err("Сообщение MCP превышает 10 МиБ".into());
        }
        bytes.extend_from_slice(&buf[..n]);
        reader.consume(n + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(Some(bytes));
        }
    }
}

async fn read(c: &Client, mut reader: impl AsyncBufRead + Unpin) -> Rpc<()> {
    while let Some(bytes) = line(&mut reader, MAX_BYTES).await? {
        let msg = serde_json::from_slice(&bytes)
            .map_err(|_| "Некорректный JSON от MCP-сервера в stdout")?;
        if let Some(reply) = c.incoming(msg)? {
            c.send(reply).await?
        }
    }
    Ok(())
}
async fn stderr(c: &Client, mut reader: impl AsyncBufRead + Unpin) {
    loop {
        match line(&mut reader, 512 * 1024).await {
            Ok(Some(bytes)) => c.diagnostic(&String::from_utf8_lossy(&bytes)),
            Ok(None) => break,
            Err(_) => {
                loop {
                    let Ok(buf) = reader.fill_buf().await else {
                        return;
                    };
                    if buf.is_empty() {
                        return;
                    }
                    let end = buf.iter().position(|&b| b == b'\n');
                    let consumed = end.map_or(buf.len(), |i| i + 1);
                    reader.consume(consumed);
                    if end.is_some() {
                        break;
                    }
                }
                c.diagnostic("Длинная строка stderr пропущена");
            }
        }
    }
}

pub async fn serve(c: &Client, mut rx: mpsc::Receiver<Value>) -> String {
    let cfg = &c.config;
    let mut cmd = Command::new(executable(&cfg.command));
    #[cfg(target_os = "macos")]
    crate::macos::tool_path(&mut cmd);
    cmd.args(&cfg.args)
        .envs(cfg.env.iter().map(|p| (&p.key, &p.value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let Some(home) = dirs::home_dir() else {
        return "Домашняя папка не найдена".into();
    };
    cmd.current_dir(home);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    #[cfg(unix)]
    cmd.process_group(0);
    let Ok(mut child) = cmd.spawn() else {
        return "Не удалось запустить MCP-сервер. Проверьте команду и PATH".into();
    };
    let Ok(_group) = crate::tools::bash::group(&child) else {
        return "Не удалось создать группу процессов MCP".into();
    };
    let mut input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let errors = BufReader::new(child.stderr.take().unwrap());
    let write = async {
        while let Some(msg) = rx.recv().await {
            let mut bytes = serde_json::to_vec(&msg).unwrap();
            bytes.push(b'\n');
            if input.write_all(&bytes).await.is_err() {
                break;
            }
        }
        LOST.to_owned()
    };
    let drain = async {
        stderr(c, errors).await;
        std::future::pending::<String>().await
    };
    tokio::select! {
        result=read(c,output)=>match result{
            Err(e)=>e,
            Ok(())=>match tokio::time::timeout(std::time::Duration::from_millis(300),child.wait()).await{
                Ok(Ok(status))=>exit(status), _=>LOST.into()
            }
        },
        reason=write=>reason,
        reason=drain=>reason,
        status=child.wait()=>status.map(exit).unwrap_or_else(|_|LOST.into()),
    }
}
fn exit(status: std::process::ExitStatus) -> String {
    format!(
        "Процесс MCP-сервера завершился (код {})",
        status.code().unwrap_or(-1)
    )
}

#[tokio::test]
async fn bounds_unterminated_lines_before_parsing() {
    let bytes = vec![b'x'; MAX_BYTES + 1];
    let mut reader = BufReader::new(&bytes[..]);
    assert!(
        line(&mut reader, MAX_BYTES)
            .await
            .unwrap_err()
            .contains("10 МиБ")
    );
    let mut reader = BufReader::new(&b"abc\ndef\n"[..]);
    assert_eq!(line(&mut reader, 3).await.unwrap().unwrap(), b"abc");
    assert_eq!(line(&mut reader, 3).await.unwrap().unwrap(), b"def");
}
