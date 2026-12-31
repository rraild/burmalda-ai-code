use super::{Access, Output, arg, clip, fs};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct Hunk {
    old_start: usize,
    old_count: usize,
    new_count: usize,
    lines: Vec<(char, String)>,
}

struct FilePatch {
    old_path: Option<String>,
    new_path: Option<String>,
    hunks: Vec<Hunk>,
    no_newline: bool,
}

fn hunk_header() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").expect("hunk regex")
    })
}

fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return raw.to_owned();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn header_path(raw: &str, side: char) -> Option<String> {
    let raw = raw.split('\t').next().unwrap_or(raw).trim();
    if raw == "/dev/null" {
        return None;
    }
    let raw = unquote(raw);
    let prefix = format!("{side}/");
    Some(raw.strip_prefix(&prefix).unwrap_or(&raw).to_owned())
}

fn parse(text: &str) -> Result<Vec<FilePatch>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut files = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(old) = line.strip_prefix("--- ") {
            ensure!(
                i + 1 < lines.len() && lines[i + 1].starts_with("+++ "),
                "После строки --- ожидается строка +++"
            );
            let new = lines[i + 1].strip_prefix("+++ ").unwrap_or_default();
            let old_path = header_path(old, 'a');
            let new_path = header_path(new, 'b');
            ensure!(
                old_path.is_some() || new_path.is_some(),
                "В заголовке патча нет пути файла"
            );
            i += 2;
            let mut hunks = Vec::new();
            let mut no_newline = false;
            while i < lines.len() {
                let line = lines[i];
                if line.starts_with("--- ") || line.starts_with("diff --git ") {
                    break;
                }
                if line.starts_with("@@") {
                    let caps = hunk_header()
                        .captures(line)
                        .with_context(|| format!("Некорректный заголовок hunk: {line}"))?;
                    let num = |n: usize| -> Result<usize> {
                        caps.get(n)
                            .map(|m| m.as_str().parse::<usize>())
                            .transpose()
                            .context("Некорректные числа в заголовке hunk")
                            .map(|v| v.unwrap_or(0))
                    };
                    let old_start = num(1)?;
                    let old_count = caps
                        .get(2)
                        .map(|m| m.as_str().parse::<usize>())
                        .transpose()?
                        .unwrap_or(1);
                    let new_count = caps
                        .get(4)
                        .map(|m| m.as_str().parse::<usize>())
                        .transpose()?
                        .unwrap_or(1);
                    i += 1;
                    let mut hunk_lines = Vec::new();
                    let mut seen_old = 0;
                    let mut seen_new = 0;
                    while i < lines.len() {
                        let body = lines[i];
                        if body.starts_with("@@")
                            || body.starts_with("--- ")
                            || body.starts_with("diff --git ")
                        {
                            break;
                        }
                        if let Some(rest) = body.strip_prefix('\\') {
                            ensure!(
                                rest.contains("No newline at end of file"),
                                "Непонятная строка патча: {body}"
                            );
                            if hunk_lines.last().is_some_and(|(kind, _)| *kind != '-') {
                                no_newline = true;
                            }
                            i += 1;
                            continue;
                        }
                        let Some(kind) = body.chars().next() else {
                            // A completely empty line in a patch is an empty context line.
                            hunk_lines.push((' ', String::new()));
                            seen_old += 1;
                            seen_new += 1;
                            i += 1;
                            continue;
                        };
                        let content = body[kind.len_utf8()..].to_owned();
                        match kind {
                            ' ' => {
                                seen_old += 1;
                                seen_new += 1;
                            }
                            '-' => seen_old += 1,
                            '+' => seen_new += 1,
                            _ => bail!("Непонятная строка патча: {body}"),
                        }
                        hunk_lines.push((kind, content));
                        i += 1;
                    }
                    ensure!(
                        seen_old == old_count && seen_new == new_count,
                        "Число строк hunk не совпадает с заголовком (ожидалось −{old_count} +{new_count}, получено −{seen_old} +{seen_new})"
                    );
                    hunks.push(Hunk {
                        old_start,
                        old_count,
                        new_count,
                        lines: hunk_lines,
                    });
                } else if line.starts_with("diff --git ") {
                    break;
                } else if line.starts_with('\\') || line.trim().is_empty() {
                    i += 1;
                } else {
                    bail!("Непонятная строка патча: {line}");
                }
            }
            ensure!(!hunks.is_empty(), "В патче нет изменений (hunk)");
            files.push(FilePatch {
                old_path,
                new_path,
                hunks,
                no_newline,
            });
        } else if line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("old mode ")
            || line.starts_with("new mode ")
            || line.trim().is_empty()
        {
            i += 1;
        } else if line.starts_with("Binary files ") {
            bail!("Бинарные патчи не поддерживаются");
        } else if line.starts_with("rename from ") || line.starts_with("rename to ") {
            bail!("Переименование файлов в патче не поддерживается");
        } else {
            bail!("Непонятная строка патча: {line}");
        }
    }
    Ok(files)
}

