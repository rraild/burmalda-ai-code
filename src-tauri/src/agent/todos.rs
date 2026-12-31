use crate::{Backend, db, events::Events, tools::Output};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const MAX_TODOS: usize = 50;
const MAX_CONTENT: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub id: String,
    pub content: String,
    pub status: String,
    pub priority: String,
}

// The model replaces the plan as a whole, like OpenCode's todowrite. Unknown
// statuses and empty items are rejected so the persisted plan stays clean.
pub fn parse(args: &Value) -> Result<Vec<Todo>> {
    let items = args
        .get("todos")
        .and_then(Value::as_array)
        .context("Укажите список todos")?;
    ensure!(
        items.len() <= MAX_TODOS,
        "В плане может быть не больше {MAX_TODOS} задач"
    );
    let mut todos = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let number = index + 1;
        let object = item
            .as_object()
            .with_context(|| format!("Задача {number} должна быть объектом"))?;
        let content = object
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        ensure!(!content.is_empty(), "Задача {number}: укажите content");
        ensure!(
            content.chars().count() <= MAX_CONTENT,
            "Задача {number}: текст длиннее {MAX_CONTENT} символов"
        );
        let status = match object
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending")
        {
            status @ ("pending" | "in_progress" | "completed" | "cancelled") => status,
            other => bail!("Задача {number}: неизвестный статус {other}"),
        };
        let priority = match object
            .get("priority")
            .and_then(Value::as_str)
            .unwrap_or("medium")
        {
            priority @ ("high" | "medium" | "low") => priority,
            other => bail!("Задача {number}: неизвестный приоритет {other}"),
        };
        let mut id = object
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty() && id.len() <= 64)
            .map(str::to_owned)
            .unwrap_or_else(db::id);
        if !seen.insert(id.clone()) {
            id = db::id();
            seen.insert(id.clone());
        }
        todos.push(Todo {
            id,
            content: content.to_owned(),
            status: status.to_owned(),
            priority: priority.to_owned(),
        });
    }
    Ok(todos)
}

pub fn summary(todos: &[Todo]) -> String {
    if todos.is_empty() {
        return "План очищен.".into();
    }
    let count = |status: &str| todos.iter().filter(|todo| todo.status == status).count();
    let mut parts = Vec::new();
    for (label, status) in [
        ("в работе", "in_progress"),
        ("выполнено", "completed"),
        ("отменено", "cancelled"),
        ("ожидает", "pending"),
    ] {
        let count = count(status);
        if count > 0 {
            parts.push(format!("{label}: {count}"));
        }
    }
    format!("Задач в плане: {} ({}).", todos.len(), parts.join(", "))
}

pub fn format(todos: &[Todo]) -> String {
    if todos.is_empty() {
        return "План пуст.".into();
    }
    let mut text = String::from("План:");
    for (index, todo) in todos.iter().enumerate() {
        let mark = match todo.status.as_str() {
            "completed" => "x",
            "in_progress" => "~",
            "cancelled" => "-",
            _ => " ",
        };
        text.push_str(&format!(
            "\n{}. [{mark}] {} ({}, {})",
            index + 1,
            todo.content,
            todo.status,
            todo.priority
        ));
    }
    text
}

fn store(state: &Backend, session: &str, todos: &[Todo]) -> Result<Vec<Value>> {
    let values = todos
        .iter()
        .map(serde_json::to_value)
        .collect::<std::result::Result<Vec<Value>, _>>()?;
    state.db.save_todos(session, &values)?;
    Ok(values)
}

pub fn write(state: &Backend, e: &Events, args: &Value) -> Output {
    let result = (|| -> Result<String> {
        let todos = parse(args)?;
        let values = store(state, &e.session, &todos)?;
        e.emit("todo_update", json!({"todos": values}));
        Ok(summary(&todos))
    })();
    match result {
        Ok(output) => Output {
            output,
            ..Default::default()
        },
        Err(error) => Output::fail(format!("{error:#}")),
    }
}

