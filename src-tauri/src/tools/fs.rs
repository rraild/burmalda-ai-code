use super::access::{Access, sensitive};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

pub fn target(root: &Path, path: &str, mode: Access) -> Result<PathBuf> {
    if mode == Access::Full {
        let p = std::path::absolute(root.join(path))?;
        return if p.exists() {
            Ok(dunce::canonicalize(p)?)
        } else {
            Ok(p)
        };
    }
    let p = resolve(root, path)?;
    if mode == Access::Auto {
        ensure!(
            !p.strip_prefix(root)?.iter().any(sensitive),
            "Нужен запрос разрешения"
        );
    }
    Ok(p)
}

// The root is canonicalized once, before the first model request. Check each existing
// ancestor separately so even a missing leaf below a junction cannot leave the root.
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf> {
    let mut p = root.to_owned();
    for component in Path::new(path).components() {
        let part = match component {
            Component::CurDir => continue,
            Component::Normal(part) => part,
            _ => bail!("Путь вне workspace"),
        };
        #[cfg(windows)]
        {
            let s = part.to_string_lossy();
            ensure!(
                !s.contains(':') && !s.ends_with([' ', '.']),
                "Недопустимый путь Windows"
            );
        }
        p.push(part);
        match p.symlink_metadata() {
            Ok(_) => {
                p = dunce::canonicalize(&p).context("Не удалось разрешить путь")?;
                ensure!(p.starts_with(root), "Путь вне workspace")
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(p)
}

pub fn text(p: &Path) -> Result<String> {
    ensure!(p.is_file(), "Файл не существует или это каталог");
    let mut bytes = Vec::new();
    fs::File::open(p)?.take(8_388_609).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 8_388_608, "Файл больше 8 МиБ");
    ensure!(!bytes.contains(&0), "Бинарный файл");
    String::from_utf8(bytes).context("Бинарный файл или кодировка не UTF-8")
}

pub fn read(p: &Path, offset: usize, limit: usize) -> Result<String> {
    let data = text(p)?;
    let mut out = String::new();
    for (n, s) in data.lines().enumerate().skip(offset.saturating_sub(1)) {
        if n >= offset.saturating_sub(1).saturating_add(limit) || out.len() >= 100_000 {
            out.push_str("… вывод обрезан");
            break;
        }
        out.push_str(&format!("{}: {s}\n", n + 1));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn outside_requires_full() {
        let tmp = tempfile::tempdir().unwrap();
        let dst = tmp.path().join("external");
        let root = tmp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(&dst, "ok").unwrap();
        for path in [dst.to_str().unwrap(), "../external"] {
            assert!(target(&root, path, Access::Auto).is_err());
            assert!(target(&root, path, Access::Ask).is_err());
            assert_eq!(
                target(&root, path, Access::Full).unwrap(),
                dunce::canonicalize(&dst).unwrap()
            );
        }
    }
    use super::*;
    #[test]
    fn rejects_escapes_and_binary() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        assert!(resolve(&root, "sub/../../outside").is_err());
        assert!(resolve(&root, root.to_str().unwrap()).is_err());
        let p = resolve(&root, "a").unwrap();
        fs::write(&p, b"x\0").unwrap();
        assert!(text(&p).is_err());
        fs::write(&p, "one\ntwo\nthree").unwrap();
        assert_eq!(read(&p, 2, 1).unwrap(), "2: two\n… вывод обрезан");
    }
}
