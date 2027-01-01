use crate::menu::{Action, Menu};
use anyhow::{Context, Result, ensure};
use burmalda_core::{Access, Engine, GitDiff, GitStatus, Model, ServerView, Settings};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone)]
pub enum Service {
    Git,
    Branches,
    CreateBranch,
    SwitchBranch(String),
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Diff { path: String, staged: bool },
    Commit,
    Suggest,
    Push(String),
    Mcp,
    McpImport,
    McpServer(String),
    McpEnable(String, bool),
    McpTool(String, String, bool),
    McpReconnect(String),
    McpDelete(String),
    Settings,
    Pick(Picker),
    Save(Preference),
}

pub async fn run(
    e: &Engine,
    session: String,
    op: Service,
    input: String,
    models: &[Model],
) -> Result<Menu> {
    use Service::*;
    let status = match op {
        Git => e.git_status(session).await?,
        Branches => return Ok(branches(&e.git_status(session).await?)),
        CreateBranch => e.git_branch_create(session, input).await?,
        SwitchBranch(name) => e.git_branch_switch(session, name).await?,
        Stage(paths) => e.git_stage(session, paths).await?,
        Unstage(paths) => e.git_unstage(session, paths).await?,
        Diff { path, staged } => {
            let patch = e.git_diff(session, path.clone(), staged).await?;
            return Ok(diff(path, staged, patch));
        }
        Commit => e.git_commit(session, input).await?,
        Suggest => {
            let message = e.git_suggest_message(session).await?;
            let mut menu = Menu::new("Git · предложение ИИ");
            menu.note(message.clone());
            menu.add("Проверить и создать коммит…", commit_prompt(message));
            menu.add("← Git", Git);
            return Ok(menu);
        }
        Push(target) => {
            ensure!(
                push_target(&e.git_status(session.clone()).await?).as_ref() == Some(&target),
                "Ветка, коммит или адресат изменились. Обновите статус Git"
            );
            e.git_push(session).await?
        }
        Mcp => return mcp_list(e, None).await,
        McpImport => {
            // Keep the original text: core detects duplicate keys and validates each server.
            let report = e.mcp_import(input).await?;
            let mut note = format!(
                "Добавлено: {} · обновлено: {} · ошибок: {}",
                report.imported,
                report.updated,
                report.errors.len()
            );
            for error in report.errors {
                note.push_str(&format!("\n{}: {}", line(&error.name), line(&error.error)));
            }
            return mcp_list(e, Some(note)).await;
        }
        McpServer(id) => {
            for view in e.mcp_servers_list().await? {
                let server = Server::read(view)?;
                if server.id == id {
                    return Ok(server.menu());
                }
            }
            anyhow::bail!("MCP-сервер не найден")
        }
        McpEnable(id, enabled) => {
            return Ok(Server::read(e.mcp_server_set_enabled(id, enabled).await?)?.menu());
        }
        McpTool(id, tool, enabled) => {
            return Ok(
                Server::read(e.mcp_server_set_tool_enabled(id, tool, enabled).await?)?.menu(),
            );
        }
        McpReconnect(id) => return Ok(Server::read(e.mcp_server_reconnect(id).await?)?.menu()),
        McpDelete(id) => {
            e.mcp_server_delete(id).await?;
            return mcp_list(e, None).await;
        }
        Settings => return Ok(settings(&e.settings_get()?, models)),
        Pick(field) => return Ok(picker(field, &e.settings_get()?, models)),
        Save(change) => {
            // Apply one change to the latest shared preferences, not a stale menu snapshot.
            let mut prefs = e.settings_get()?;
            change.apply(&mut prefs);
            e.settings_set(prefs)?;
            return Ok(settings(&e.settings_get()?, models));
        }
    };
    Ok(git(&status))
}

// Paths and server-provided names are labels, never terminal control sequences.
fn line(text: &str) -> String {
    text.replace(char::is_control, "�")
}

