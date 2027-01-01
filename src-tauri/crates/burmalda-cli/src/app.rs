use crate::{
    Event,
    editor::Editor,
    jobs::{self, ContextData, Update},
    menu::{self, Action, Menu},
    services::Service,
    state::{Chat, Chats, Draft, Kind, Queued, s},
};
use anyhow::Result;
use burmalda_core::{Account, Decision, Engine, Model};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::task::JoinSet;
use uuid::Uuid;
#[path = "input.rs"]
mod input;

#[derive(Default)]
pub struct Ui {
    pub generation: usize,
    pub login_scroll: usize,
    pub login_status: String,
    pub chats: Chats,
    pub models: Vec<Model>,
    pub accounts: Vec<Account>,
    pub sessions: Vec<Value>,
    pub menu: Option<Menu>,
    pub completion: usize,
    pub hide_completion: bool,
    pub busy: Option<&'static str>,
    pub voice: Option<Voice>,
    pub login: Option<String>,
    pub notice: String,
    pub tick: usize,
    pub exit: bool,
    pub bottom: usize,
    pub page: usize,
    pub focus_tool: bool,
    pub mouse_rows: Vec<(u16, usize)>,
    pub mouse_columns: std::ops::Range<u16>,
    pub dragging: bool,
    pub too_small: bool,
    pub visible_request: Option<(String, usize)>,
}
pub struct Voice {
    pub id: String,
    pub session: String,
    pub status: String,
    pub partial: String,
    pub send: bool,
}
impl Ui {
    pub fn chat(&self) -> &Chat {
        self.chats.chat()
    }
    pub fn edit(&mut self) -> &mut Chat {
        self.chats.edit()
    }
    pub fn choices(&self) -> Vec<(String, String)> {
        if self.hide_completion {
            vec![]
        } else {
            menu::suggestions(self.chat())
        }
    }
    pub fn scroll(&mut self, d: isize) {
        let bottom = self.bottom;
        let page = self.page.max(1);
        if let Some(r) = self.chats.requests.items.front_mut() {
            r.scroll = r.scroll.saturating_add_signed(d);
            return;
        }
        if self.login.is_some() {
            self.login_scroll = self.login_scroll.saturating_add_signed(d);
            return;
        }
        if let Some(m) = &mut self.menu {
            if m.notes.is_empty() {
                m.step(d.signum() * d.unsigned_abs().min(page) as isize)
            } else {
                m.scroll = m.scroll.saturating_add_signed(d)
            }
            return;
        }
        let c = self.edit();
        let next = c.top.unwrap_or(bottom).saturating_add_signed(d);
        c.top = (next < bottom).then_some(next);
        if c.top.is_none() {
            c.unread = false;
        }
    }
    fn switch(&mut self, mut chat: Chat) {
        self.generation += 1;
        let id = chat.id().to_string();
        if let Some(previous) = self.chats.map.remove(&id) {
            if previous.active.is_some() {
                chat = previous
            } else {
                chat.draft = previous.draft
            }
        }
        self.chats.map.insert(id.clone(), chat);
        self.chats.current = id;
        self.hide_completion = false;
        self.completion = 0;
        self.menu = None;
    }
    fn error(&mut self, message: String) {
        self.notice = message.clone();
        self.edit().push(Kind::Error, message, "", "")
    }
}

