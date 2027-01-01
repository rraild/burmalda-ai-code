//! All operations that can touch disk, network or subprocesses run outside the input loop.
use crate::{
    accounts, editor,
    menu::{Action, Menu},
    services,
    state::{Chat, array, s},
};
use anyhow::{Context, Result, bail, ensure};
use burmalda_core::{Account, Engine, ImportResult, Model};
use serde_json::Value;
use std::{path::Path, sync::Arc};

pub enum Update {
    Show(Box<Menu>),
    Switch(Box<Chat>),
    Sent,
    Note(String),
    LoginStatus(String),
    Accounts(Vec<Account>),
    Models(Vec<Model>),
    Files(Vec<String>),
    Branch(String),
    List(Vec<Value>),
    Attached(ImportResult),
    Detached(String),
    Queued(String, Option<String>),
    Config(String, String),
    Access(String),
    Title(String),
    Done,
}
pub async fn load(e: &Engine, id: Option<String>) -> Result<Chat> {
    let list = e.sessions_list()?;
    let id = match id.or_else(|| list.first().map(|v| s(v, "id").into())) {
        Some(id) => id,
        None => e.sessions_create(None)?,
    };
    let meta = e
        .sessions_list()?
        .into_iter()
        .find(|v| v["id"] == id)
        .context("Чат не найден")?;
    let workspace = e
        .workspace_list()?
        .into_iter()
        .find(|v| v["id"] == meta["workspaceId"])
        .context("Папка чата не найдена")?;
    let mut chat = Chat {
        meta,
        workspace,
        commands: e.commands_list(id.clone()).unwrap_or_default(),
        context: e.context_get(id.clone())?,
        todos: e.todos_list(id.clone())?,
        ..Default::default()
    };
    let history = serde_json::to_value(e.sessions_messages(id).await?)?;
    chat.history(array(&history));
    Ok(chat)
}

pub fn sessions(list: &[Value], menu: &mut Menu) {
    for v in list {
        let snippet = s(v, "snippet");
        let suffix = if snippet.is_empty() {
            String::new()
        } else {
            format!(" · {snippet}")
        };
        menu.add(
            format!("◫  {}{suffix}", s(v, "title")),
            Action::Open(s(v, "id").into()),
        )
    }
}

pub struct ContextData {
    pub id: String,
    pub model: String,
    pub workspace: Option<String>,
    pub models: Vec<Model>,
}
impl ContextData {
    pub fn from(c: &Chat, models: &[Model]) -> Self {
        Self {
            id: c.id().into(),
            model: s(&c.meta, "model").into(),
            workspace: c.workspace["id"].as_str().map(str::to_owned),
            models: models.to_vec(),
        }
    }
}