fn branch_info(s: &GitStatus) -> String {
    let branch = s.branch.as_deref().unwrap_or("Отсоединённый HEAD");
    let head = s.head.as_deref().unwrap_or("нет коммитов");
    let tracking = match &s.upstream {
        Some(upstream) => format!("{upstream} · ↑{} ↓{}", s.ahead, s.behind),
        None => "upstream не задан".into(),
    };
    line(&format!("{branch} · {head} · {tracking}"))
}

fn push_target(s: &GitStatus) -> Option<String> {
    if !s.has_commits || s.detached {
        return None;
    }
    let branch = s.branch.as_deref()?;
    let remote = s.remote.as_deref()?;
    let target = s
        .upstream
        .clone()
        .unwrap_or_else(|| format!("{remote}/{branch}"));
    Some(format!("{branch} ({}) → {target}", s.head.as_deref()?))
}

fn commit_prompt(message: String) -> Action {
    Action::prompt("Сообщение коммита", message, Service::Commit)
}

fn git(s: &GitStatus) -> Menu {
    let mut menu = Menu::new("Git");
    if !s.repo {
        menu.note("Папка чата не является Git-репозиторием");
        menu.add("Обновить", Service::Git);
        menu.add("Закрыть", Action::Close);
        return menu;
    }
    let staged = s.files.iter().filter(|f| !f.index.is_empty()).count();
    let work = s.files.iter().filter(|f| !f.worktree.is_empty()).count();
    let mut note = format!(
        "{}\n{}",
        branch_info(s),
        line(s.root.as_deref().unwrap_or_default())
    );
    if s.files.is_empty() {
        note.push_str("\nНет изменений");
    }
    menu.add("Ветки · переключить или создать…", Service::Branches);
    if work > 0 {
        menu.add(format!("Подготовить всё ({work})"), Service::Stage(vec![]));
    }
    if staged > 0 {
        menu.add(
            format!("Убрать всё из индекса ({staged})"),
            Service::Unstage(vec![]),
        );
        menu.add("Создать коммит…", commit_prompt(String::new()));
        menu.add(
            "Предложить сообщение коммита с ИИ…",
            Action::confirm(
                "Отправить diff из индекса модели? Убедитесь, что в нём нет секретов.",
                Service::Suggest,
            ),
        );
    }
    if let Some(target) = push_target(s) {
        menu.add(
            format!("Push · {}", line(&target)),
            Action::confirm(
                format!("Отправить {}?", line(&target)),
                Service::Push(target),
            ),
        );
    } else if !s.detached && s.has_commits && s.remote.is_none() {
        note.push_str("\nДля push настройте origin или upstream");
    }
    menu.note(note);
    menu.add("Обновить", Service::Git);
    // One path may have both staged and working-tree changes with different diffs.
    for staged in [true, false] {
        for f in &s.files {
            let kind = if staged { f.index } else { f.worktree };
            if kind.is_empty() {
                continue;
            }
            let path = match &f.old_path {
                Some(old) if staged => format!("{} → {}", line(old), line(&f.path)),
                _ => line(&f.path),
            };
            let kind = match kind {
                "modified" => "изменён",
                "deleted" => "удалён",
                "added" => "добавлен",
                "copied" => "копия",
                "renamed" => "переименован",
                "untracked" => "новый",
                "conflicted" => "конфликт",
                _ => kind,
            };
            // Staging must also work without reading a preview (e.g. a large file).
            let (label, action) = index_action(f.path.clone(), staged);
            menu.add(format!("{label} · {kind} · {path}"), action);
            let scope = if staged {
                "индекс"
            } else {
                "рабочая папка"
            };
            menu.add(
                format!("  Diff · {scope} · {path}"),
                Service::Diff {
                    path: f.path.clone(),
                    staged,
                },
            );
        }
    }
    menu
}

fn branches(s: &GitStatus) -> Menu {
    let mut menu = Menu::new("Git · локальные ветки");
    menu.note(branch_info(s));
    menu.add(
        "Создать ветку и переключиться…",
        Action::prompt("Новая ветка", "", Service::CreateBranch),
    );
    for b in &s.branches {
        if !b.current {
            menu.add(line(&b.name), Service::SwitchBranch(b.name.clone()));
        }
    }
    menu.add("← Git", Service::Git);
    menu
}

