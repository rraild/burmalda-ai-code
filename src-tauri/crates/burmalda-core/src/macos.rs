use crate::{Error, Result, db::Db};
use std::{
    env,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tokio::process::Command;

// Finder does not load the user's shell profile. Keep the inherited PATH first,
// and let explicit per-command or MCP environment settings override it.
pub(crate) fn tool_path(command: &mut Command) {
    let current = env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let mut paths: Vec<_> = env::split_paths(&current).collect();
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let dir = PathBuf::from(dir);
        if dir.is_dir() && !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    if let Ok(path) = env::join_paths(paths) {
        command.env("PATH", path);
    }
}

// Declining macOS Files and Folders access must not prevent opening the app.
// Never redirect a caller's custom documents directory or change existing chats.
pub(crate) fn fallback_workspace(
    db: &Db,
    documents: &Path,
    error: Error,
) -> Result<(String, PathBuf)> {
    if matches!(&error, Error::Io(e) if e.kind() == ErrorKind::PermissionDenied)
        && dirs::document_dir().as_deref() == Some(documents)
        && let Some(home) = dirs::home_dir()
    {
        return db.ensure_default_workspace(&home.join("Burmalda AI Code"));
    }
    Err(error)
}