pub struct Reply {
    id: String,
    foreground: bool,
    result: Result<Update>,
}
pub struct App {
    pub ui: Ui,
    pub engine: Arc<Engine>,
    pub jobs: JoinSet<Reply>,
    sending: Option<(String, Draft)>,
    last_interrupt: Option<Instant>,
}
impl App {
    pub async fn start(engine: Arc<Engine>) -> Result<Self> {
        let mut ui = Ui {
            models: engine.models(false).await?,
            sessions: engine.sessions_list()?,
            accounts: engine.accounts_list()?,
            ..Default::default()
        };
        ui.switch(jobs::load(&engine, None).await?);
        let mut app = Self {
            ui,
            engine,
            jobs: JoinSet::new(),
            sending: None,
            last_interrupt: None,
        };
        app.refresh();
        app.catalog();
        Ok(app)
    }
    fn spawn<F>(&mut self, foreground: bool, job: F)
    where
        F: Future<Output = Result<Update>> + Send + 'static,
    {
        let id = self.ui.chats.current.clone();
        self.jobs.spawn(async move {
            Reply {
                id,
                foreground,
                result: job.await,
            }
        });
    }
    fn catalog(&mut self) {
        let e = self.engine.clone();
        self.spawn(
            false,
            async move { Ok(Update::Models(e.models(true).await?)) },
        );
    }
    fn refresh(&mut self) {
        let id = self.ui.chats.current.clone();
        let e = self.engine.clone();
        self.spawn(false, async move {
            Ok(Update::Files(e.workspace_files(id).await?))
        });
        let id = self.ui.chats.current.clone();
        let e = self.engine.clone();
        self.spawn(false, async move {
            Ok(Update::Branch(
                e.git_status(id)
                    .await
                    .ok()
                    .and_then(|g| g.branch.or(g.head))
                    .unwrap_or_default(),
            ))
        });
        self.list();
    }
    fn list(&mut self) {
        let e = self.engine.clone();
        self.spawn(false, async move { Ok(Update::List(e.sessions_list()?)) });
    }
    pub fn complete(&mut self, reply: Reply) {
        let Reply {
            id,
            foreground,
            result,
        } = reply;
        if foreground {
            self.ui.busy = None;
            if self.ui.login.take().is_some() {
                self.catalog()
            }
            if self.ui.chat().compact.is_some() {
                self.ui.edit().compact = None;
                self.ui.edit().context["compacting"] = json!(false);
            }
            if let Some((mid, mut draft)) = self.sending.take()
                && result.is_err()
            {
                let c = self.ui.edit();
                c.queued.retain(|item| item.id != mid);
                draft.edit.insert(&c.draft.edit.text);
                c.draft = draft;
            }
        }
        let update = match result {
            Ok(update) => update,
            Err(err) => {
                if self.ui.chats.current == id {
                    self.ui.error(err.to_string());
                } else if let Some(chat) = self.ui.chats.map.get_mut(&id) {
                    chat.push(Kind::Error, err.to_string(), "", "");
                }
                return;
            }
        };
        match update {
            Update::Switch(chat) => {
                self.ui.switch(*chat);
                self.refresh()
            }
            Update::Files(files) => {
                if let Some(c) = self.ui.chats.map.get_mut(&id) {
                    c.files = files
                }
            }
            Update::Branch(branch) => {
                if let Some(c) = self.ui.chats.map.get_mut(&id) {
                    c.branch = branch
                }
            }
            Update::List(list) => {
                self.ui.sessions = list;
                if let Some(m) = &mut self.ui.menu
                    && m.live_sessions
                {
                    let selected = m.selected();
                    m.rows.retain(|(_, op)| !matches!(op, Action::Open(_)));
                    jobs::sessions(&self.ui.sessions, m);
                    let rows = m.visible();
                    m.index = match selected {
                        Some(Action::Open(id)) => rows
                            .iter()
                            .position(|(_, op)| matches!(op, Action::Open(key) if key == &id))
                            .unwrap_or_default(),
                        _ => m.index.min(rows.len().saturating_sub(1)),
                    };
                    self.ui.mouse_rows.clear();
                }
            }
            Update::Accounts(accounts) => {
                self.ui.accounts = accounts;
                if foreground {
                    self.ui.menu = Some(menu::account_list(&self.ui.accounts));
                } else if let Some(menu) = &mut self.ui.menu
                    && menu.live_accounts
                {
                    menu.refresh_accounts(&self.ui.accounts);
                    self.ui.mouse_rows.clear();
                }
            }
            Update::Models(models) => self.ui.models = models,
            Update::Show(menu) => {
                if menu.title.starts_with("Git") {
                    let e = self.engine.clone();
                    self.spawn(false, async move {
                        Ok(Update::Branch(
                            e.git_status(id).await?.branch.unwrap_or_default(),
                        ))
                    })
                }
                self.ui.menu = Some(*menu);
            }
            Update::Sent | Update::Done => (),
            Update::Note(note) => self.ui.notice = note,
            Update::LoginStatus(text) => {
                if self.ui.login.is_some() {
                    self.ui.login_scroll = 0;
                    self.ui.login_status = text;
                }
            }
            Update::Title(title) => {
                self.ui.edit().meta["title"] = json!(title);
                self.list()
            }
            Update::Access(mode) => self.ui.edit().meta["access"] = json!(mode),
            Update::Config(model, level) => {
                self.ui.edit().meta["model"] = json!(model);
                self.ui.edit().meta["effort"] = json!(level)
            }
            Update::Queued(mid, text) => {
                let chat = self.ui.edit();
                if let Some(text) = text {
                    if let Some(q) = chat.queued.iter_mut().find(|q| q.id == mid) {
                        q.text = text
                    }
                } else {
                    chat.queued.retain(|q| q.id != mid)
                }
                self.ui.menu = Some(menu::queue(chat));
            }
            Update::Attached(result) => {
                self.ui.edit().draft.images.extend(result.added);
                if !result.errors.is_empty() {
                    self.ui.error(result.errors.join("\n"))
                }
            }
            Update::Detached(a) => self.ui.edit().draft.images.retain(|i| i.id != a),
        }
    }
    pub fn event(&mut self, (name, v): Event) {
        match name.as_str() {
            "agent-event" => {
                let reload = matches!(s(&v, "type"), "session_title" | "run_finished");
                let queued = self
                    .ui
                    .menu
                    .as_ref()
                    .filter(|m| m.title == "Очередь")
                    .map(|_| self.ui.chat().queued.len());
                self.ui.chats.reduce(v);
                if reload {
                    self.list()
                }
                if queued.is_some_and(|n| n != self.ui.chat().queued.len()) {
                    self.ui.mouse_rows.clear();
                    self.ui.menu = Some(menu::queue(self.ui.chat()))
                }
            }
            "accounts-changed" | "limits-changed" => {
                let e = self.engine.clone();
                self.spawn(
                    false,
                    async move { Ok(Update::Accounts(e.accounts_list()?)) },
                )
            }
            "login-url" if self.ui.login.is_some() => {
                let url = v.as_str().unwrap_or_default();
                self.ui.login = Some(format!(
                    "Не удалось открыть браузер. Откройте ссылку вручную на этом компьютере:\n{url}"
                ))
            }
            "mcp-changed" => {
                if self
                    .ui
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.title.starts_with("MCP") && m.form.is_none())
                {
                    self.ui.notice = "MCP изменён · откройте /mcp для обновления".into()
                }
            }
            n if n.starts_with("voice_") => self.voice_event(n, v),
            _ => (),
        }
    }
    fn voice_event(&mut self, name: &str, v: Value) {
        let Some(voice) = self.ui.voice.as_mut().filter(|voice| v["id"] == voice.id) else {
            return;
        };
        match name {
            "voice_state" => {
                voice.status = match s(&v, "state") {
                    "recording" => "Запись".into(),
                    "processing" => "Распознавание".into(),
                    "downloading" => format!(
                        "Загрузка {} · {} / {} Б",
                        s(&v, "file"),
                        v["bytes"],
                        v["total"]
                    ),
                    _ => "Подготовка модели".into(),
                }
            }
            "voice_partial" => voice.partial = s(&v, "text").into(),
            "voice_error" => {
                self.ui.voice = None;
                self.ui.error(s(&v, "message").into())
            }
            "voice_final" => {
                let voice = self.ui.voice.take().unwrap();
                if let Some(chat) = self.ui.chats.map.get_mut(&voice.session) {
                    let edit = &mut chat.draft.edit;
                    if !edit.text.is_empty() {
                        edit.insert(" ")
                    }
                    edit.insert(s(&v, "text"));
                    if voice.send
                        && voice.session == self.ui.chats.current
                        && self.ui.busy.is_none()
                    {
                        self.send(None)
                    }
                }
            }
            _ => (),
        }
    }
    fn voice(&mut self) {
        if self.ui.voice.is_some() {
            self.engine.voice_stop();
            return;
        }
        let id = Uuid::new_v4().to_string();
        let send = self.engine.settings_get().is_ok_and(|p| p.voice_send);
        match self.engine.voice_start(id.clone()) {
            Ok(()) => {
                self.ui.voice = Some(Voice {
                    id,
                    session: self.ui.chats.current.clone(),
                    status: "Подготовка".into(),
                    partial: String::new(),
                    send,
                })
            }
            Err(e) => self.ui.error(e.to_string()),
        }
    }
    fn cancel(&mut self) -> bool {
        let e = self.engine.clone();
        if self.ui.login.is_some() {
            self.spawn(false, async move {
                e.cancel_oauth().await?;
                Ok(Update::Done)
            });
            return true;
        }
        if self.ui.voice.take().is_some() {
            e.voice_cancel();
            return true;
        }
        let c = self.ui.chat();
        if let Some(run) = c.active.clone().or(c.compact.clone()) {
            self.spawn(false, async move {
                e.cancel_run(run).await?;
                Ok(Update::Done)
            });
            return true;
        }
        false
    }
    fn action(&mut self, op: Action, input: String) {
        use Action::*;
        let ui = &mut self.ui;
        ui.menu = None;
        match op {
            Close => (),
            Slash(name) => self.slash(&name, &input),
            Insert(text) => ui.edit().draft.edit.insert(&text),
            Confirm(title, next) => {
                let mut m = Menu::new("Подтверждение");
                m.note(title);
                m.add("Отмена", Close);
                m.add("Подтвердить", *next);
                ui.menu = Some(m)
            }
            Prompt(title, initial, next) => {
                let mut m = Menu::new(title);
                m.form = Some((Editor::new(initial), *next));
                ui.menu = Some(m)
            }
            Account(id) => ui.menu = Some(menu::account(&ui.accounts, &id)),
            _ => {
                if ui.busy.is_some() {
                    ui.notice = "Дождитесь завершения операции".into();
                    return;
                }
                ui.busy = Some(match &op {
                    Service(
                        crate::services::Service::Git
                        | crate::services::Service::Push(_)
                        | crate::services::Service::Suggest,
                    ) => "Git",
                    Login(_) => {
                        ui.login = Some("Завершите вход в браузере на этом компьютере.".into());
                        ui.login_scroll = 0;
                        ui.login_status.clear();
                        "Вход"
                    }
                    Compact => "Сжатие",
                    Refresh(_) => "Лимиты",
                    _ => "Выполняю",
                });
                let ctx = ContextData::from(ui.chat(), &ui.models);
                self.spawn(true, jobs::perform(self.engine.clone(), ctx, op, input));
            }
        }
    }
    fn slash(&mut self, name: &str, args: &str) {
        use Action as A;
        if name == "sessions" {
            self.list()
        }
        if name == "accounts" {
            let e = self.engine.clone();
            self.spawn(
                false,
                async move { Ok(Update::Accounts(e.accounts_list()?)) },
            );
        }
        let ui = &mut self.ui;
        let chat = ui.chat();
        let prompt = |label: &str, op: A| {
            if args.is_empty() {
                A::prompt(label, "", op)
            } else {
                op
            }
        };
        let mut immediate = None;
        let menu = match name {
            "help" => menu::palette(chat, true),
            "sessions" => {
                let mut m = Menu::new("Чаты");
                m.live_sessions = true;
                m.search();
                m.add("＋ Новый чат", A::New);
                m.add("Поиск по сообщениям…", A::prompt("Поиск", "", A::Search));
                jobs::sessions(&ui.sessions, &mut m);
                m
            }
            "accounts" => menu::account_list(&ui.accounts),
            "queue" => menu::queue(chat),
            "plan" => {
                let mut m = Menu::new("План");
                if chat.todos.is_empty() {
                    m.note("План пока пуст")
                }
                for t in &chat.todos {
                    m.note(format!(
                        "{}  {}",
                        match s(t, "status") {
                            "completed" => "✓",
                            "in_progress" => "◉",
                            "cancelled" => "×",
                            _ => "○",
                        },
                        s(t, "content")
                    ))
                }
                m
            }
            "model" | "mode" | "effort" => {
                let m = if name == "mode" {
                    menu::modes(chat)
                } else {
                    menu::models(chat, &ui.models, name == "effort")
                };
                if !args.is_empty() {
                    let choice = m.rows.iter().find(|(label, op)| {
                        label.split_whitespace().next() == Some(args)
                            || matches!(op,A::Model(id,_) if name=="model"&&id==args)
                    });
                    if let Some((_, op)) = choice {
                        immediate = Some(op.clone())
                    } else {
                        ui.notice = format!("Нет такого варианта: {args}")
                    }
                }
                m
            }
            "attach" if args.is_empty() => {
                let mut m = Menu::new("Вложения");
                m.add(
                    "Добавить файлы…",
                    A::prompt(
                        "Пути к изображениям через пробел (или в кавычках)",
                        "",
                        A::Attach,
                    ),
                );
                for i in &chat.draft.images {
                    m.add(format!("Убрать {}", i.name), A::Detach(i.id.clone()))
                }
                m
            }
            "quit" => {
                ui.exit = true;
                return;
            }
            "voice" => {
                self.voice();
                return;
            }
            _ => {
                let op = match name {
                    "new" => A::New,
                    "search" => prompt("Поиск по истории", A::Search),
                    "fork" => A::Fork,
                    "rename" if args.is_empty() => {
                        A::prompt("Название чата", s(&chat.meta, "title"), A::Rename)
                    }
                    "rename" => A::Rename,
                    "delete" => A::confirm(
                        format!("Удалить чат «{}»?", s(&chat.meta, "title")),
                        A::Delete,
                    ),
                    "workspaces" => {
                        if args.is_empty() {
                            A::Workspaces
                        } else {
                            A::Workspace(None)
                        }
                    }
                    "compact" => A::Compact,
                    "undo" => A::UndoInfo,
                    "attach" => A::Attach,
                    "git" => Service::Git.into(),
                    "mcp" => Service::Mcp.into(),
                    "settings" => Service::Settings.into(),
                    _ => {
                        ui.notice = "Неизвестная команда · /help".into();
                        return;
                    }
                };
                self.action(op, args.into());
                return;
            }
        };
        if let Some(op) = immediate {
            self.action(op, args.into())
        } else {
            self.ui.menu = Some(menu)
        }
    }
    fn send(&mut self, custom: Option<(String, String)>) {
        let ctx = ContextData::from(self.ui.chat(), &[]);
        let c = self.ui.edit();
        if c.draft.edit.text.trim().is_empty() && c.draft.images.is_empty() {
            return;
        }
        let draft = std::mem::take(&mut c.draft);
        let mid = Uuid::new_v4().to_string();
        let text = draft.edit.text.clone();
        let ids = draft.images.iter().map(|a| a.id.clone()).collect();
        c.queued.push(Queued {
            id: mid.clone(),
            text: text.clone(),
            images: draft
                .images
                .iter()
                .map(|a| format!("[{}]", a.name))
                .collect(),
        });
        self.sending = Some((mid.clone(), draft));
        self.ui.busy = Some("Отправка");
        self.spawn(
            true,
            jobs::send(self.engine.clone(), ctx, mid, text, ids, custom),
        );
    }
    fn submit(&mut self) {
        if self.ui.busy.is_some() {
            self.ui.notice = "Дождитесь завершения операции".into();
            return;
        }
        let text = self.ui.chat().draft.edit.text.trim().to_string();
        let path = text.trim_matches(['"', '\'']);
        if !path.contains('\n')
            && [".png", ".webp", ".gif", ".jpg", ".jpeg"]
                .iter()
                .any(|ext| path.to_lowercase().ends_with(ext))
            && std::path::Path::new(path).is_file()
        {
            self.ui.edit().draft.edit = Editor::default();
            self.action(Action::Attach, path.into());
            return;
        }
        let mut custom = None;
        if let Some(cmd) = text.strip_prefix('/') {
            let (name, args) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
            let args = args.trim();
            if menu::COMMANDS.iter().any(|&(n, _)| n == name) {
                self.ui.edit().draft.edit = Editor::default();
                self.slash(name, args);
                return;
            }
            if self.ui.chat().commands.iter().any(|c| c.name == name) {
                custom = Some((name.into(), args.into()))
            } else {
                self.ui.notice = "Неизвестная команда · /help".into();
                return;
            }
        }
        self.send(custom)
    }
}
