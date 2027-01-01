use crate::error::{Result, err};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MAX_COMMAND_FILE: usize = 64_000;
pub const MAX_ARGS_CHARS: usize = 20_000;
// Built-in slash commands are handled by the composer; custom files with these
// names are ignored so they cannot shadow core actions.
const RESERVED: &[&str] = &["new", "compact", "model", "mode", "help"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
    pub scope: &'static str,
    pub body: String,
}

fn read_limited(path: &Path, limit: usize) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > limit as u64 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > limit || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn normalize_name(raw: &str) -> Option<String> {
    let name = raw.trim().trim_start_matches('/').to_lowercase();
    if name.is_empty() || name.chars().count() > 64 {
        return None;
    }
    name.chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        .then_some(name)
}

fn parse_command(path: &Path, fallback_name: &str, scope: &'static str) -> Option<Command> {
    let text = read_limited(path, MAX_COMMAND_FILE)?;
    let lines: Vec<&str> = text.lines().collect();
    let mut name = None;
    let mut description = None;
    let mut argument_hint = None;
    let mut body_skip = 0usize;
    if lines.first().is_some_and(|line| line.trim() == "---") {
        let mut closed = false;
        for (index, line) in lines.iter().enumerate().skip(1) {
            let trimmed = line.trim();
            if trimmed == "---" {
                body_skip = index + 1;
                closed = true;
                break;
            }
            let Some((key, value)) = trimmed.split_once(':') else {
                continue;
            };
            let value = value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_owned();
            match key.trim() {
                "name" => name = Some(value),
                "description" => description = Some(value),
                "argument-hint" | "argumentHint" | "hint" => argument_hint = Some(value),
                _ => {}
            }
        }
        if !closed {
            body_skip = 0;
        }
    }
    let raw_name = name
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_name.to_owned());
    let name = normalize_name(&raw_name)?;
    if RESERVED.contains(&name.as_str()) {
        return None;
    }
    let body = lines[body_skip..].join("\n");
    let description = description
        .filter(|s| !s.is_empty())
        .or_else(|| {
            body.lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    Some(Command {
        name,
        description,
        argument_hint: argument_hint.unwrap_or_default(),
        scope,
        body: body.trim().to_owned(),
    })
}

fn scan_commands(dir: &Path, scope: &'static str, out: &mut Vec<Command>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .collect();
    files.sort();
    for file in files {
        let fallback = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        if let Some(command) = parse_command(&file, fallback, scope) {
            out.push(command);
        }
    }
}

impl Command {
    pub fn load(root: &Path) -> Vec<Command> {
        let home = dirs::home_dir();
        Self::load_with_home(root, home.as_deref())
    }

    pub fn load_with_home(root: &Path, home: Option<&Path>) -> Vec<Command> {
        let mut commands = Vec::new();
        if let Some(home) = home {
            scan_commands(
                &home.join(".burmalda").join("commands"),
                "global",
                &mut commands,
            );
        }
        scan_commands(
            &root.join(".burmalda").join("commands"),
            "project",
            &mut commands,
        );
        // Project commands override global ones with the same name.
        let mut by_name = BTreeMap::new();
        for command in commands {
            by_name.insert(command.name.clone(), command);
        }
        by_name.into_values().collect()
    }
}

// Replaces `$ARGUMENTS` with the whole argument string and `$1`..`$9` with
// whitespace-separated words. Without placeholders the arguments are appended
// as a final paragraph so a template never silently drops them.
pub fn expand(template: &str, args: &str) -> String {
    let args = args.trim();
    let positional: Vec<&str> = args.split_whitespace().collect();
    let mut out = String::with_capacity(template.len() + args.len());
    let mut index = 0usize;
    let mut used_arguments = false;
    let mut used_positional = false;
    while index < template.len() {
        let rest = &template[index..];
        if let Some(after) = rest.strip_prefix('$') {
            if after.starts_with("ARGUMENTS") {
                out.push_str(args);
                index += 1 + "ARGUMENTS".len();
                used_arguments = true;
                continue;
            }
            if let Some(ch) = after.chars().next() {
                if ('1'..='9').contains(&ch) {
                    let position = ch.to_digit(10).unwrap_or(1) as usize;
                    if let Some(value) = positional.get(position - 1) {
                        out.push_str(value);
                    }
                    index += 1 + ch.len_utf8();
                    used_positional = true;
                    continue;
                }
                if ch == '$' {
                    out.push('$');
                    index += 2;
                    continue;
                }
            }
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        index += ch.len_utf8();
    }
    let mut out = out.trim().to_owned();
    if !args.is_empty() && !used_arguments && !used_positional {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("Аргументы пользователя: ");
        out.push_str(args);
    }
    out
}

pub fn expand_command(root: &Path, name: &str, args: &str) -> Result<String> {
    let home = dirs::home_dir();
    expand_command_with_home(root, home.as_deref(), name, args)
}

pub fn expand_command_with_home(
    root: &Path,
    home: Option<&Path>,
    name: &str,
    args: &str,
) -> Result<String> {
    if args.chars().count() > MAX_ARGS_CHARS {
        return Err(err("Слишком длинные аргументы команды"));
    }
    let commands = Command::load_with_home(root, home);
    let Some(key) = normalize_name(name) else {
        return Err(err("Некорректное имя команды"));
    };
    let Some(command) = commands.iter().find(|command| command.name == key) else {
        let available = commands
            .iter()
            .map(|command| format!("/{}", command.name))
            .collect::<Vec<_>>()
            .join(", ");
        if available.is_empty() {
            return Err(err(
                "Пользовательские команды не найдены. Добавьте .md в .burmalda/commands/ или ~/.burmalda/commands/.",
            ));
        }
        return Err(err(format!(
            "Команда не найдена: /{key}. Доступны: {available}"
        )));
    };
    let text = expand(&command.body, args);
    if text.is_empty() {
        return Err(err(format!("Команда /{} не содержит текста", command.name)));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_global_and_project_commands_and_prefers_project() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let global = home.path().join(".burmalda/commands");
        let project = root.path().join(".burmalda/commands");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            global.join("review.md"),
            "---\nname: review\ndescription: \"Global review\"\nargument-hint: <file>\n---\nGlobal $ARGUMENTS\n",
        )
        .unwrap();
        std::fs::write(
            project.join("review.md"),
            "---\ndescription: Project review\nargument-hint: [path]\n---\nПроверь $1 в $2\n",
        )
        .unwrap();
        std::fs::write(
            project.join("deploy.md"),
            "# Deploy\n\nСобери и опубликуй проект.\n",
        )
        .unwrap();
        // Built-in names and non-markdown files are ignored.
        std::fs::write(project.join("help.md"), "Не должна загрузиться\n").unwrap();
        std::fs::write(project.join("notes.txt"), "Не команда\n").unwrap();

        let commands = Command::load_with_home(root.path(), Some(home.path()));
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["deploy", "review"]);
        let review = commands.iter().find(|c| c.name == "review").unwrap();
        assert_eq!(review.scope, "project");
        assert_eq!(review.description, "Project review");
        assert_eq!(review.argument_hint, "[path]");
        assert_eq!(review.body, "Проверь $1 в $2");
        let deploy = commands.iter().find(|c| c.name == "deploy").unwrap();
        assert_eq!(deploy.scope, "project");
        assert_eq!(deploy.description, "Собери и опубликуй проект.");
        assert!(deploy.argument_hint.is_empty());

        let expanded = expand_command_with_home(
            root.path(),
            Some(home.path()),
            "REVIEW",
            "src/main.rs тесты",
        )
        .unwrap();
        assert_eq!(expanded, "Проверь src/main.rs в тесты");
        let with_args =
            expand_command_with_home(root.path(), Some(home.path()), "deploy", "сначала тесты")
                .unwrap();
        assert_eq!(
            with_args,
            "# Deploy\n\nСобери и опубликуй проект.\n\nАргументы пользователя: сначала тесты"
        );
        let no_args =
            expand_command_with_home(root.path(), Some(home.path()), "deploy", "  ").unwrap();
        assert_eq!(no_args, "# Deploy\n\nСобери и опубликуй проект.");
    }

    #[test]
    fn expands_global_command_and_reports_unknown() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let global = home.path().join(".burmalda/commands");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::write(
            global.join("say.md"),
            "---\ndescription: Say it\n---\nСкажи: $ARGUMENTS$$ и $2\n",
        )
        .unwrap();
        let commands = Command::load_with_home(root.path(), Some(home.path()));
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].scope, "global");
        assert_eq!(
            expand_command_with_home(root.path(), Some(home.path()), "say", "привет мир").unwrap(),
            "Скажи: привет мир$ и мир"
        );
        let error = expand_command_with_home(root.path(), Some(home.path()), "missing", "")
            .unwrap_err()
            .to_string();
        assert!(error.contains("/say"), "{error}");
        assert!(
            expand_command_with_home(root.path(), Some(home.path()), "плохое имя", "").is_err()
        );
    }

    #[test]
    fn expand_handles_placeholders_without_arguments() {
        assert_eq!(expand("Привет, $1!", ""), "Привет, !");
        assert_eq!(expand("Просто текст", ""), "Просто текст");
        assert_eq!(expand("$ARGUMENTS", "a b"), "a b");
        assert_eq!(
            expand("Цена $$5", "x"),
            "Цена $5\n\nАргументы пользователя: x"
        );
    }
}
