use crate::error::{Result, err};
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

pub const MAX_FILES: usize = 8;
pub const MAX_FILE_BYTES: usize = 128 * 1024;
pub const MAX_TOTAL_BYTES: usize = 256 * 1024;
const MAX_FILES_LIST: usize = 5000;

fn mention_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:^|\s)@(?:"([^"]+)"|([^\s@]+))"#).expect("валидное выражение")
    })
}

// Extracts `@path` and `@"path with spaces"` mentions from message text.
// A mention starts the message or follows whitespace, so e-mail addresses and
// other `@` inside words are ignored; a token directly followed by `@` is an
// e-mail local part and is skipped as well.
pub fn parse(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for capture in mention_re().captures_iter(text) {
        let quoted = capture.get(1);
        let whole = capture.get(0).map(|m| m.end()).unwrap_or(text.len());
        if text[whole..].starts_with('@') {
            continue;
        }
        let value = match quoted {
            Some(m) => m.as_str().trim().to_owned(),
            None => capture
                .get(2)
                .map(|m| m.as_str())
                .unwrap_or_default()
                .trim_end_matches(|c: char| {
                    matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>')
                })
                .to_owned(),
        };
        if value.is_empty() {
            continue;
        }
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

// Resolves a mention inside the workspace root. Absolute paths, `..` escapes
// and symlinks pointing outside the folder are rejected.
pub fn resolve(root: &Path, mention: &str) -> Option<(String, PathBuf)> {
    let relative = mention.trim().replace('\\', "/");
    if relative.is_empty() {
        return None;
    }
    let candidate = Path::new(&relative);
    if candidate.is_absolute()
        || candidate.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return None;
    }
    let root = dunce::canonicalize(root).ok()?;
    let path = dunce::canonicalize(root.join(candidate)).ok()?;
    if !path.starts_with(&root) || !path.is_file() {
        return None;
    }
    let relative = path
        .strip_prefix(&root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some((relative, path))
}

fn read_mention(path: &Path, limit: usize) -> Option<(String, bool, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len();
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let truncated = bytes.len() > limit || size > limit as u64;
    if bytes.len() > limit {
        bytes.truncate(limit);
    }
    // A read limit can split a multi-byte UTF-8 character; keep the valid prefix.
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let valid = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid);
            String::from_utf8_lossy(&bytes).into_owned()
        }
    };
    Some((text, truncated, size))
}

// Builds stored `file` parts for every valid mention in the message text.
// Files outside the workspace, binary files and missing files are skipped;
// large files are truncated so one mention cannot flood the context.
pub fn file_parts(root: &Path, text: &str) -> Vec<Value> {
    let mut parts = Vec::new();
    let mut total = 0usize;
    for mention in parse(text) {
        if parts.len() >= MAX_FILES || total >= MAX_TOTAL_BYTES {
            break;
        }
        let Some((relative, path)) = resolve(root, &mention) else {
            continue;
        };
        let limit = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total);
        let Some((content, truncated, size)) = read_mention(&path, limit) else {
            continue;
        };
        total += content.len();
        parts.push(json!({
            "type": "file",
            "path": relative,
            "content": content,
            "truncated": truncated,
            "size": size,
        }));
    }
    parts
}

