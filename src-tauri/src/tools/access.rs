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

#[test]
fn mcp_always_requires_approval_unless_full() {
    for access in [Access::Ask, Access::Auto, Access::Full] {
        assert_eq!(
            access.permits(
                Path::new("."),
                "mcp__x__y",
                &serde_json::json!({"readOnlyHint":true})
            ),
            access == Access::Full
        );
    }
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
        // Meta tools never touch files or the network: skill reads bundled
        // instructions, todos only change this chat's plan, question asks the
        // user for a decision. task delegates to a child agent whose own tool
        // calls are checked individually. None of them needs a prompt here.
        if matches!(
            name,
            "skill" | "todoread" | "todowrite" | "question" | "task"
        ) {
            return true;
        }
        match self {
            Self::Ask => false,
            Self::Full => true,
            Self::Auto => match name {
                "bash" => {
                    let cwd_ok = match args.get("cwd").and_then(Value::as_str) {
                        None | Some("") => true,
                        Some(cwd) => fs::resolve(root, cwd).is_ok_and(|target| {
                            target.is_dir()
                                && target.strip_prefix(root).is_ok_and(|relative| {
                                    !relative
                                        .components()
                                        .any(|part| sensitive(part.as_os_str()))
                                })
                        }),
                    };
                    let env_ok = args
                        .get("env")
                        .is_none_or(|v| v.is_null() || v.as_object().is_some_and(|m| m.is_empty()));
                    cwd_ok && env_ok && args["command"].as_str().is_some_and(read_only)
                }
                "apply_patch" => args["patch"]
                    .as_str()
                    .is_some_and(|patch| super::patch::in_workspace(root, patch)),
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
        // Read-only commands may use cwd inside the project, but never env or
        // an escape; patches are allowed only for safe paths in the project.
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert!(Access::Auto.permits(&root, "bash", &json!({"command":"pwd","cwd":"src"})));
        assert!(!Access::Auto.permits(&root, "bash", &json!({"command":"pwd","cwd":".."})));
        assert!(!Access::Auto.permits(&root, "bash", &json!({"command":"pwd","env":{"X":"1"}})));
        let patch = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(Access::Auto.permits(&root, "apply_patch", &json!({"patch":patch})));
        let secret = "--- a/.env\n+++ b/.env\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(!Access::Auto.permits(&root, "apply_patch", &json!({"patch":secret})));
        assert!(!Access::Ask.permits(&root, "apply_patch", &json!({"patch":patch})));
        let fetch = json!({"url":"https://example.com"});
        assert!(!Access::Auto.permits(&root, "webfetch", &fetch));
        assert!(!Access::Ask.permits(&root, "webfetch", &fetch));
        assert!(Access::Full.permits(&root, "webfetch", &fetch));
        let todo = json!({"todos":[{"content":"a","status":"pending"}]});
        let question = json!({"questions":[{"question":"q","options":["a","b"]}]});
        let task = json!({"description":"a","prompt":"b"});
        for name in ["skill", "todoread", "todowrite", "question", "task"] {
            let args = if name == "todowrite" {
                &todo
            } else if name == "question" {
                &question
            } else if name == "task" {
                &task
            } else {
                &json!({"name":"review"})
            };
            for access in [Access::Ask, Access::Auto, Access::Full] {
                assert!(access.permits(&root, name, args), "{name}");
            }
        }
    }
}
