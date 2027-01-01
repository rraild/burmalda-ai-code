use super::process::{self, READ, read};
use crate::error::{Result, err};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    pub repo: bool,
    pub root: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub has_commits: bool,
    pub remote: Option<String>,
    pub branches: Vec<GitBranch>,
    pub files: Vec<GitFile>,
    #[serde(skip)]
    pub upstream_ref: Option<String>,
    #[serde(skip)]
    pub remote_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBranch {
    pub name: String,
    pub current: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub index: &'static str,
    pub worktree: &'static str,
}

pub async fn discover(folder: &Path) -> Result<Option<PathBuf>> {
    let action = "определить корень репозитория";
    let out = process::run(
        folder,
        &["rev-parse", "--show-toplevel"],
        READ,
        32768,
        action,
    )
    .await?;
    if out.status.code() == Some(128) && out.not_repo() {
        return Ok(None);
    }
    let s = out.checked(action)?.text()?;
    let path = PathBuf::from(s.trim_end_matches(['\r', '\n']));
    if !path.is_absolute() {
        return Err(err("Git вернул неверный путь к репозиторию"));
    }
    Ok(Some(path))
}

fn code(c: u8, staged: bool) -> &'static str {
    match c {
        b'.' => "",
        b'D' => "deleted",
        b'A' if staged => "added",
        b'R' if staged => "renamed",
        b'C' if staged => "copied",
        b'U' => "conflicted",
        _ => "modified",
    }
}

// Porcelain v2 uses fixed metadata fields and an unquoted, NUL-terminated
// path. A rename/copy consumes one extra record containing the original path.
fn parse(raw: &str) -> Result<GitStatus> {
    let mut s = GitStatus {
        repo: true,
        ..Default::default()
    };
    // Git reports a staged deletion followed by a recreated file as two
    // separate records. Keep one path with both selectable scopes.
    let mut deletions = std::collections::HashMap::<&str, usize>::new();
    let mut entries = raw.split_terminator('\0');
    let invalid = || err("Не удалось разобрать статус Git");
    while let Some(line) = entries.next() {
        if let Some(oid) = line.strip_prefix("# branch.oid ") {
            if oid != "(initial)" {
                s.has_commits = true;
                s.head = Some(oid.chars().take(7).collect());
            }
        } else if let Some(branch) = line.strip_prefix("# branch.head ") {
            s.detached = branch == "(detached)";
            if !s.detached {
                s.branch = Some(branch.into())
            }
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            let (a, b) = ab.split_once(' ').ok_or_else(invalid)?;
            s.ahead = a.trim_start_matches('+').parse().map_err(|_| invalid())?;
            s.behind = b.trim_start_matches('-').parse().map_err(|_| invalid())?;
        } else if let Some(path) = line.strip_prefix("? ") {
            if let Some(index) = deletions.remove(path) {
                s.files[index].worktree = "untracked";
                continue;
            }
            s.files.push(GitFile {
                path: path.to_owned(),
                old_path: None,
                index: "",
                worktree: "untracked",
            });
        } else if !line.starts_with('#') {
            let kind = *line.as_bytes().first().ok_or_else(invalid)?;
            let n = match kind {
                b'1' => 9,
                b'2' => 10,
                b'u' => 11,
                _ => return Err(invalid()),
            };
            let fields: Vec<_> = line.splitn(n, ' ').collect();
            if fields.len() != n || fields[1].len() != 2 {
                return Err(invalid());
            }
            let xy = fields[1].as_bytes();
            let conflict = kind == b'u';
            if !conflict && xy[0] == b'D' {
                deletions.insert(fields[n - 1], s.files.len());
            }
            s.files.push(GitFile {
                path: fields[n - 1].into(),
                old_path: if kind == b'2' {
                    Some(entries.next().ok_or_else(invalid)?.into())
                } else {
                    None
                },
                index: if conflict {
                    "conflicted"
                } else {
                    code(xy[0], true)
                },
                worktree: if conflict {
                    "conflicted"
                } else {
                    code(xy[1], false)
                },
            });
        }
    }
    Ok(s)
}

pub async fn changes(root: &Path) -> Result<GitStatus> {
    let data = read(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--ahead-behind",
            "--untracked-files=all",
            "--find-renames",
        ],
        "прочитать статус Git",
    )
    .await?;
    parse(&data)
}

pub async fn status(root: &Path) -> Result<GitStatus> {
    let (mut s, refs, remotes) = tokio::try_join!(
        changes(root),
        read(
            root,
            &[
                "for-each-ref",
                "--format=%(refname:strip=2)%00%(upstream:short)%00%(upstream:remotename)%00%(upstream:remoteref)",
                "refs/heads"
            ],
            "получить ветки"
        ),
        read(root, &["remote"], "получить список удалённых репозиториев")
    )?;
    s.root = Some(root.to_string_lossy().into_owned());
    if !s.has_commits {
        let branch = read(
            root,
            &["symbolic-ref", "--short", "HEAD"],
            "определить начальную ветку",
        )
        .await?;
        s.branch = Some(branch.trim_end().into());
        s.ahead = 0;
        s.behind = 0;
    }
    for line in refs.lines() {
        let mut f = line.split('\0');
        let name = f.next().unwrap_or_default();
        let current = s.branch.as_deref() == Some(name);
        if current && s.has_commits {
            let mut field = || f.next().filter(|v| !v.is_empty()).map(str::to_owned);
            s.upstream = field();
            s.remote = field();
            s.upstream_ref = field();
        }
        s.branches.push(GitBranch {
            name: name.into(),
            current,
        });
    }
    let names: Vec<_> = remotes.lines().filter(|line| !line.is_empty()).collect();
    s.remote_count = names.len();
    if s.remote.is_none() && s.upstream.is_none() {
        s.remote = if names.contains(&"origin") {
            Some("origin".into())
        } else if names.len() == 1 {
            Some(names[0].into())
        } else {
            None
        };
    }
    Ok(s)
}

pub fn validate(path: &str) -> Result<()> {
    if path.is_empty()
        || path.starts_with(['-', '/', '\\'])
        || path.contains('\0')
        || path.as_bytes().get(1) == Some(&b':')
        || path
            .split(['/', '\\'])
            .any(|s| matches!(s, ".." | "." | ""))
    {
        return Err(err("Недопустимый путь к файлу"));
    }
    Ok(())
}

impl GitStatus {
    pub fn file(&self, path: &str, staged: bool) -> Result<&GitFile> {
        validate(path)?;
        let file = self
            .files
            .iter()
            .find(|f| {
                f.path == path
                    && if staged {
                        !f.index.is_empty()
                    } else {
                        !f.worktree.is_empty()
                    }
            })
            .ok_or_else(|| err("Файл не найден среди изменений"))?;
        if let Some(old) = &file.old_path {
            validate(old)?
        }
        Ok(file)
    }
    pub fn require_staged(&self) -> Result<()> {
        if !self.files.iter().any(|f| !f.index.is_empty()) {
            return Err(err("Сначала подготовьте изменения к коммиту"));
        }
        Ok(())
    }
}