fn patch_paths(patch: &str) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for file in parse(patch)? {
        match (&file.old_path, &file.new_path) {
            (Some(old), Some(new)) => {
                ensure!(
                    old == new,
                    "Переименование файлов в патче не поддерживается: {old} → {new}"
                );
                paths.push(new.clone());
            }
            (None, Some(new)) => paths.push(new.clone()),
            (Some(old), None) => paths.push(old.clone()),
            (None, None) => unreachable!(),
        }
    }
    Ok(paths)
}

// Target paths of a patch, used for permission checks and undo journaling.
pub fn paths(patch: &str) -> Result<Vec<String>> {
    patch_paths(patch)
}

// Used by Auto access checks before the patch is allowed without a prompt.
pub fn in_workspace(root: &Path, patch: &str) -> bool {
    let Ok(paths) = patch_paths(patch) else {
        return false;
    };
    !paths.is_empty()
        && paths.iter().all(|path| {
            let Ok(target) = fs::resolve(root, path) else {
                return false;
            };
            let Ok(relative) = target.strip_prefix(root) else {
                return false;
            };
            !relative
                .components()
                .any(|part| super::access::sensitive(part.as_os_str()))
        })
}

fn split_lines(text: &str) -> (Vec<String>, bool) {
    if text.is_empty() {
        return (Vec::new(), false);
    }
    let trailing = text.ends_with('\n');
    let body = if trailing {
        text.strip_suffix('\n').unwrap_or(text)
    } else {
        text
    };
    if body.is_empty() {
        return (Vec::new(), trailing);
    }
    let lines = body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect();
    (lines, trailing)
}

fn apply_hunks(original: &str, patch: &FilePatch, display: &str) -> Result<(String, bool)> {
    let (old_lines, had_trailing) = split_lines(original);
    let crlf = original.contains("\r\n");
    let mut out: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    for hunk in &patch.hunks {
        let target = if hunk.old_count == 0 {
            hunk.old_start
        } else {
            hunk.old_start.saturating_sub(1)
        };
        ensure!(
            target >= cursor && target <= old_lines.len(),
            "{display}: hunk начинается за пределами файла (строка {})",
            hunk.old_start
        );
        out.extend_from_slice(&old_lines[cursor..target]);
        cursor = target;
        for (kind, text) in &hunk.lines {
            match kind {
                ' ' | '-' => {
                    ensure!(
                        old_lines.get(cursor).is_some_and(|line| line == text),
                        "{display}: не совпадает строка {} (ожидалось «{}»)",
                        cursor + 1,
                        text.chars().take(80).collect::<String>()
                    );
                    if *kind == ' ' {
                        out.push(text.clone());
                    }
                    cursor += 1;
                }
                '+' => out.push(text.clone()),
                _ => {}
            }
        }
        let _ = hunk.new_count;
    }
    out.extend_from_slice(&old_lines[cursor..]);
    let trailing =
        !patch.no_newline && (had_trailing || original.is_empty() || old_lines.is_empty());
    let separator = if crlf { "\r\n" } else { "\n" };
    let mut next = out.join(separator);
    if trailing && !out.is_empty() {
        next.push_str(separator);
    } else if trailing && out.is_empty() && !original.is_empty() {
        // A file with only an empty line cannot be represented by split_lines alone;
        // keep it as a single empty line.
        next.push_str(separator);
    }
    Ok((next, trailing))
}

