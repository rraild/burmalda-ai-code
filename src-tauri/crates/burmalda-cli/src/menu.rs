use crate::{
    accounts,
    editor::Editor,
    services::Service,
    state::{Chat, s},
};
use burmalda_core::{Access, Account, Model};

pub const COMMANDS: &[(&str, &str)] = &[
    ("new", "Новый чат в текущей папке"),
    ("sessions", "Переключить чат"),
    ("search", "Найти в заголовках и сообщениях"),
    ("workspaces", "Выбрать или добавить папку"),
    ("model", "Модель чата"),
    ("effort", "Мощность рассуждений"),
    ("mode", "Доступ · ask, auto, full"),
    ("compact", "Сжать контекст"),
    ("accounts", "Аккаунты и лимиты"),
    ("mcp", "Серверы и инструменты"),
    ("git", "Ветки, файлы, diff, коммит и push"),
    ("settings", "Общие настройки"),
    ("fork", "Создать копию чата"),
    ("rename", "Переименовать чат"),
    ("delete", "Удалить чат"),
    ("queue", "Очередь сообщений"),
    ("undo", "Откатить изменения файлов"),
    ("attach", "Прикрепить изображения или убрать вложения"),
    ("voice", "Начать или завершить диктовку"),
    ("plan", "Показать план"),
    ("help", "Справка и горячие клавиши"),
    ("quit", "Выйти"),
];

#[derive(Clone)]
pub enum Action {
    Close,
    Slash(String),
    Insert(String),
    Confirm(String, Box<Self>),
    Prompt(String, String, Box<Self>),
    Service(Service),
    Open(String),
    New,
    Fork,
    Rename,
    Delete,
    Search,
    Workspaces,
    Workspace(Option<String>),
    Model(String, String),
    Mode(Access),
    Compact,
    UndoInfo,
    Undo(Option<String>),
    QueueSend(String),
    QueueEdit(String),
    QueueDelete(String),
    Attach,
    Detach(String),
    Login(Option<String>),
    Account(String),
    Remove(String),
    Enable(String, bool),
    Move(String, usize),
    Refresh(Option<String>),
}
impl From<Service> for Action {
    fn from(value: Service) -> Self {
        Self::Service(value)
    }
}
impl Action {
    pub fn confirm(title: impl Into<String>, action: impl Into<Self>) -> Self {
        Self::Confirm(title.into(), Box::new(action.into()))
    }
    pub fn prompt(
        title: impl Into<String>,
        initial: impl Into<String>,
        action: impl Into<Self>,
    ) -> Self {
        Self::Prompt(title.into(), initial.into(), Box::new(action.into()))
    }
}
#[derive(Default)]
pub struct Menu {
    pub title: String,
    pub notes: String,
    pub rows: Vec<(String, Action)>,
    pub index: usize,
    pub scroll: usize,
    pub form: Option<(Editor, Action)>,
    pub filter: Option<Editor>,
    pub picker: bool,
    pub live_sessions: bool,
    pub live_accounts: bool,
}
impl Menu {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }
    pub fn note(&mut self, text: impl Into<String>) {
        if !self.notes.is_empty() {
            self.notes.push('\n')
        }
        self.notes.push_str(&text.into())
    }
    pub fn add(&mut self, label: impl Into<String>, action: impl Into<Action>) {
        self.rows.push((label.into(), action.into()))
    }
    pub fn refresh_accounts(&mut self, list: &[Account]) {
        let selected = self.selected();
        *self = account_list(list);
        self.index = self
            .rows
            .iter()
            .position(|(_, action)| match (&selected, action) {
                (Some(Action::Account(id)), Action::Account(key)) => id == key,
                (Some(Action::Login(None)), Action::Login(None))
                | (Some(Action::Refresh(None)), Action::Refresh(None)) => true,
                _ => false,
            })
            .unwrap_or_default();
    }
    pub fn search(&mut self) {
        self.filter = Some(Editor::default())
    }
    pub fn visible(&self) -> Vec<&(String, Action)> {
        let query = self
            .filter
            .as_ref()
            .map(|e| e.text.to_lowercase())
            .unwrap_or_default();
        self.rows
            .iter()
            .filter(|(label, _)| query.is_empty() || label.to_lowercase().contains(&query))
            .collect()
    }
    pub fn step(&mut self, delta: isize) {
        self.index = cycle(self.index, delta, self.visible().len())
    }
    pub fn selected(&self) -> Option<Action> {
        self.visible().get(self.index).map(|r| r.1.clone())
    }
}
pub fn cycle(i: usize, d: isize, n: usize) -> usize {
    (i as isize + d).rem_euclid(n.max(1) as isize) as usize
}

