use super::{
    process::{self, READ},
    status::changes,
};
use crate::error::{Result, err};
use serde::Serialize;
use std::path::Path;
use tokio::{fs, io::AsyncReadExt};

pub const LIMIT: usize = 300 * 1024;
const OPTIONS: &[&str] = &[
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--unified=3",
];

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiff {
    pub text: String,
    pub binary: bool,
    pub truncated: bool,
}

fn utf8(data: &[u8], cut: bool) -> Option<&str> {
    if data.contains(&0) {
        return None;
    }
    match std::str::from_utf8(data) {
        Ok(s) => Some(s),
        Err(e) if cut && e.error_len().is_none() => {
            std::str::from_utf8(&data[..e.valid_up_to()]).ok()
        }
        _ => None,
    }
}

fn display(mut text: String, cut: bool) -> GitDiff {
    let truncated = cut || text.len() > LIMIT;
    text.truncate(text.floor_char_boundary(LIMIT.min(text.len())));
    GitDiff {
        text,
        truncated,
        binary: false,
    }
}

async fn untracked(root: &Path, path: &str) -> Result<GitDiff> {
    let file = root.join(path);
    let meta = fs::symlink_metadata(&file).await?;
    let mut bytes = Vec::new();
    if meta.is_symlink() {
        bytes = fs::read_link(&file)
            .await?
            .to_string_lossy()
            .as_bytes()
            .to_vec();
    } else {
        if !meta.is_file()
            || !fs::canonicalize(&file)
                .await?
                .starts_with(fs::canonicalize(root).await?)
        {
            return Err(err("Файл недоступен в рабочей папке"));
        }
        fs::File::open(&file)
            .await?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .await?;
    }
    let cut = bytes.len() > LIMIT;
    let Some(source) = utf8(&bytes, cut) else {
        return Ok(GitDiff {
            binary: true,
            ..Default::default()
        });
    };
    let mut text = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n"
    );
    if !source.is_empty() {
        text.push_str(&format!("@@ -0,0 +1,{} @@\n", source.lines().count()));
        for line in source.lines() {
            text.push('+');
            text.push_str(line);
            text.push('\n');
            if text.len() > LIMIT {
                break;
            }
        }
        if !cut && !source.ends_with('\n') {
            text.push_str("\\ No newline at end of file\n")
        }
    }
    Ok(display(text, cut))
}

pub async fn diff(root: &Path, path: &str, staged: bool) -> Result<GitDiff> {
    let s = changes(root).await?;
    let file = s.file(path, staged)?;
    if !staged && file.worktree == "untracked" {
        return tokio::time::timeout(std::time::Duration::from_secs(READ), untracked(root, path))
            .await
            .map_err(|_| err("Истекло время чтения файла"))?;
    }
    let mut args = OPTIONS.to_vec();
    if staged {
        args.extend(["--cached", "--find-renames"])
    }
    args.extend(["--", path]);
    if staged
        && file.index == "renamed"
        && let Some(old) = &file.old_path
    {
        args.push(old)
    }
    let action = "получить diff";
    let out = process::run(root, &args, READ, LIMIT, action)
        .await?
        .checked(action)?;
    let Some(text) = utf8(&out.bytes, out.truncated) else {
        return Ok(GitDiff {
            binary: true,
            ..Default::default()
        });
    };
    if text
        .lines()
        .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch")
    {
        return Ok(GitDiff {
            binary: true,
            ..Default::default()
        });
    }
    Ok(display(text.into(), out.truncated))
}

pub async fn staged_text(root: &Path) -> Result<String> {
    changes(root).await?.require_staged()?;
    let mut args = OPTIONS.to_vec();
    args.extend(["--cached", "--"]);
    let action = "прочитать изменения в индексе";
    let out = process::run(root, &args, READ, 96000, action)
        .await?
        .checked(action)?;
    let text: String = String::from_utf8_lossy(&out.bytes)
        .chars()
        .take(24000)
        .collect();
    if !text.lines().any(|line| line.starts_with("@@ ")) {
        return Err(err("В индексе нет текстовых изменений для описания"));
    }
    Ok(text)
}
