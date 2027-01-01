use super::{
    actions::*,
    clean_message,
    diff::{LIMIT, diff, staged_text},
    process::read,
    status::{GitFile, GitStatus, discover, status},
};
use std::{fs, path::Path};
use tempfile::{TempDir, tempdir};

async fn git(dir: &Path, args: &[&str]) -> String {
    read(dir, args, "выполнить тестовую команду")
        .await
        .unwrap()
        .trim_end()
        .to_owned()
}

async fn init() -> TempDir {
    let dir = tempdir().unwrap();
    let r = dir.path();
    git(r, &["init", "-b", "main"]).await;
    for (key, value) in [
        ("user.email", "test@example.invalid"),
        ("user.name", "Git test"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(r, &["config", "--local", key, value]).await;
    }
    dir
}

async fn seed(r: &Path) {
    fs::write(r.join("a"), "before\n").unwrap();
    stage(r, &[], false).await.unwrap();
    commit(r, "Initial").await.unwrap();
}
fn file<'a>(s: &'a GitStatus, path: &str) -> &'a GitFile {
    s.files.iter().find(|f| f.path == path).unwrap()
}

#[tokio::test]
async fn discovery_unborn_and_first_commit() {
    let empty = tempdir().unwrap();
    assert!(discover(empty.path()).await.unwrap().is_none());
    let dir = init().await;
    let r = dir.path();
    let path = "папка/новый файл.txt";
    fs::create_dir(r.join("папка")).unwrap();
    fs::write(r.join(path), "первая\nвторая").unwrap();
    let root = discover(&r.join("папка")).await.unwrap().unwrap();
    assert_eq!(
        fs::canonicalize(root).unwrap(),
        fs::canonicalize(r).unwrap()
    );
    let s = status(r).await.unwrap();
    assert!(s.repo && !s.has_commits && !s.detached);
    assert_eq!(s.branch.as_deref(), Some("main"));
    assert_eq!((s.ahead, s.behind, s.upstream), (0, 0, None));
    assert_eq!(s.files[0].path, path);
    assert_eq!(s.files[0].worktree, "untracked");
    let preview = diff(r, path, false).await.unwrap();
    assert!(preview.text.contains("+первая\n+вторая"));
    assert!(diff(r, path, true).await.is_err());
    assert!(staged_text(r).await.is_err());
    let paths = vec![path.to_string()];
    let s = stage(r, &paths, false).await.unwrap();
    assert_eq!(file(&s, path).index, "added");
    assert!(diff(r, path, true).await.unwrap().text.contains("+первая"));
    assert!(staged_text(r).await.unwrap().contains("+вторая"));
    assert_eq!(
        stage(r, &paths, true).await.unwrap().files[0].worktree,
        "untracked"
    );
    stage(r, &[], false).await.unwrap();
    assert_eq!(stage(r, &[], true).await.unwrap().files[0].index, "");
    assert!(r.join(path).exists());
    stage(r, &[], false).await.unwrap();
    let s = commit(r, " First commit ").await.unwrap();
    assert!(s.has_commits && s.head.is_some() && s.files.is_empty());
    assert_eq!(git(r, &["log", "-1", "--format=%s"]).await, "First commit");
}