pub fn commands(chat: &Chat) -> Vec<(String, String)> {
    let mut commands: Vec<_> = COMMANDS
        .iter()
        .map(|&(n, d)| (n.to_owned(), d.to_owned()))
        .collect();
    for c in &chat.commands {
        if !COMMANDS.iter().any(|&(n, _)| n == c.name) {
            commands.push((
                c.name.clone(),
                format!("{} · {} {}", c.scope, c.description, c.argument_hint),
            ))
        }
    }
    commands
}
pub fn suggestions(chat: &Chat) -> Vec<(String, String)> {
    let Some((kind, prefix)) = chat.draft.edit.query() else {
        return vec![];
    };
    let q = prefix.to_lowercase();
    if kind == '/' {
        let mut matches: Vec<_> = commands(chat)
            .into_iter()
            .filter(|(n, _)| n.starts_with(&q))
            .collect();
        // /mode must win over the longer /model even before a space is typed.
        matches.sort_by_key(|(name, _)| name != &q);
        matches
    } else {
        chat.files
            .iter()
            .filter(|f| f.to_lowercase().contains(&q))
            .take(100)
            .map(|f| (f.clone(), String::new()))
            .collect()
    }
}

pub fn palette(chat: &Chat, help: bool) -> Menu {
    let mut m = Menu::new(if help {
        "Burmalda · Справка"
    } else {
        "Команды и чаты"
    });
    if help {
        m.note("Enter отправить · Shift+Enter / Ctrl+J перенос · @ файл · Tab дополнить\nCtrl+P команды и чаты · Ctrl+N новый · Esc отмена · Ctrl+C сброс · Ctrl+Q выход\nPgUp/PgDn прокрутка · End вниз · F2 раскрыть вызов · F3/F4 предыдущий/следующий\nВ окне: ↑↓ выбор · Enter принять · PgUp/PgDn читать · Esc закрыть · F6 диктовка");
    }
    m.search();
    for (n, d) in commands(chat) {
        let a = if COMMANDS.iter().any(|&(key, _)| key == n) {
            Action::Slash(n.clone())
        } else {
            Action::Insert(format!("/{n} "))
        };
        m.add(format!("/{n}   {d}"), a)
    }
    m
}
pub fn models(chat: &Chat, list: &[Model], effort: bool) -> Menu {
    let mut m = Menu::new(if effort {
        "Мощность"
    } else {
        "Модель"
    });
    let model = s(&chat.meta, "model");
    let level = s(&chat.meta, "effort");
    m.picker = true;
    if effort {
        let fallback = Model::fallback(model);
        let model = list.iter().find(|v| v.id == model).unwrap_or(&fallback);
        for &l in &model.levels {
            if l == level {
                m.index = m.rows.len()
            }
            m.add(l, Action::Model(model.id.clone(), l.into()));
        }
        if level == "infinity" {
            m.index = m.rows.len()
        }
        m.add(
            "infinity · максимум модели",
            Action::Model(model.id.clone(), "infinity".into()),
        );
    } else {
        m.search();
        for v in list {
            if v.id == model {
                m.index = m.rows.len()
            }
            m.add(
                format!("{}   {} · {}k", v.name, v.id, v.context_window / 1000),
                Action::Model(
                    v.id.clone(),
                    if level == "infinity" {
                        level
                    } else {
                        v.effort(level)
                    }
                    .into(),
                ),
            );
        }
    }
    m
}
pub fn modes(chat: &Chat) -> Menu {
    let mut m = Menu::new("Режим доступа");
    m.picker = true;
    for (mode, description) in [
        (Access::Ask, "Спрашивать разрешение"),
        (Access::Auto, "Автоматически в проекте"),
        (Access::Full, "Полный доступ"),
    ] {
        if mode.as_str() == chat.meta["access"] {
            m.index = m.rows.len()
        }
        let action = Action::Mode(mode);
        m.add(
            format!("{} · {description}", mode.as_str()),
            if mode == Access::Full {
                Action::confirm(
                    "Разрешить команды и изменения вне проекта без подтверждения?",
                    action,
                )
            } else {
                action
            },
        );
    }
    m
}
pub fn account_list(list: &[Account]) -> Menu {
    let mut m = Menu::new("Аккаунты ChatGPT · использовано");
    m.live_accounts = true;
    for (i, a) in list.iter().enumerate() {
        m.add(accounts::describe(a, i + 1), Action::Account(a.id.clone()));
    }
    m.add("＋ Войти через браузер", Action::Login(None));
    m.add("Обновить лимиты", Action::Refresh(None));
    m
}
pub fn account(list: &[Account], key: &str) -> Menu {
    let Some((i, a)) = list.iter().enumerate().find(|(_, a)| a.id == key) else {
        return account_list(list);
    };
    let id = || a.id.clone();
    let mut m = Menu::new(&a.email);
    m.note(accounts::describe(a, i + 1));
    m.add("Обновить лимиты", Action::Refresh(Some(id())));
    m.add("Войти заново", Action::Login(Some(id())));
    m.add(
        if a.enabled {
            "Выключить"
        } else {
            "Включить"
        },
        Action::Enable(id(), !a.enabled),
    );
    if i > 0 {
        m.add("↑ Поднять приоритет", Action::Move(id(), i - 1))
    }
    if i + 1 < list.len() {
        m.add("↓ Опустить приоритет", Action::Move(id(), i + 1))
    }
    m.add(
        "Удалить",
        Action::confirm(format!("Удалить {}?", a.email), Action::Remove(id())),
    );
    m.add("← Аккаунты", Action::Slash("accounts".into()));
    m
}
pub fn queue(chat: &Chat) -> Menu {
    let mut m = Menu::new("Очередь");
    if chat.queued.is_empty() {
        m.note("Очередь пуста. Пока идёт ответ, сообщение для той же модели может уточнить текущую задачу. Если выбрать другую модель, сообщение попадёт в очередь.")
    }
    for q in &chat.queued {
        m.add(
            format!("▷ Отправить · {}", q.label()),
            Action::QueueSend(q.id.clone()),
        );
        m.add(
            format!("Изменить · {}", q.label()),
            Action::prompt(
                "Изменить сообщение",
                &q.text,
                Action::QueueEdit(q.id.clone()),
            ),
        );
        m.add(
            format!("Удалить · {}", q.label()),
            Action::confirm("Убрать из очереди?", Action::QueueDelete(q.id.clone())),
        );
    }
    m
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_wraps_and_filters() {
        let mut m = palette(&Chat::default(), false);
        m.step(-1);
        assert_eq!(m.index, COMMANDS.len() - 1);
        m.step(1);
        m.filter.as_mut().unwrap().insert("/git");
        assert!(matches!(m.selected(),Some(Action::Slash(n)) if n=="git"));
    }
    #[test]
    fn command_and_workspace_completion() {
        let mut chat = Chat::default();
        chat.draft.edit.insert("/com");
        assert_eq!(suggestions(&chat)[0].0, "compact");
        chat.files = vec!["src/Новая папка/a.md".into()];
        chat.draft.edit = Editor::new("см. @нов".into());
        let f = &suggestions(&chat)[0].0;
        chat.draft.edit.complete(f);
        assert_eq!(chat.draft.edit.text, "см. @\"src/Новая папка/a.md\" ");
    }
}