fn patch_text(patch: GitDiff) -> String {
    let mut text = if patch.binary {
        "Двоичный файл".into()
    } else if patch.text.is_empty() {
        "Текстовых изменений нет".into()
    } else {
        patch
            .text
            .replace("\r\n", "\n")
            .replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "�")
    };
    if patch.truncated {
        text.insert_str(0, "[Diff обрезан]\n");
    }
    text
}

fn index_action(path: String, staged: bool) -> (&'static str, Service) {
    if staged {
        ("Убрать из индекса", Service::Unstage(vec![path]))
    } else {
        ("Подготовить файл", Service::Stage(vec![path]))
    }
}

fn diff(path: String, staged: bool, patch: GitDiff) -> Menu {
    let scope = if staged {
        "В индексе"
    } else {
        "Изменения"
    };
    let mut menu = Menu::new(format!("Git · {scope} · {}", line(&path)));
    menu.note(patch_text(patch));
    let (label, action) = index_action(path, staged);
    menu.add(label, action);
    menu.add("← Git", Service::Git);
    menu
}

// ServerView exposes its fields only via Serialize. Keep just display metadata and
// operation identifiers. Never put a configuration, log or raw RPC reply in a menu.
struct Server {
    id: String,
    name: String,
    status: String,
    enabled: bool,
    tools: Vec<(String, bool)>,
    configured: bool,
    connecting: bool,
}

fn mcp_error(reason: &str) -> &'static str {
    // Remote errors can echo arguments, headers or URLs. Only show known categories.
    if reason.contains("Ошибка JSON-RPC") {
        "Ошибка JSON-RPC"
    } else if reason.contains("отклонил авторизацию") {
        "Ошибка авторизации HTTP"
    } else if reason.contains("команду и PATH") {
        "Не удалось запустить сервер. Проверьте команду и PATH"
    } else if reason.contains("завершился") {
        "Процесс сервера завершился"
    } else if reason.contains("истекло") || reason.contains("Истекло") {
        "Истекло время ожидания"
    } else if reason.contains("настройки") || reason.contains("расшифровать") {
        "Не удалось прочитать настройки сервера"
    } else if reason.contains("HTTP") {
        "Ошибка HTTP"
    } else {
        "Ошибка подключения MCP"
    }
}

impl Server {
    fn read(view: ServerView) -> Result<Self> {
        Self::metadata(&serde_json::to_value(view)?)
    }

    fn metadata(v: &Value) -> Result<Self> {
        let id = v["id"].as_str().context("Нет ID сервера MCP")?.into();
        let name = line(v["name"].as_str().context("Нет имени сервера MCP")?);
        let enabled = v["enabled"]
            .as_bool()
            .context("Нет состояния сервера MCP")?;
        let disabled: HashSet<_> = v["disabledTools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let tools: Vec<_> = v["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["name"].as_str())
            .map(|tool| (tool.to_owned(), !disabled.contains(tool)))
            .collect();
        let state = match v["status"].as_str() {
            Some("ready") => "Подключён",
            Some("connecting") => "Подключение…",
            Some("reconnecting") => "Переподключение…",
            Some("disabled") => "Отключён",
            _ => "Ошибка",
        };
        let transport = match v["transport"].as_str() {
            Some("http") => "HTTP",
            Some("stdio") => "stdio",
            _ => "",
        };
        let count = tools.iter().filter(|(_, enabled)| *enabled).count();
        let mut status = format!(
            "{state} · {transport} · инструментов: {count}/{}",
            tools.len()
        );
        if let Some(reason) = v["error"].as_str() {
            status.push_str(" · ");
            status.push_str(mcp_error(reason));
        }
        Ok(Self {
            id,
            name,
            status,
            enabled,
            tools,
            configured: !transport.is_empty(),
            connecting: v["status"] == "connecting",
        })
    }