#[tokio::test]
async fn scopes_rename_delete_and_literal_pathspecs() {
    let dir = init().await;
    let r = dir.path();
    seed(r).await;
    fs::write(r.join("a"), "index\n").unwrap();
    stage(r, &["a".into()], false).await.unwrap();
    fs::write(r.join("a"), "worktree\n").unwrap();
    let s = status(r).await.unwrap();
    assert_eq!(
        (file(&s, "a").index, file(&s, "a").worktree),
        ("modified", "modified")
    );
    let cached = diff(r, "a", true).await.unwrap().text;
    let work = diff(r, "a", false).await.unwrap().text;
    assert!(cached.contains("-before\n+index") && work.contains("-index\n+worktree"));
    assert!(!staged_text(r).await.unwrap().contains("+worktree"));
    assert_eq!(stage(r, &[], true).await.unwrap().files[0].index, "");
    fs::remove_file(r.join("a")).unwrap();
    assert_eq!(status(r).await.unwrap().files[0].worktree, "deleted");
    assert!(diff(r, "a", false).await.unwrap().text.contains("-before"));
    assert_eq!(
        stage(r, &["a".into()], false).await.unwrap().files[0].index,
        "deleted"
    );
    let new = "новое имя";
    fs::write(r.join(new), "before\n").unwrap();
    let s = stage(r, &[], false).await.unwrap();
    assert_eq!(file(&s, new).index, "renamed");
    assert_eq!(file(&s, new).old_path.as_deref(), Some("a"));
    assert!(
        diff(r, new, true)
            .await
            .unwrap()
            .text
            .contains("rename from a")
    );
    let s = stage(r, &[new.into()], true).await.unwrap();
    assert!(s.files.iter().all(|f| f.index.is_empty()));
    for path in ["[a]", "-option"] {
        fs::write(r.join(path), "other").unwrap()
    }
    let s = stage(r, &["[a]".into()], false).await.unwrap();
    assert_eq!(file(&s, "[a]").index, "added");
    assert_eq!(file(&s, "a").index, "");
    assert!(stage(r, &[new.into()], true).await.is_err());
    for path in ["../a", "/a", "C:\\a", "missing", "-option", "nested/../a"] {
        assert!(stage(r, &[new.into(), path.into()], false).await.is_err());
        assert!(diff(r, path, false).await.is_err());
    }
    assert_eq!(file(&status(r).await.unwrap(), new).index, "");
}

#[tokio::test]
async fn recreated_file_keeps_both_scopes() {
    let dir = init().await;
    let r = dir.path();
    seed(r).await;
    fs::remove_file(r.join("a")).unwrap();
    stage(r, &[], false).await.unwrap();
    fs::write(r.join("a"), "recreated").unwrap();
    let s = status(r).await.unwrap();
    assert_eq!(s.files.len(), 1);
    assert_eq!(
        (s.files[0].index, s.files[0].worktree),
        ("deleted", "untracked")
    );
    assert!(diff(r, "a", true).await.unwrap().text.contains("-before"));
    assert!(
        diff(r, "a", false)
            .await
            .unwrap()
            .text
            .contains("+recreated")
    );
}

#[tokio::test]
async fn binary_limits_and_no_external_drivers() {
    let dir = init().await;
    let r = dir.path();
    for data in [b"hi\0there".as_slice(), &[0xff, 0xff]] {
        fs::write(r.join("bin"), data).unwrap();
        assert!(diff(r, "bin", false).await.unwrap().binary);
    }
    fs::write(r.join("bin"), [0, 1, 2]).unwrap();
    stage(r, &[], false).await.unwrap();
    assert!(diff(r, "bin", true).await.unwrap().binary);
    assert!(staged_text(r).await.is_err());
    fs::write(r.join("large"), "я".repeat(LIMIT)).unwrap();
    git(r, &["config", "diff.external", "missing-git-test-diff"]).await;
    git(
        r,
        &[
            "config",
            "diff.example.textconv",
            "missing-git-test-textconv",
        ],
    )
    .await;
    fs::write(r.join(".gitattributes"), "large diff=example\n").unwrap();
    for staged in [false, true] {
        if staged {
            stage(r, &["large".into()], false).await.unwrap();
        }
        let d = diff(r, "large", staged).await.unwrap();
        assert!(!d.binary && d.truncated && d.text.len() <= LIMIT && d.text.contains("+яя"));
    }
    assert_eq!(staged_text(r).await.unwrap().chars().count(), 24000);
}

#[tokio::test]
async fn branches_dirty_switch_and_detached() {
    let dir = init().await;
    let r = dir.path();
    seed(r).await;
    for name in ["", "-x", "bad..name", "@{-1}", "bad name", "main"] {
        assert!(branch(r, name, true).await.is_err())
    }
    assert!(branch(r, "absent", false).await.is_err());
    let s = branch(r, " topic/test ", true).await.unwrap();
    assert!(
        s.branches
            .iter()
            .any(|b| b.current && b.name == "topic/test")
    );
    fs::write(r.join("a"), "change\n").unwrap();
    stage(r, &[], false).await.unwrap();
    commit(r, "Change").await.unwrap();
    branch(r, "main", false).await.unwrap();
    fs::write(r.join("a"), "dirty").unwrap();
    assert!(branch(r, "topic/test", false).await.is_err());
    assert_eq!(fs::read_to_string(r.join("a")).unwrap(), "dirty");
    git(r, &["switch", "--detach", "HEAD"]).await;
    let s = status(r).await.unwrap();
    assert!(s.detached && s.head.is_some() && s.branch.is_none());
    assert!(
        push(r)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("Отсоединённый HEAD")
    );
}

