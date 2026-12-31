use super::{Access, access, fs};
use anyhow::{Context, Result, ensure};
use globset::Glob;
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde_json::Value;
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub fn search(
    root: &Path,
    name: &str,
    args: &Value,
    stop: &CancellationToken,
    mode: Access,
) -> Result<String> {
    let base = fs::target(root, args["path"].as_str().unwrap_or("."), mode)?;
    ensure!(base.exists(), "Указанный путь не существует");
    let listing = name == "list_dir";
    ensure!(!listing || base.is_dir(), "Укажите каталог");
    let pat = args["pattern"].as_str().unwrap_or_default();
    ensure!(listing || !pat.is_empty(), "Не указан pattern");
    let include = if name == "glob" {
        Some(pat)
    } else {
        args["include"].as_str()
    };
    let glob = include
        .map(Glob::new)
        .transpose()
        .context("Некорректная маска")?
        .map(|g| g.compile_matcher());
    let pattern = if args["literal"] == true {
        regex::escape(pat)
    } else {
        pat.to_owned()
    };
    let re = if name == "grep" {
        Some(
            RegexBuilder::new(&pattern)
                .case_insensitive(args["case_insensitive"] == true)
                .build()
                .context("Некорректное регулярное выражение")?,
        )
    } else {
        None
    };
    let mut walker = WalkBuilder::new(&base);
    walker
        .require_git(false)
        .hidden(false)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |d| {
            (mode != Access::Auto || !access::sensitive(d.file_name()))
                && d.file_name() != ".git"
                && (listing || d.file_name() != "node_modules")
        });
    if listing {
        walker.max_depth(Some(
            args["depth"].as_u64().unwrap_or(1).clamp(1, 64) as usize
        ));
    }
    let mut rows = Vec::new();
    let max = if listing { 2000 } else { 200 };
    'files: for entry in walker.build() {
        ensure!(!stop.is_cancelled(), "Операция отменена");
        let e = entry?;
        if e.depth() == 0 && base.is_dir() {
            continue;
        }
        let p = e.path();
        let rel = p
            .strip_prefix(root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/");
        let Some(kind) = e.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if listing {
            rows.push(format!("{rel}{}", if kind.is_dir() { "/" } else { "" }));
        } else if kind.is_file() {
            if glob.as_ref().is_some_and(|g| {
                !g.is_match(&rel)
                    && !g.is_match(p.strip_prefix(&base).unwrap_or(p))
                    && !g.is_match(e.file_name())
            }) {
                continue;
            }
            if let Some(re) = &re {
                let Ok(file) = fs::text(&fs::target(root, &rel, mode)?) else {
                    continue;
                };
                for (i, line) in file.lines().enumerate() {
                    if re.is_match(line) {
                        rows.push(format!(
                            "{rel}:{}: {}",
                            i + 1,
                            line.chars().take(600).collect::<String>()
                        ));
                    }
                    if rows.len() >= max {
                        break 'files;
                    }
                }
            } else {
                rows.push(rel)
            }
        }
        if rows.len() >= max {
            break;
        }
    }
    if rows.len() >= max {
        rows.push("… достигнут лимит результатов".into())
    }
    if rows.is_empty() {
        return Ok("Ничего не найдено".into());
    }
    Ok(rows.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn respects_ignore_rules_and_literal_search() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        for name in ["ignored.rs", "a.rs", "a.txt"] {
            std::fs::write(root.join(name), "a\nTest(").unwrap()
        }
        std::fs::write(root.join(".gitignore"), "ignored.rs\n").unwrap();
        let a = json!({"pattern":"test(","case_insensitive":true,"literal":true,"include":"*.rs"});
        assert_eq!(
            search(&root, "grep", &a, &CancellationToken::new(), Access::Auto).unwrap(),
            "a.rs:2: Test("
        );
    }
}
