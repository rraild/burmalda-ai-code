use super::fs;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    Ask,
    Auto,
    Full,
}

// Accept only entire, literal commands. Never test a prefix, strip punctuation,
// expand arguments or pass an unvalidated suffix through the shell.
fn read_only(line: &str) -> bool {
    matches!(
        line,
        "pwd" | "ls" | "dir" | "Get-Location" | "Get-ChildItem" | "Get-ChildItem -Force"
    ) || cfg!(unix) && matches!(line, "ls -a" | "ls -l" | "ls -la")
}

pub fn sensitive(part: &std::ffi::OsStr) -> bool {
    let s = part.to_string_lossy().to_ascii_lowercase();
    matches!(
        s.as_str(),
        ".git"
            | ".ssh"
            | ".npmrc"
            | ".cargo"
            | ".vscode"
            | ".github"
            | ".husky"
            | ".idea"
            | ".env"
            | "id_rsa"
            | "id_ed25519"
    ) || s.starts_with(".env.")
        || s.ends_with(".pem")
        || s.ends_with(".key")
}

impl Access {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Auto => "auto",
            Self::Full => "full",
        }
    }
    pub fn from_db(s: &str) -> Self {
        match s {
            "auto" => Self::Auto,
            "full" => Self::Full,
            _ => Self::Ask,
        }
    }
    pub fn permits(self, root: &Path, name: &str, args: &Value) -> bool {
        match self {
            Self::Ask => false,
            Self::Full => true,
            Self::Auto => match name {
                "bash" => args["command"].as_str().is_some_and(read_only),
                "read_file" | "write_file" | "edit_file" | "list_dir" | "glob" | "grep" => {
                    let path = args["path"].as_str().unwrap_or(".");
                    let Ok(target) = fs::resolve(root, path) else {
                        return false;
                    };
                    let Ok(relative) = target.strip_prefix(root) else {
                        return false;
                    };
                    !relative
                        .components()
                        .any(|part| sensitive(part.as_os_str()))
                }
                _ => false,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Deny,
    Allow,
    Always,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn permissions_are_closed_by_default() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        for cmd in ["ls", "pwd", "Get-ChildItem"] {
            let args = json!({"command":cmd});
            assert!(Access::Auto.permits(&root, "bash", &args));
            assert!(!Access::Ask.permits(&root, "bash", &args));
        }
        for cmd in [
            "ls; rm a",
            "pwd\nrm a",
            "ls > out",
            "echo $(pwd)",
            "ls | more",
            "dir ..",
            "git push",
            "curl localhost",
            "npm install",
            "unknown",
        ] {
            let args = json!({"command":cmd});
            assert!(!Access::Auto.permits(&root, "bash", &args));
            assert!(Access::Full.permits(&root, "bash", &args));
        }
        for name in [
            "read_file",
            "write_file",
            "edit_file",
            "list_dir",
            "glob",
            "grep",
        ] {
            let args = json!({"path":"src/main.rs"});
            assert!(Access::Auto.permits(&root, name, &args));
            assert!(!Access::Ask.permits(&root, name, &args));
            for path in ["../secret", ".GiT/hooks/pre-commit", ".env.local"] {
                assert!(!Access::Auto.permits(&root, name, &json!({"path":path})));
            }
        }
    }
}