#[tokio::test]
async fn failed_commit_and_hook_keep_index_and_head() {
    let dir = init().await;
    let r = dir.path();
    seed(r).await;
    let head = git(r, &["rev-parse", "HEAD"]).await;
    assert!(commit(r, "Nothing").await.is_err());
    fs::write(r.join("a"), "index").unwrap();
    stage(r, &[], false).await.unwrap();
    for msg in ["  ", "a\0b", &"я".repeat(4001)] {
        assert!(commit(r, msg).await.is_err())
    }
    let hook = r.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\necho 'test-rejected https://user:pass@example.org/' >&2\nexit 1\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let failure = commit(r, "Rejected").await.err().unwrap().to_string();
    assert!(
        failure.contains("test-rejected") && !failure.contains("user:pass"),
        "{failure}"
    );
    assert_eq!(git(r, &["rev-parse", "HEAD"]).await, head);
    assert_eq!(status(r).await.unwrap().files[0].index, "modified");
}

#[tokio::test]
async fn push_tracks_remote_and_rejects_diverged_history() {
    let remote = tempdir().unwrap();
    let url = remote.path().to_str().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]).await;
    let dir = init().await;
    let r = dir.path();
    seed(r).await;
    assert!(push(r).await.is_err());
    git(r, &["remote", "add", "one", url]).await;
    assert_eq!(status(r).await.unwrap().remote.as_deref(), Some("one"));
    git(r, &["remote", "add", "two", url]).await;
    assert!(push(r).await.is_err());
    git(r, &["remote", "add", "origin", url]).await;
    let s = push(r).await.unwrap();
    assert_eq!(s.upstream.as_deref(), Some("origin/main"));
    assert_eq!(s.remote.as_deref(), Some("origin"));
    fs::write(r.join("a"), "new\n").unwrap();
    stage(r, &[], false).await.unwrap();
    assert_eq!(commit(r, "Second").await.unwrap().ahead, 1);
    assert_eq!(push(r).await.unwrap().ahead, 0);
    let other = init().await;
    let o = other.path();
    git(o, &["remote", "add", "shared", url]).await;
    git(o, &["fetch", "shared"]).await;
    git(o, &["switch", "-c", "different", "--track", "shared/main"]).await;
    fs::write(o.join("a"), "remote change").unwrap();
    stage(o, &[], false).await.unwrap();
    commit(o, "Advance remote").await.unwrap();
    push(o).await.unwrap();
    let remote_head = git(o, &["rev-parse", "HEAD"]).await;
    git(r, &["fetch", "origin"]).await;
    assert_eq!(status(r).await.unwrap().behind, 1);
    fs::write(r.join("a"), "local change").unwrap();
    stage(r, &[], false).await.unwrap();
    let s = commit(r, "Diverge").await.unwrap();
    assert_eq!((s.ahead, s.behind), (1, 1));
    assert!(push(r).await.is_err());
    assert_eq!(
        git(remote.path(), &["rev-parse", "main"]).await,
        remote_head
    );
}

#[test]
fn message_is_one_clean_line() {
    for raw in [
        "\n```text\n- **«Fix   tests»**\n```",
        "1. \"Fix tests\"\nmore",
        "* `Fix tests`",
        "“Fix tests”",
        "```Fix tests```",
        "~~~ text\nFix tests\n~~~",
    ] {
        assert_eq!(clean_message(raw).unwrap(), "Fix tests");
    }
    for raw in ["", "  \n", "```\n```", "- \"\""] {
        assert!(clean_message(raw).is_err())
    }
    assert_eq!(clean_message(&"я".repeat(100)).unwrap().chars().count(), 72);
}
