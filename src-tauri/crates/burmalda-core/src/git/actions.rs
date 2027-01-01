use super::{
    process::{self, CHANGE, COMMIT, PUSH, READ, apply},
    status::{GitStatus, changes, status},
};
use crate::error::{Result, err};
use std::path::Path;

pub async fn stage(root: &Path, paths: &[String], undo: bool) -> Result<GitStatus> {
    let s = changes(root).await?;
    if paths.is_empty() && undo && !s.files.iter().any(|f| !f.index.is_empty()) {
        return status(root).await;
    }
    let mut args = if !undo {
        vec!["add", "-A"]
    } else if s.has_commits {
        vec!["reset", "-q", "HEAD"]
    } else {
        vec!["rm", "--cached", "-q", "-r"]
    };
    args.push("--");
    for path in paths {
        let file = s.file(path, undo)?;
        args.push(path);
        if undo
            && file.index == "renamed"
            && let Some(old) = &file.old_path
        {
            args.push(old)
        }
    }
    if paths.is_empty() && undo && !s.has_commits {
        args.push(".")
    }
    let action = if undo {
        "убрать файлы из индекса"
    } else {
        "подготовить файлы"
    };
    apply(root, &args, CHANGE, action).await?;
    status(root).await
}

pub async fn branch(root: &Path, name: &str, create: bool) -> Result<GitStatus> {
    let name = name.trim();
    if name.is_empty()
        || name.starts_with('-')
        || name.contains('\0')
        || name.contains("@{")
        || !process::run(
            root,
            &["check-ref-format", "--branch", name],
            READ,
            4096,
            "проверить имя ветки",
        )
        .await?
        .status
        .success()
    {
        return Err(err("Недопустимое имя ветки"));
    }
    let s = status(root).await?;
    let exists = s.branches.iter().any(|b| b.name == name);
    if create {
        if exists || s.branch.as_deref() == Some(name) {
            return Err(err("Ветка уже существует"));
        }
        apply(root, &["switch", "-c", name], CHANGE, "создать ветку").await?;
    } else {
        if !exists {
            return Err(err("Локальная ветка не найдена"));
        }
        apply(
            root,
            &["switch", "--no-guess", name],
            CHANGE,
            "переключить ветку",
        )
        .await?;
    }
    status(root).await
}

pub async fn commit(root: &Path, message: &str) -> Result<GitStatus> {
    let message = message.trim();
    if message.is_empty() || message.contains('\0') || message.chars().count() > 4000 {
        return Err(err(
            "Введите сообщение коммита от 1 до 4000 символов без NUL",
        ));
    }
    changes(root).await?.require_staged()?;
    apply(root, &["commit", "-m", message], COMMIT, "создать коммит").await?;
    status(root).await
}

pub async fn push(root: &Path) -> Result<GitStatus> {
    let s = status(root).await?;
    let branch = s
        .branch
        .as_deref()
        .ok_or_else(|| err("Отсоединённый HEAD: создайте или переключитесь на ветку"))?;
    if !s.has_commits {
        return Err(err("Сначала создайте коммит"));
    }
    let remote = s.remote.as_deref().ok_or_else(|| {
        err(if s.remote_count == 0 {
            "Удалённый репозиторий не настроен"
        } else {
            "Несколько удалённых репозиториев. Настройте upstream или добавьте origin"
        })
    })?;
    let mirror = format!("remote.{remote}.mirror=false");
    let mut args = vec![
        "-c",
        &mirror,
        "push",
        "--no-follow-tags",
        "--recurse-submodules=no",
    ];
    let target = if s.upstream.is_some() {
        s.upstream_ref
            .as_deref()
            .and_then(|r| r.strip_prefix("refs/heads/"))
            .ok_or_else(|| err("Upstream не указывает на ветку"))?
    } else {
        args.push("-u");
        branch
    };
    let spec = format!("HEAD:refs/heads/{target}");
    args.extend(["--", remote, &spec]);
    apply(root, &args, PUSH, "отправить ветку").await?;
    status(root).await
}