    fn menu(self) -> Menu {
        let mut menu = Menu::new(format!("MCP · {}", self.name));
        menu.note(self.status);
        menu.add("Обновить", Service::McpServer(self.id.clone()));
        if self.configured {
            menu.add(
                if self.enabled {
                    "Отключить сервер"
                } else {
                    "Включить сервер"
                },
                Service::McpEnable(self.id.clone(), !self.enabled),
            );
            if self.enabled && !self.connecting {
                menu.add(
                    "Переподключить…",
                    Action::confirm(
                        format!("Переподключить «{}»?", self.name),
                        Service::McpReconnect(self.id.clone()),
                    ),
                );
            }
            for (tool, enabled) in self.tools {
                menu.add(
                    format!("{} {}", check(enabled), line(&tool)),
                    Service::McpTool(self.id.clone(), tool, !enabled),
                );
            }
        }
        menu.add(
            "Удалить сервер…",
            Action::confirm(
                format!("Удалить MCP-сервер «{}»?", self.name),
                Service::McpDelete(self.id),
            ),
        );
        menu.add("← Серверы MCP", Service::Mcp);
        menu
    }
}

async fn mcp_list(e: &Engine, report: Option<String>) -> Result<Menu> {
    let mut menu = Menu::new("MCP · серверы");
    let servers = e.mcp_servers_list().await?;
    let mut notes = Vec::new();
    if let Some(report) = report {
        notes.push(report);
    }
    if servers.is_empty() {
        notes.push("Нет MCP-серверов".into());
    }
    notes.push("Импорт обновляет одноимённые серверы. Новые команды сразу запускаются с вашими правами. Используйте только доверенный JSON.".into());
    menu.note(notes.join("\n"));
    for view in servers {
        let server = Server::read(view)?;
        menu.add(
            format!("{} · {}", server.name, server.status),
            Service::McpServer(server.id),
        );
    }
    menu.add(
        "Импорт JSON…",
        Action::prompt(
            "MCP · JSON с mcpServers или servers (до 1 МБ, 100 серверов)",
            "",
            Service::McpImport,
        ),
    );
    menu.add("Обновить", Service::Mcp);
    Ok(menu)
}

#[derive(Clone, Copy)]
pub enum Picker {
    Theme,
    Model,
    Effort,
    Access,
    Language,
}

