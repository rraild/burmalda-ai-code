use anyhow::{Result, bail, ensure};
use burmalda_core::{Account, Engine};
use chrono::{DateTime, Local};
use clap::Subcommand;
use std::io::{self, Write};

#[derive(Subcommand)]
pub enum Action {
    /// Список аккаунтов в порядке приоритета
    List {
        #[arg(long)]
        json: bool,
    },
    /// Войти через браузер
    Login {
        /// Также скопировать ссылку на вход в буфер обмена
        #[arg(long)]
        copy: bool,
    },
    /// Обновить вход для аккаунта
    Relogin {
        account: String,
        /// Также скопировать ссылку на вход в буфер обмена
        #[arg(long)]
        copy: bool,
    },
    /// Удалить после подтверждения
    Remove { account: String },
    /// Включить аккаунт
    Enable { account: String },
    /// Выключить аккаунт
    Disable { account: String },
    /// Сменить позицию (от 1)
    Move { account: String, priority: usize },
    /// Показать расход лимитов и время сброса
    Limits {
        #[arg(long)]
        refresh: bool,
    },
}

fn find(list: &[Account], key: &str) -> Result<String> {
    if list.iter().any(|a| a.id == key) {
        return Ok(key.into());
    }
    let mut found = list.iter().filter(|a| a.email.eq_ignore_ascii_case(key));
    match (found.next(), found.next()) {
        (None, _) => bail!("Аккаунт не найден. Укажите ID или email из accounts list"),
        (Some(a), None) => Ok(a.id.clone()),
        _ => bail!("Несколько аккаунтов с таким email. Укажите ID"),
    }
}
fn date(t: i64) -> String {
    DateTime::from_timestamp(t, 0)
        .map(|v| v.with_timezone(&Local).format("%d.%m %H:%M").to_string())
        .unwrap_or_default()
}
pub fn limits(a: &Account, short: bool) -> String {
    let mut fields = vec![];
    if let Some(l) = &a.limits {
        for (name, w) in [("5ч", &l.session), ("нед", &l.weekly)] {
            if let Some(w) = w {
                let reset = if short {
                    String::new()
                } else {
                    w.resets_at
                        .map(|t| format!(" · сброс {}", date(t)))
                        .unwrap_or_default()
                };
                fields.push(format!("{name} {:.0}%{reset}", w.used_percent));
            }
        }
    }
    if fields.is_empty() {
        "нет данных".into()
    } else {
        fields.join(" / ")
    }
}

pub fn describe(a: &Account, n: usize) -> String {
    let status = if a.enabled {
        match a.status.as_str() {
            "ok" => "активен",
            "limited" => "лимит",
            "invalid" => "нужен вход",
            other => other,
        }
    } else {
        "выключен"
    };
    let until = a
        .limited_until
        .map(|t| format!(" до {}", date(t)))
        .unwrap_or_default();
    let err = a
        .last_error
        .as_ref()
        .map(|s| format!(" · {s}"))
        .unwrap_or_default();
    format!(
        "{n}. {} · {} · {status}{until} · {}{err}",
        a.email,
        a.plan,
        limits(a, false)
    )
}

pub async fn login(e: &Engine, id: Option<String>) -> burmalda_core::Result<String> {
    match id {
        Some(id) => e.accounts_relogin(id).await,
        None => e.accounts_add_oauth().await,
    }
}

pub async fn run(e: &Engine, action: Action, mut events: crate::Events) -> Result<()> {
    use Action::*;
    let accounts = e.accounts_list()?;
    let id = |key: &str| find(&accounts, key);
    match action {
        List { json: true } => println!("{}", serde_json::to_string_pretty(&accounts)?),
        List { json: false } | Limits { .. } => {
            if matches!(action, Limits { refresh: true }) {
                e.limits_refresh(None).await?;
            }
            let list = e.accounts_list()?;
            if list.is_empty() {
                println!("Нет аккаунтов. Вход: burmalda accounts login")
            }
            for (i, a) in list.iter().enumerate() {
                println!(
                    "{} · ID {}",
                    describe(a, i + 1).replace(char::is_control, " "),
                    a.id
                )
            }
        }
        Login { copy } | Relogin { copy, .. } => {
            let target = if let Relogin { account, .. } = action {
                Some(id(&account)?)
            } else {
                None
            };
            eprintln!("Завершите вход в браузере. Ctrl+C — отменить.");
            let copy_when_ready = async {
                while let Some((name, _)) = events.recv().await {
                    if name == "oauth-ready" {
                        match e.copy_oauth_link().await {
                            Ok(()) => eprintln!("Ссылка на вход скопирована."),
                            Err(err) => eprintln!("{err}"),
                        }
                        break;
                    }
                }
            };
            let login = login(e, target);
            tokio::pin!(login, copy_when_ready);
            let mut copying = copy;
            let result = loop {
                tokio::select! {
                    result = &mut login => break result?,
                    _ = &mut copy_when_ready, if copying => copying = false,
                    _ = tokio::signal::ctrl_c() => {
                        e.cancel_oauth().await?;
                        bail!("Вход отменён")
                    }
                }
            };
            println!("Вход выполнен: {result}");
        }
        Remove { account } => {
            let key = id(&account)?;
            eprint!("Удалить аккаунт {account}? Введите «да»: ");
            io::stderr().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            ensure!(
                matches!(answer.trim().to_lowercase().as_str(), "да" | "yes"),
                "Удаление отменено"
            );
            e.accounts_remove(key)?;
            println!("Аккаунт удалён");
        }
        Enable { ref account } | Disable { ref account } => {
            e.accounts_set_enabled(id(account)?, matches!(action, Enable { .. }))?;
            println!("Статус изменён");
        }
        Move { account, priority } => {
            let key = id(&account)?;
            ensure!(
                (1..=accounts.len()).contains(&priority),
                "Приоритет от 1 до {}",
                accounts.len()
            );
            e.accounts_move(key, priority - 1)?;
            println!("Новая позиция: {priority}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn account(id: &str) -> Account {
        Account {
            id: id.into(),
            email: "test@example.org".into(),
            plan: "Plus".into(),
            priority: 0,
            status: "ok".into(),
            enabled: true,
            last_error: None,
            limited_until: None,
            limits: None,
        }
    }
    #[test]
    fn refreshing_accounts_preserves_identity_and_non_account_rows() {
        use crate::menu::{Action, account_list};
        let mut list = vec![account("first"), account("second")];
        let mut menu = account_list(&list);
        list.reverse();
        menu.refresh_accounts(&list);
        assert!(matches!(menu.selected(), Some(Action::Account(id)) if id == "first"));
        menu.step(1);
        menu.refresh_accounts(&[]);
        assert!(matches!(menu.selected(), Some(Action::Login(None))));
    }
    #[test]
    fn email_is_unambiguous_or_requires_id() {
        let list = [account("first"), account("second")];
        assert!(find(&list, "test@example.org").is_err());
        assert_eq!(find(&list[..1], "TEST@example.org").unwrap(), "first");
        assert_eq!(find(&list, "second").unwrap(), "second");
    }
}