pub async fn perform(
    e: Arc<Engine>,
    ctx: ContextData,
    op: Action,
    input: String,
) -> Result<Update> {
    use Action::*;
    let ContextData {
        id,
        model,
        workspace,
        models,
    } = ctx;
    match op {
        Service(op) => {
            return Ok(Update::Show(Box::new(
                services::run(&e, id, op, input, &models).await?,
            )));
        }
        Search => {
            let mut menu = Menu::new("Результаты поиска");
            let list = e.sessions_search(input)?;
            if list.is_empty() {
                menu.note("Ничего не найдено")
            }
            sessions(&list, &mut menu);
            return Ok(Update::Show(Box::new(menu)));
        }
        Workspaces => {
            let mut m = Menu::new("Рабочая папка");
            if let Ok(path) = std::env::current_dir() {
                let path = path.display().to_string();
                m.add(
                    format!("Текущая · {path}"),
                    Action::confirm(format!("Выбрать {path}?"), Action::Workspace(Some(path))),
                )
            }
            m.add(
                "Добавить путь…",
                Action::prompt("Путь к папке", "", Workspace(None)),
            );
            for w in e.workspace_list()? {
                m.add(s(&w, "path"), Workspace(Some(s(&w, "path").into())))
            }
            return Ok(Update::Show(Box::new(m)));
        }
        Open(_) | New | Fork | Delete | Workspace(_) => {
            let next = match op {
                Open(next) => Some(next),
                New => Some(e.sessions_create(workspace)?),
                Fork => Some(e.sessions_fork(id, None).await?),
                Delete => {
                    e.sessions_delete(id).await?;
                    None
                }
                Workspace(path) => {
                    let path = path.unwrap_or_else(|| input.trim().trim_matches('"').into());
                    ensure!(!path.is_empty(), "Введите путь");
                    let ws = e.workspace_add(path)?;
                    e.sessions_workspace(id.clone(), Some(s(&ws, "id").into()))
                        .await?;
                    Some(id)
                }
                _ => unreachable!(),
            };
            return Ok(Update::Switch(Box::new(load(&e, next).await?)));
        }
        Rename => {
            e.sessions_rename(id, input.clone())?;
            return Ok(Update::Title(input.trim().into()));
        }
        Model(name, level) => {
            e.sessions_model(id, name.clone(), level.clone()).await?;
            return Ok(Update::Config(name, level));
        }
        Mode(mode) => {
            e.sessions_access(id, mode).await?;
            return Ok(Update::Access(mode.as_str().into()));
        }
        Compact => {
            e.compact_session(id, model).await?;
            return Ok(Update::Note("Контекст сжат".into()));
        }
        UndoInfo => {
            let info = e.undo_info(id)?;
            let mut m = Menu::new("Откат последнего хода");
            if info.files.is_empty() {
                m.note("Нет изменений для отката")
            } else {
                for file in info.files {
                    m.note(format!(
                        "{} · {} {}",
                        file.path,
                        file.change,
                        if file.conflict {
                            "(конфликт)"
                        } else {
                            ""
                        }
                    ))
                }
                m.add(
                    "Откатить",
                    Action::confirm(
                        "Восстановить файлы? Конфликты будут пропущены.",
                        Undo(info.run_id),
                    ),
                );
            }
            return Ok(Update::Show(Box::new(m)));
        }
        Undo(run) => {
            let res = e.undo_turn(id, run).await?;
            let mut m = Menu::new("Откат");
            m.note(format!("Восстановлено: {}", res.reverted.len()));
            for item in res.skipped {
                m.note(format!("{} · {}", item.path, item.reason))
            }
            return Ok(Update::Show(Box::new(m)));
        }
        QueueSend(mid) => {
            e.queue_send(id, mid).await?;
            return Ok(Update::Done);
        }
        QueueDelete(mid) => {
            e.queue_delete(id, mid.clone()).await?;
            return Ok(Update::Queued(mid, None));
        }
        QueueEdit(mid) => {
            e.queue_edit(id, mid.clone(), input.clone()).await?;
            return Ok(Update::Queued(mid, Some(input.trim().into())));
        }
        Attach => {
            let paths = if Path::new(&input).is_file() {
                vec![input]
            } else {
                editor::paths(&input).map_err(anyhow::Error::msg)?
            };
            ensure!(!paths.is_empty(), "Укажите файл");
            return Ok(Update::Attached(e.attachments_add_files(id, paths).await?));
        }
        Detach(a) => {
            e.attachments_remove(a.clone()).await?;
            return Ok(Update::Detached(a));
        }
        Login(target) => {
            accounts::login(&e, target).await?;
        }
        Remove(key) => e.accounts_remove(key)?,
        Enable(key, on) => e.accounts_set_enabled(key, on)?,
        Move(key, rank) => e.accounts_move(key, rank)?,
        Refresh(key) => e.limits_refresh(key).await?,
        _ => bail!("Действие недоступно"),
    }
    Ok(Update::Accounts(e.accounts_list()?))
}

pub async fn send(
    e: Arc<Engine>,
    ctx: ContextData,
    mid: String,
    text: String,
    ids: Vec<String>,
    custom: Option<(String, String)>,
) -> Result<Update> {
    let text = match custom {
        Some((name, args)) => e.commands_expand(ctx.id.clone(), name, args)?,
        None => text,
    };
    e.send_message(ctx.id, mid, text, ctx.model, Some(ids))
        .await?;
    Ok(Update::Sent)
}
