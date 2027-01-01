use super::{Access, Output, arg, fs};
use anyhow::{Result, ensure};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};
use std::{io::Write, path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

pub fn change(
    root: &Path,
    name: &str,
    args: &Value,
    stop: &CancellationToken,
    mode: Access,
) -> Result<Output> {
    let path = arg(args, "path")?;
    let p = fs::target(root, path, mode)?;
    let exists = p.try_exists()?;
    let old = if exists { fs::text(&p)? } else { String::new() };
    let next = if name == "edit_file" {
        ensure!(exists, "Файл не существует");
        let from = arg(args, "old_string")?;
        let to = arg(args, "new_string")?;
        ensure!(!from.is_empty(), "Пустой фрагмент для поиска");
        let hits = old.matches(from).count();
        ensure!(hits != 0, "Фрагмент не найден");
        ensure!(
            hits == 1 || args["replace_all"] == true,
            "Несколько совпадений, уточни контекст"
        );
        ensure!(
            old.len() - hits * from.len() + hits.saturating_mul(to.len()).min(9_000_000)
                <= 8_388_608,
            "Результат больше 8 МиБ"
        );
        old.replace(from, to)
    } else {
        arg(args, "content")?.to_owned()
    };
    ensure!(
        next.len() <= 8_388_608 && !next.contains('\0'),
        "Нужен текстовый файл до 8 МиБ"
    );
    let diff = TextDiff::configure()
        .timeout(Duration::from_secs(2))
        .diff_lines(&old, &next);
    let (mut add, mut del) = (0, 0);
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => add += 1,
            ChangeTag::Delete => del += 1,
            _ => (),
        }
    }
    let unified = diff
        .unified_diff()
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    ensure!(!stop.is_cancelled(), "Операция отменена");
    let parent = p
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Укажите путь файла"))?;
    std::fs::create_dir_all(parent)?;
    ensure!(fs::target(root, path, mode)? == p, "Путь изменился");
    // Replace the directory entry atomically, without modifying other hard links.
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(next.as_bytes())?;
    if exists {
        tmp.as_file().set_permissions(p.metadata()?.permissions())?;
        ensure!(fs::text(&p)? == old, "Файл изменён другим процессом")
    }
    ensure!(!stop.is_cancelled(), "Операция отменена");
    if exists {
        tmp.persist(&p)?;
    } else {
        tmp.persist_noclobber(&p)?;
    }
    Ok(Output {
        output: format!("Записано {} байт (+{add} −{del})", next.len()),
        diff: Some(super::clip(&unified)),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn precise_edit_and_diff() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        let stop = CancellationToken::new();
        let path = "src/file";
        change(
            &root,
            "write_file",
            &json!({"path":path,"content":"a\na\n"}),
            &stop,
            Access::Ask,
        )
        .unwrap();
        let mut args = json!({"path":path,"old_string":"a","new_string":"б"});
        assert!(change(&root, "edit_file", &args, &stop, Access::Ask).is_err());
        args["replace_all"] = json!(true);
        let out = change(&root, "edit_file", &args, &stop, Access::Ask).unwrap();
        assert!(out.diff.unwrap().contains("+б"));
        assert_eq!(fs::text(&root.join(path)).unwrap(), "б\nб\n");
        assert!(change(&root, "edit_file", &args, &stop, Access::Ask).is_err());
    }
}
