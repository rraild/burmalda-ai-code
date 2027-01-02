use super::Output;
use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
fn shell(line: &str) -> Command {
    let mut cmd = Command::new(
        std::path::PathBuf::from(
            std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()),
        )
        .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    );
    cmd.creation_flags(0x08000000).args(["-NoProfile","-NonInteractive","-Command"]).arg(format!("if ([Console]::ReadLine() -ne 'go') {{ exit 1 }}; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Console]::OutputEncoding; {line}"));
    cmd.stdin(Stdio::piped());
    cmd
}
#[cfg(windows)]
pub(crate) fn group(child: &Child) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    let process = child.raw_handle().context("Нет процесса")?;
    // The shell waits on stdin until the kill-on-close job owns the process.
    let job = unsafe {
        let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        ensure!(!h.is_null(), "Не удалось создать группу процессов");
        let job = OwnedHandle::from_raw_handle(h);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        ensure!(
            SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32
            ) != 0
                && AssignProcessToJobObject(h, process) != 0,
            "Не удалось привязать процесс к группе"
        );
        job
    };
    Ok(job)
}
#[cfg(windows)]
async fn attach(child: &mut Child) -> Result<std::os::windows::io::OwnedHandle> {
    use tokio::io::AsyncWriteExt;
    let job = group(child)?;
    child
        .stdin
        .take()
        .context("Нет stdin")?
        .write_all(b"go\n")
        .await?;
    Ok(job)
}
#[cfg(unix)]
fn shell(line: &str) -> Command {
    let bash = Path::new("/bin/bash").exists();
    let mut cmd = Command::new(if bash { "/bin/bash" } else { "/bin/sh" });
    cmd.process_group(0)
        .stdin(Stdio::null())
        .arg(if bash { "-lc" } else { "-c" })
        .arg(line);
    cmd
}
#[cfg(unix)]
pub(crate) struct Group(i32);
#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        unsafe {
            libc::killpg(self.0, libc::SIGKILL);
        }
    }
}
#[cfg(unix)]
async fn attach(child: &mut Child) -> Result<Group> {
    group(child)
}
#[cfg(unix)]
pub(crate) fn group(child: &Child) -> Result<Group> {
    Ok(Group(child.id().context("Нет процесса")? as i32))
}

async fn pipe(mut stream: impl AsyncRead + Unpin, tx: mpsc::Sender<String>) {
    let mut buf = [0u8; 8192];
    let mut tail = Vec::new();
    while let Ok(n) = stream.read(&mut buf).await {
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&buf[..n]);
        let end = match std::str::from_utf8(&tail) {
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => tail.len(),
        };
        if tx
            .send(String::from_utf8_lossy(&tail[..end]).into_owned())
            .await
            .is_err()
        {
            return;
        }
        tail.drain(..end);
    }
    if !tail.is_empty() {
        let _ = tx.send(String::from_utf8_lossy(&tail).into_owned()).await;
    }
}