#[derive(Clone)]
pub enum Preference {
    Theme(&'static str),
    Model(String),
    Effort(&'static str),
    Access(Access),
    Language(&'static str),
    Browser(bool),
    VoiceAuto(bool),
    VoiceParagraphs(bool),
    VoiceSend(bool),
}

impl Preference {
    fn apply(self, s: &mut Settings) {
        match self {
            Self::Theme(theme) => s.theme = theme.into(),
            Self::Model(model) => s.model = model,
            Self::Effort(effort) => s.effort = effort.into(),
            Self::Access(access) => s.access = access,
            Self::Language(language) => s.voice_language = language.into(),
            Self::Browser(on) => s.show_browser = on,
            Self::VoiceAuto(on) => s.voice_auto = on,
            Self::VoiceParagraphs(on) => s.voice_paragraphs = on,
            Self::VoiceSend(on) => s.voice_send = on,
        }
    }
}

const THEMES: &[(&str, &str)] = &[
    ("dark", "Тёмная"),
    ("light", "Светлая"),
    ("system", "Системная"),
];
const LANGUAGES: &[(&str, &str)] = &[("ru", "Русский"), ("en", "English"), ("uk", "Українська")];

fn check(on: bool) -> &'static str {
    if on { "[x]" } else { "[ ]" }
}

fn label<'a>(options: &'a [(&str, &str)], value: &'a str) -> &'a str {
    options
        .iter()
        .find(|(key, _)| *key == value)
        .map_or(value, |(_, name)| name)
}

fn access_label(access: Access) -> &'static str {
    match access {
        Access::Ask => "Спрашивать разрешение",
        Access::Auto => "Одобрять за меня",
        Access::Full => "Полный доступ",
    }
}

fn current_model(s: &Settings, models: &[Model]) -> Model {
    models
        .iter()
        .find(|m| m.id == s.model)
        .cloned()
        .unwrap_or_else(|| Model::fallback(&s.model))
}

fn settings(s: &Settings, models: &[Model]) -> Menu {
    use Service::{Pick, Save};
    let mut menu = Menu::new("Настройки");
    let model = current_model(s, models);
    let level = model.effort(&s.effort);
    let power = if s.effort == "infinity" {
        format!("∞ · {level}")
    } else {
        level.into()
    };
    let language = if s.voice_auto {
        "Запасной язык"
    } else {
        "Язык речи"
    };
    menu.note(
        "Настройки общие с приложением. Модель, мощность и доступ применяются к новым чатам.",
    );
    menu.add(
        format!("Тема · {}", label(THEMES, &s.theme)),
        Pick(Picker::Theme),
    );
    menu.add(format!("Модель · {}", model.name), Pick(Picker::Model));
    menu.add(
        format!("Мощность рассуждений · {power}"),
        Pick(Picker::Effort),
    );
    menu.add(
        format!("Доступ · {}", access_label(s.access)),
        Pick(Picker::Access),
    );
    menu.add(
        format!("{} Показывать окно браузера", check(s.show_browser)),
        Save(Preference::Browser(!s.show_browser)),
    );
    menu.add(
        format!(
            "Диктовка · {language} · {}",
            label(LANGUAGES, &s.voice_language)
        ),
        Pick(Picker::Language),
    );
    menu.add(
        format!("{} Определять язык автоматически", check(s.voice_auto)),
        Save(Preference::VoiceAuto(!s.voice_auto)),
    );
    menu.add(
        format!("{} Разбивать текст на абзацы", check(s.voice_paragraphs)),
        Save(Preference::VoiceParagraphs(!s.voice_paragraphs)),
    );
    menu.add(
        format!("{} Отправлять после диктовки", check(s.voice_send)),
        Save(Preference::VoiceSend(!s.voice_send)),
    );
    menu.add("Закрыть", Action::Close);
    menu
}

fn picker(field: Picker, s: &Settings, models: &[Model]) -> Menu {
    use Service::Save;
    let mut menu = Menu::new(match field {
        Picker::Theme => "Тема",
        Picker::Model => "Модель новых чатов",
        Picker::Effort => "Мощность рассуждений",
        Picker::Access => "Доступ в новых чатах",
        Picker::Language => "Язык диктовки",
    });
    match field {
        Picker::Theme => {
            for &(key, name) in THEMES {
                menu.add(
                    format!("{} {name}", check(key == s.theme)),
                    Save(Preference::Theme(key)),
                );
            }
        }
        Picker::Language => {
            for &(key, name) in LANGUAGES {
                menu.add(
                    format!("{} {name}", check(key == s.voice_language)),
                    Save(Preference::Language(key)),
                );
            }
        }
        Picker::Model => {
            if !models.iter().any(|m| m.id == s.model) {
                menu.add(format!("[x] {}", s.model), Service::Settings);
            }
            for m in models {
                menu.add(
                    format!("{} {} · {}", check(m.id == s.model), m.name, m.id),
                    Save(Preference::Model(m.id.clone())),
                );
            }
        }
        Picker::Effort => {
            let model = current_model(s, models);
            let infinity = s.effort == "infinity";
            let level = model.effort(&s.effort);
            menu.note(model.name.clone());
            for &choice in &model.levels {
                menu.add(
                    format!("{} {choice}", check(!infinity && choice == level)),
                    Save(Preference::Effort(choice)),
                );
            }
            menu.add(
                format!(
                    "{} ∞ · максимум модели ({})",
                    check(infinity),
                    model.effort("infinity")
                ),
                Save(Preference::Effort("infinity")),
            );
        }
        Picker::Access => {
            for access in [Access::Ask, Access::Auto, Access::Full] {
                let active = access == s.access;
                let title = format!("{} {}", check(active), access_label(access));
                let save = Save(Preference::Access(access));
                if !active && access == Access::Full {
                    menu.add(title, Action::confirm("Во всех новых чатах разрешить команды, сеть и изменение файлов вне проекта без подтверждения?", save));
                } else {
                    menu.add(title, save);
                }
            }
        }
    }
    menu.add("← Настройки", Service::Settings);
    menu
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn push_tracks_upstream_or_publishes_current_branch() {
        let mut s = GitStatus {
            repo: true,
            branch: Some("topic".into()),
            head: Some("abc1234".into()),
            has_commits: true,
            remote: Some("origin".into()),
            upstream: Some("origin/review".into()),
            ahead: 3,
            behind: 1,
            ..Default::default()
        };
        assert!(branch_info(&s).contains("origin/review · ↑3 ↓1"));
        assert_eq!(
            push_target(&s).as_deref(),
            Some("topic (abc1234) → origin/review")
        );
        s.upstream = None;
        assert_eq!(
            push_target(&s).as_deref(),
            Some("topic (abc1234) → origin/topic")
        );
        s.detached = true;
        assert!(push_target(&s).is_none());
        s.detached = false;
        s.has_commits = false;
        assert!(push_target(&s).is_none());
        s.has_commits = true;
        s.remote = None;
        assert!(push_target(&s).is_none());
    }

    #[test]
    fn partly_staged_file_has_two_independent_actions_for_the_exact_path() {
        let path = "src/две строки\n*.txt";
        assert!(
            matches!(index_action(path.into(), true).1, Service::Unstage(paths) if paths == [path])
        );
        assert!(
            matches!(index_action(path.into(), false).1, Service::Stage(paths) if paths == [path])
        );
    }

    #[test]
    fn diff_preserves_lines_without_terminal_commands() {
        let patch = GitDiff {
            text: "-a\r\n+\tб\x1b[2J\n".into(),
            truncated: true,
            binary: false,
        };
        assert_eq!(patch_text(patch), "[Diff обрезан]\n-a\n+\tб�[2J\n");
        assert_eq!(patch_text(GitDiff::default()), "Текстовых изменений нет");
        assert_eq!(
            patch_text(GitDiff {
                binary: true,
                text: "hidden".into(),
                truncated: false
            }),
            "Двоичный файл"
        );
    }

    #[test]
    fn mcp_keeps_tool_names_and_enabled_flags_but_not_config_or_diagnostics() {
        let s = Server::metadata(&json!({
            "id":"a", "name":"demo\n\u{1b}", "enabled":true,
            "transport":"http", "status":"ready", "url":"hidden", "log":"hidden",
            "headers":[{"key":"X-Test","value":"hidden"}],
            "error":"Ошибка JSON-RPC: hidden",
            "tools":[{"name":"list","description":"hidden"},{"name":"write"}],
            "disabledTools":["write"]
        }))
        .unwrap();
        assert_eq!(s.name, "demo��");
        assert_eq!(
            s.tools,
            [("list".to_owned(), true), ("write".to_owned(), false)]
        );
        assert!(s.status.contains("1/2"));
        assert!(s.status.contains("Ошибка JSON-RPC"));
        assert!(!s.status.contains("hidden"));
        assert!(!mcp_error("hidden").contains("hidden"));
    }

    #[test]
    fn settings_change_only_the_selected_field_and_preserve_infinity() {
        let mut s = Settings::default();
        for change in [
            Preference::Theme("system"),
            Preference::Language("uk"),
            Preference::VoiceAuto(true),
            Preference::VoiceSend(true),
            Preference::VoiceParagraphs(false),
            Preference::Browser(true),
            Preference::Access(Access::Auto),
            Preference::Effort("infinity"),
            Preference::Model("demo".into()),
        ] {
            change.apply(&mut s);
        }
        assert_eq!(s.theme, "system");
        assert_eq!(s.voice_language, "uk");
        assert!(s.voice_auto && s.voice_send && !s.voice_paragraphs && s.show_browser);
        assert!(s.access == Access::Auto);
        assert_eq!(s.effort, "infinity");
        assert_eq!(current_model(&s, &[]).id, "demo");
        let mut model = Model::fallback("demo");
        model.levels = vec!["low", "high"];
        assert_eq!(current_model(&s, &[model]).effort(&s.effort), "high");
    }
}
