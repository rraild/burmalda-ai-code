//! Private NSIS helper. NSIS strings are too short for many Windows PATHs.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
fn edit_path(path: &str, bin: &str, install: bool) -> Option<String> {
    let mut parts: Vec<_> = path.split(';').collect();
    let index = parts.iter().position(|entry| {
        entry
            .trim()
            .trim_matches('"')
            .trim_end_matches('\\')
            .to_lowercase()
            == bin.to_lowercase()
    });
    match (install, index) {
        (true, None) if path.is_empty() => Some(bin.into()),
        (true, None) => Some(format!("{bin};{path}")),
        (false, Some(i)) => {
            parts.remove(i);
            Some(parts.join(";"))
        }
        _ => None,
    }
}

#[cfg(windows)]
fn main() -> anyhow::Result<std::process::ExitCode> {
    use anyhow::{bail, ensure};
    use windows_registry::{CURRENT_USER, Type};
    let args: Vec<_> = std::env::args().collect();
    ensure!(args.len() == 3 && matches!(args[1].as_str(), "add" | "remove"));
    let bin = &args[2];
    ensure!(std::path::Path::new(bin).is_absolute() && !bin.contains(';'));
    let key = CURRENT_USER.create("Environment")?;
    let (ty, path) = match key.get_value("Path") {
        Ok(value) => (value.ty(), String::try_from(value)?),
        // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND). Never mask other read errors.
        Err(e) if e.code().0 as u32 == 0x80070002 => (Type::ExpandString, String::new()),
        Err(e) => return Err(e.into()),
    };
    let Some(updated) = edit_path(&path, bin, args[1] == "add") else {
        return Ok(2.into()); // Unchanged: don't claim a pre-existing entry.
    };
    ensure!(updated.encode_utf16().count() < 32767);
    match ty {
        Type::String => key.set_string("Path", updated)?,
        Type::ExpandString => key.set_expand_string("Path", updated)?,
        _ => bail!("Unsupported Path type"),
    }
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(not(windows))]
fn main() {}

#[test]
fn keeps_other_entries_and_does_not_expand_or_truncate() {
    let bin = r"C:\Burmalda AI Code\bin";
    let old = format!(
        r"%LOCALAPPDATA%\Programs\Burmalda CLI;;{}",
        r"C:\данные;".repeat(300)
    );
    let new = edit_path(&old, bin, true).unwrap();
    assert_eq!(new, format!("{bin};{old}"));
    assert_eq!(edit_path(&new, bin, true), None);
    assert_eq!(edit_path(&new, bin, false), Some(old));
}

#[test]
fn matches_only_whole_entries() {
    let bin = r"C:\app\bin";
    assert_eq!(edit_path("", bin, true).as_deref(), Some(bin));
    assert_eq!(edit_path(bin, bin, false).as_deref(), Some(""));
    assert_eq!(edit_path(r#"a;"C:\APP\bin\";b"#, bin, true), None);
    assert_eq!(edit_path(r"C:\app\binary", bin, false), None);
}