struct Pending {
    path: Option<String>,
    target: PathBuf,
    original: Option<String>,
    next: Option<String>,
    deleted: bool,
}

pub fn apply(root: &Path, args: &Value, stop: &CancellationToken, mode: Access) -> Result<Output> {
    let patch = arg(args, "patch")?;
    let files = parse(patch)?;
    ensure!(!files.is_empty(), "Патч не содержит файлов");
    let mut entries: BTreeMap<String, Pending> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for file in &files {
        let (path, created, deleted) = match (&file.old_path, &file.new_path) {
            (Some(old), Some(new)) => {
                ensure!(
                    old == new,
                    "Переименование файлов в патче не поддерживается: {old} → {new}"
                );
                (new.clone(), false, false)
            }
            (None, Some(new)) => (new.clone(), true, false),
            (Some(old), None) => (old.clone(), false, true),
            (None, None) => unreachable!(),
        };
        let target = fs::target(root, &path, mode)?;
        let key = target.to_string_lossy().to_string();
        if !entries.contains_key(&key) {
            let exists = target.try_exists().context("Не удалось проверить файл")?;
            if created {
                ensure!(!exists, "{path}: файл уже существует");
            } else {
                ensure!(exists, "{path}: файл не существует");
            }
            let original = if exists {
                Some(
                    fs::text(&target)
                        .with_context(|| format!("{path}: не удалось прочитать файл"))?,
                )
            } else {
                None
            };
            order.push(key.clone());
            entries.insert(
                key.clone(),
                Pending {
                    path: Some(path.clone()),
                    target: target.clone(),
                    original,
                    next: None,
                    deleted: false,
                },
            );
        }
        let entry = entries.get_mut(&key).unwrap();
        let original = entry.original.clone().unwrap_or_default();
        let (next, _) = apply_hunks(&original, file, &path)?;
        ensure!(
            next.len() <= 8_388_608 && !next.contains('\0'),
            "{path}: нужен текстовый файл до 8 МиБ"
        );
        if deleted {
            entry.next = None;
            entry.deleted = true;
        } else {
            entry.next = Some(next);
            entry.deleted = false;
        }
    }
    let mut diff_text = String::new();
    let (mut add, mut del) = (0, 0);
    let mut changed = 0;
    for pending in entries.values() {
        let old = pending.original.as_deref().unwrap_or("");
        let new = pending.next.as_deref().unwrap_or("");
        if old == new && !pending.deleted {
            continue;
        }
        changed += 1;
        let path = pending.path.as_deref().unwrap_or_default();
        let diff = TextDiff::configure()
            .timeout(Duration::from_secs(2))
            .diff_lines(old, new);
        for change in diff.iter_all_changes() {
            match change.tag() {
                ChangeTag::Insert => add += 1,
                ChangeTag::Delete => del += 1,
                _ => (),
            }
        }
        if !diff_text.is_empty() {
            diff_text.push('\n');
        }
        diff_text.push_str(
            &diff
                .unified_diff()
                .header(&format!("a/{path}"), &format!("b/{path}"))
                .to_string(),
        );
    }
    ensure!(
        changed > 0 || entries.values().any(|p| p.deleted),
        "Патч ничего не меняет"
    );
    ensure!(!stop.is_cancelled(), "Операция отменена");
    for pending in entries.values() {
        ensure!(!stop.is_cancelled(), "Операция отменена");
        let path = pending.path.as_deref().unwrap_or_default();
        if pending.deleted {
            std::fs::remove_file(&pending.target)?;
            continue;
        }
        let next = pending.next.as_deref().unwrap_or_default();
        let old = pending.original.as_deref().unwrap_or("");
        if pending.original.as_deref() == Some(next) {
            continue;
        }
        let parent = pending.target.parent().context("Укажите путь файла")?;
        std::fs::create_dir_all(parent)?;
        let recheck = fs::target(root, path, mode)?;
        ensure!(recheck == pending.target, "Путь изменился");
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(next.as_bytes())?;
        if pending.original.is_some() {
            tmp.as_file()
                .set_permissions(pending.target.metadata()?.permissions())?;
            ensure!(
                fs::text(&pending.target)? == old,
                "{path}: файл изменён другим процессом"
            );
            tmp.persist(&pending.target)?;
        } else {
            tmp.persist_noclobber(&pending.target)?;
        }
    }
    Ok(Output {
        output: format!("Изменено файлов: {changed} (+{add} −{del})"),
        diff: Some(clip(&diff_text)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn applies_multi_file_patch_create_edit_delete() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(root.join("old.txt"), "bye\n").unwrap();
        let patch = "--- a/src/a.txt\n+++ b/src/a.txt\n@@ -1,3 +1,4 @@\n one\n-two\n+TWO\n+two and a half\n three\n--- /dev/null\n+++ b/src/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n--- a/old.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n";
        let stop = CancellationToken::new();
        let out = apply(&root, &json!({"patch": patch}), &stop, Access::Ask).unwrap();
        assert!(!out.error);
        assert_eq!(
            fs::text(&root.join("src/a.txt")).unwrap(),
            "one\nTWO\ntwo and a half\nthree\n"
        );
        assert_eq!(
            fs::text(&root.join("src/new.txt")).unwrap(),
            "hello\nworld\n"
        );
        assert!(!root.join("old.txt").exists());
        let diff = out.diff.unwrap();
        assert!(diff.contains("a/src/a.txt"), "{diff}");
        assert!(diff.contains("+two and a half"), "{diff}");
        assert!(diff.contains("-bye"), "{diff}");
        assert!(out.output.contains("Изменено файлов: 3"), "{}", out.output);
    }

    #[test]
    fn rejects_mismatched_context_and_bad_paths() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        let stop = CancellationToken::new();
        let bad = "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-two\n+TWO\n";
        let err = apply(&root, &json!({"patch": bad}), &stop, Access::Ask)
            .unwrap_err()
            .to_string();
        assert!(err.contains("не совпадает"), "{err}");
        assert_eq!(fs::text(&root.join("a.txt")).unwrap(), "one\n");
        let escape = "--- /dev/null\n+++ b/../outside.txt\n@@ -0,0 +1 @@\n+x\n";
        assert!(apply(&root, &json!({"patch": escape}), &stop, Access::Ask).is_err());
        let sensitive = "--- a/.env\n+++ b/.env\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(!in_workspace(&root, sensitive));
        assert!(in_workspace(
            &root,
            "--- /dev/null\n+++ b/ok.txt\n@@ -0,0 +1 @@\n+x\n"
        ));
    }

    #[test]
    fn preserves_no_newline_and_crlf() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        std::fs::write(root.join("crlf.txt"), "a\r\nb\r\n").unwrap();
        let stop = CancellationToken::new();
        let patch = "--- a/crlf.txt\n+++ b/crlf.txt\n@@ -1,2 +1,2 @@\n a\n-b\n+c\n";
        apply(&root, &json!({"patch": patch}), &stop, Access::Ask).unwrap();
        assert_eq!(fs::text(&root.join("crlf.txt")).unwrap(), "a\r\nc\r\n");
        let patch = "--- /dev/null\n+++ b/nonl.txt\n@@ -0,0 +1,2 @@\n+x\n+y\n\\ No newline at end of file\n";
        apply(&root, &json!({"patch": patch}), &stop, Access::Ask).unwrap();
        assert_eq!(fs::text(&root.join("nonl.txt")).unwrap(), "x\ny");
    }

    #[test]
    fn rejects_renames_and_empty_patch() {
        assert!(parse("diff --git a/a b/b\nrename from a\nrename to b\n").is_err());
        assert!(parse("").unwrap().is_empty());
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        let stop = CancellationToken::new();
        assert!(apply(&root, &json!({"patch": "just text"}), &stop, Access::Ask).is_err());
    }
}