pub async fn run(
    line: &str,
    seconds: u64,
    cwd: &Path,
    env: &[(String, String)],
    stop: &CancellationToken,
    mut emit: impl FnMut(&str),
) -> Result<Output> {
    ensure!(!stop.is_cancelled(), "Операция отменена");
    let mut command = shell(line);
    #[cfg(target_os = "macos")]
    crate::macos::tool_path(&mut command);
    command
        .current_dir(cwd)
        .envs(env.iter().map(|(k, v)| (k, v)));
    let mut child = command
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Не удалось открыть терминал")?;
    let group = attach(&mut child).await?;
    let (tx, mut rx) = mpsc::channel(32);
    tokio::spawn(pipe(child.stdout.take().unwrap(), tx.clone()));
    tokio::spawn(pipe(child.stderr.take().unwrap(), tx));
    let mut text = String::new();
    let mut left = 100_000;
    let mut append = |chunk: String| {
        if left == 0 {
            return;
        }
        let mut part = chunk.chars().take(left).collect::<String>();
        left -= part.chars().count();
        if left == 0 {
            part.push_str("\n… вывод обрезан")
        }
        text.push_str(&part);
        emit(&part);
    };
    let deadline = tokio::time::sleep(Duration::from_secs(seconds.clamp(1, 600)));
    tokio::pin!(deadline);
    let (status, error) = loop {
        tokio::select! {
            biased;
            _=stop.cancelled()=>break ("Операция отменена".to_string(),true),
            _=&mut deadline=>break ("Истекло время выполнения".to_string(),true),
            s=child.wait()=>{let s=s?;break (format!("exit_code: {}",s.code().unwrap_or(-1)),!s.success())},
            Some(chunk)=rx.recv()=>append(chunk),
        }
    };
    drop(group);
    let _ = child.wait().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(chunk) = rx.recv().await {
            append(chunk)
        }
    })
    .await;
    Ok(Output {
        output: format!("{text}\n{status}"),
        error,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    // Cold PowerShell startup on shared runners can take over eight seconds.
    // Cancel on actual output and leave a separate deadline for hangs.
    const STARTUP_TIMEOUT: u64 = 45;
    #[tokio::test]
    async fn live_output_and_stop() {
        let d = tempfile::tempdir().unwrap();
        let stop = CancellationToken::new();
        let line = if cfg!(windows) {
            "Write-Output 'начало'; Start-Sleep -Seconds 15"
        } else {
            "echo начало; sleep 15"
        };
        let mut output = String::new();
        let o = run(line, STARTUP_TIMEOUT, d.path(), &[], &stop, |s| {
            output.push_str(s);
            if output.contains("начало") {
                stop.cancel()
            }
        })
        .await
        .unwrap();
        assert!(o.error && o.output.contains("отменена"), "{}", o.output);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn login_shell_cancel_stops_background_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("Тест с пробелами");
        std::fs::create_dir(&cwd).unwrap();
        if Path::new("/bin/bash").exists() {
            let result = run(
                "shopt -q login_shell && pwd",
                STARTUP_TIMEOUT,
                &cwd,
                &[],
                &CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap();
            assert!(!result.error && result.output.contains("Тест с пробелами"));
        }
        let stop = CancellationToken::new();
        // Cancel only after the background process has actually started.
        let line = "(echo ready; sleep 1; touch survived) & wait";
        let mut output = String::new();
        let result = run(line, STARTUP_TIMEOUT, &cwd, &[], &stop, |s| {
            output.push_str(s);
            if output.contains("ready") {
                stop.cancel();
            }
        })
        .await
        .unwrap();
        assert!(result.error && result.output.contains("отменена"));
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(!cwd.join("survived").exists());
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn stop_terminates_nested_powershell() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        let dir = tempfile::tempdir().unwrap();
        let stop = CancellationToken::new();
        let line = r#"$p = Start-Process -FilePath "$PSHOME\powershell.exe" -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 12' -PassThru -NoNewWindow
            Write-Output $p.Id
            $p.WaitForExit()"#;
        let mut output = String::new();
        let mut process = None;
        let result = run(line, STARTUP_TIMEOUT, dir.path(), &[], &stop, |s| {
            output.push_str(s);
            if process.is_none() && output.contains('\n') {
                let pid = output.trim().parse().unwrap();
                // Keep the handle alive across cancellation to avoid PID reuse.
                unsafe {
                    let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
                    assert!(!handle.is_null());
                    process = Some(OwnedHandle::from_raw_handle(handle));
                }
                stop.cancel();
            }
        })
        .await
        .unwrap();
        assert!(result.error && result.output.contains("отменена"));
        let process = process.unwrap();
        let status = unsafe { WaitForSingleObject(process.as_raw_handle(), 2000) };
        assert_eq!(status, WAIT_OBJECT_0);
    }
    #[tokio::test]
    async fn exit_and_timeout() {
        let stop = CancellationToken::new();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let env = vec![("BURMALDA_TEST_ENV".to_owned(), "works".to_owned())];
        let env_line = if cfg!(windows) {
            "Write-Output $env:BURMALDA_TEST_ENV; Write-Output (Get-Location).Path"
        } else {
            "echo $BURMALDA_TEST_ENV; pwd"
        };
        let result = run(
            env_line,
            STARTUP_TIMEOUT,
            &dir.path().join("sub"),
            &env,
            &stop,
            |_| {},
        )
        .await
        .unwrap();
        assert!(
            !result.error && result.output.contains("works"),
            "{}",
            result.output
        );
        assert!(result.output.contains("sub"), "{}", result.output);
        let result = run("echo OK", STARTUP_TIMEOUT, dir.path(), &[], &stop, |_| {})
            .await
            .unwrap();
        assert!(!result.error && result.output.contains("OK"));
        let line = if cfg!(windows) {
            "Start-Sleep -Seconds 10"
        } else {
            "sleep 10"
        };
        assert!(
            run(line, 1, dir.path(), &[], &stop, |_| {})
                .await
                .unwrap()
                .output
                .contains("Истекло")
        );
    }
}