// Lists files for `@` autocomplete: relative paths with `/`, sorted, ignoring
// hidden files, `.gitignore` rules, `node_modules` and `.git`.
pub fn workspace_files(root: &Path) -> Result<Vec<String>> {
    let root = dunce::canonicalize(root).map_err(|_| err("Папка проекта недоступна"))?;
    if !root.is_dir() {
        return Err(err("Папка проекта недоступна"));
    }
    let mut builder = WalkBuilder::new(&root);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !(entry.file_type().is_some_and(|kind| kind.is_dir())
                && matches!(name.as_ref(), "node_modules" | ".git"))
        });
    let mut files = Vec::new();
    for entry in builder.build() {
        let Ok(entry) = entry else {
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(&root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if relative.is_empty() || relative.starts_with(".git/") {
            continue;
        }
        files.push(relative);
        if files.len() >= MAX_FILES_LIST {
            break;
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mentions_and_ignores_emails_and_duplicates() {
        let parsed = parse(
            "Посмотри @src/main.rs и @src/main.rs, а также @\"my notes.txt\". \
             Почта user@example.com и @user@example.com, путь @../secret.txt, \
             и ещё @lib.rs.",
        );
        assert_eq!(
            parsed,
            vec!["src/main.rs", "my notes.txt", "../secret.txt", "lib.rs"]
        );
        assert!(parse("без упоминаний").is_empty());
        assert_eq!(parse("@a @b\n@c"), vec!["a", "b", "c"]);
    }

    #[test]
    fn builds_file_parts_inside_workspace_with_limits() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(project.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(project.join("my notes.txt"), "hello").unwrap();
        std::fs::write(project.join("binary.bin"), [0u8, 1, 2, 3]).unwrap();
        std::fs::write(project.join("big.txt"), "a".repeat(MAX_FILE_BYTES + 500)).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        let text = "Смотри @src/main.rs, @\"my notes.txt\", @../outside/secret.txt, \
                    @binary.bin, @missing.txt, @big.txt и @C:/Windows/win.ini";
        let parts = file_parts(&project, text);
        let paths: Vec<&str> = parts
            .iter()
            .map(|part| part["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, vec!["src/main.rs", "my notes.txt", "big.txt"]);
        assert_eq!(parts[0]["content"], "fn main() {}\n");
        assert_eq!(parts[0]["truncated"], false);
        assert_eq!(parts[1]["content"], "hello");
        let big = &parts[2];
        assert_eq!(big["truncated"], true);
        assert_eq!(big["content"].as_str().unwrap().len(), MAX_FILE_BYTES);
        assert_eq!(big["size"].as_u64().unwrap(), (MAX_FILE_BYTES + 500) as u64);
        assert!(parts.iter().all(|part| part["type"] == "file"));
    }

    #[test]
    fn caps_the_number_of_mentioned_files() {
        let root = tempfile::tempdir().unwrap();
        let mut text = String::new();
        for index in 0..(MAX_FILES + 3) {
            let name = format!("f{index}.txt");
            std::fs::write(root.path().join(&name), "x").unwrap();
            text.push_str(&format!("@{name} "));
        }
        let parts = file_parts(root.path(), &text);
        assert_eq!(parts.len(), MAX_FILES);
    }

    #[test]
    fn workspace_files_honors_ignores_and_skips_bulk_directories() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        std::fs::create_dir_all(root.path().join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.path().join(".git")).unwrap();
        std::fs::create_dir_all(root.path().join(".burmalda/commands")).unwrap();
        std::fs::write(root.path().join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.path().join("README.md"), "# readme").unwrap();
        std::fs::write(root.path().join("ignored.log"), "log").unwrap();
        std::fs::write(root.path().join(".hidden.txt"), "hidden").unwrap();
        std::fs::write(root.path().join(".gitignore"), "ignored.log\n").unwrap();
        std::fs::write(root.path().join("node_modules/pkg/index.js"), "x").unwrap();
        std::fs::write(root.path().join(".git/config"), "x").unwrap();
        std::fs::write(root.path().join(".burmalda/commands/x.md"), "x").unwrap();
        let files = workspace_files(root.path()).unwrap();
        assert_eq!(files, vec!["README.md", "src/main.rs"]);
    }

    #[test]
    fn resolves_only_paths_inside_workspace() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("p");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("a.txt"), "a").unwrap();
        assert_eq!(
            resolve(&project, "a.txt").map(|(rel, _)| rel),
            Some("a.txt".to_owned())
        );
        assert!(resolve(&project, "../a.txt").is_none());
        assert!(resolve(&project, "C:/Windows/win.ini").is_none());
        assert!(resolve(&project, "/etc/passwd").is_none());
        assert!(resolve(&project, "missing.txt").is_none());
        let absolute: PathBuf = project.join("a.txt");
        assert!(resolve(&project, absolute.to_str().unwrap()).is_none());
    }
}