pub fn read(state: &Backend, e: &Events) -> Output {
    match state.db.todos(&e.session) {
        Ok(values) => {
            let todos: Vec<Todo> = values
                .iter()
                .filter_map(|value| serde_json::from_value(value.clone()).ok())
                .collect();
            e.emit("todo_update", json!({"todos": values}));
            Output {
                output: format(&todos),
                ..Default::default()
            }
        }
        Err(error) => Output::fail(format!("{error:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn sample() -> Vec<Todo> {
        vec![
            Todo {
                id: "a".into(),
                content: "Изучить проект".into(),
                status: "completed".into(),
                priority: "high".into(),
            },
            Todo {
                id: "b".into(),
                content: "Написать тесты".into(),
                status: "in_progress".into(),
                priority: "medium".into(),
            },
            Todo {
                id: "c".into(),
                content: "Убрать черновик".into(),
                status: "cancelled".into(),
                priority: "low".into(),
            },
        ]
    }

    #[test]
    fn parses_defaults_ids_and_clears() {
        let todos = parse(&json!({
            "todos": [
                {"content": "  Первая  ", "status": "in_progress", "id": "keep"},
                {"content": "Вторая"},
                {"content": "Третья", "id": "keep", "priority": "high"},
            ]
        }))
        .unwrap();
        assert_eq!(todos.len(), 3);
        assert_eq!(todos[0].id, "keep");
        assert_eq!(todos[0].content, "Первая");
        assert_eq!(todos[0].priority, "medium");
        assert_eq!(todos[1].status, "pending");
        assert_eq!(todos[1].priority, "medium");
        assert_ne!(todos[2].id, "keep");
        assert_eq!(todos[2].priority, "high");
        assert!(parse(&json!({"todos": []})).unwrap().is_empty());
    }

    #[test]
    fn rejects_malformed_items() {
        for bad in [
            json!({}),
            json!({"todos": "x"}),
            json!({"todos": [{"content": "  "}]}),
            json!({"todos": [{"content": "a", "status": "done"}]}),
            json!({"todos": [{"content": "a", "priority": "urgent"}]}),
            json!({"todos": ["plain"]}),
            json!({"todos": [{"content": "x".repeat(MAX_CONTENT + 1)}]}),
            json!({"todos": (0..=MAX_TODOS).map(|i| json!({"content": format!("t{i}")})).collect::<Vec<_>>()}),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn describes_progress_and_list() {
        let todos = sample();
        let progress = summary(&todos);
        assert!(progress.contains("Задач в плане: 3"), "{progress}");
        assert!(progress.contains("в работе: 1"), "{progress}");
        assert!(progress.contains("выполнено: 1"), "{progress}");
        assert!(progress.contains("отменено: 1"), "{progress}");
        assert!(!progress.contains("ожидает"), "{progress}");
        let text = format(&todos);
        assert!(
            text.contains("1. [x] Изучить проект (completed, high)"),
            "{text}"
        );
        assert!(text.contains("2. [~] Написать тесты"), "{text}");
        assert!(text.contains("3. [-] Убрать черновик"), "{text}");
        assert_eq!(summary(&[]), "План очищен.");
        assert_eq!(format(&[]), "План пуст.");
    }

    #[test]
    fn plan_is_persisted_and_removed_with_session() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::new(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let (w, _) = db.ensure_default_workspace(&d.path().join("def")).unwrap();
        let s = db.create(Some(&w)).unwrap();
        let todos = sample();
        let values: Vec<Value> = todos
            .iter()
            .map(|todo| serde_json::to_value(todo).unwrap())
            .collect();
        db.save_todos(&s, &values).unwrap();
        let loaded = db.todos(&s).unwrap();
        assert_eq!(loaded, values);
        // Replacing the plan overwrites the previous one.
        db.save_todos(&s, &[]).unwrap();
        assert!(db.todos(&s).unwrap().is_empty());
        db.save_todos(&s, &values).unwrap();
        db.conn()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id=?", [&s])
            .unwrap();
        assert!(db.todos(&s).unwrap().is_empty());
        // Saving a plan for a deleted chat fails through the foreign key.
        assert!(db.save_todos(&s, &values).is_err());
    }
}
