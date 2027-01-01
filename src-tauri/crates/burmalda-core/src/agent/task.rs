use super::prompt;
use super::runner::{self, Options};
use crate::{
    Engine,
    error::Error,
    events::Events,
    llm::types,
    tools::{self, Output},
};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub const MAX_DESCRIPTION: usize = 200;
pub const MAX_PROMPT: usize = 20_000;
pub const MAX_SUMMARY: usize = 20_000;
const MAX_STEPS: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    General,
    Explore,
}

#[derive(Debug)]
pub struct Spec {
    pub description: String,
    pub prompt: String,
    pub kind: Kind,
}

pub fn parse(args: &Value) -> Result<Spec> {
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    ensure!(
        !description.is_empty(),
        "Не указано описание задачи (description)"
    );
    ensure!(
        description.chars().count() <= MAX_DESCRIPTION,
        "Описание задачи длиннее {MAX_DESCRIPTION} символов"
    );
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    ensure!(
        !prompt.is_empty(),
        "Не указана задача для дочернего агента (prompt)"
    );
    ensure!(
        prompt.chars().count() <= MAX_PROMPT,
        "Задача длиннее {MAX_PROMPT} символов"
    );
    let kind = match args
        .get("subagent_type")
        .and_then(Value::as_str)
        .unwrap_or("general")
    {
        "" | "general" => Kind::General,
        "explore" => Kind::Explore,
        other => bail!("Неизвестный тип дочернего агента: {other}. Доступны general и explore"),
    };
    Ok(Spec {
        description: description.to_owned(),
        prompt: prompt.to_owned(),
        kind,
    })
}

// Child agents get the same tool catalogue minus the meta tools that belong to
// the chat itself. `explore` is read-only: it can inspect the project and the
// web but cannot change anything.
fn allowed(kind: Kind, name: &str) -> bool {
    if matches!(name, "task" | "question" | "todowrite" | "todoread") {
        return false;
    }
    match kind {
        Kind::General => true,
        Kind::Explore => matches!(
            name,
            "read_file" | "list_dir" | "glob" | "grep" | "skill" | "webfetch"
        ),
    }
}

pub fn schemas(kind: Kind, mcp: &[Value]) -> Vec<Value> {
    tools::schemas()
        .into_iter()
        .chain(mcp.iter().cloned())
        .filter(|tool| allowed(kind, tool["name"].as_str().unwrap_or_default()))
        .collect()
}

fn clip_summary(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return "Дочерний агент завершил задачу без итогового ответа.".into();
    }
    if text.chars().count() <= MAX_SUMMARY {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(MAX_SUMMARY).collect();
    clipped.push_str("\n… сводка обрезана");
    clipped
}

// Runs a child agent in its own context and emits its progress under `task_id`.
// The parent turn pauses until the child returns a summary; nothing from the
// child's transcript is written to the chat history.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    state: &std::sync::Arc<Engine>,
    e: &Events,
    root: &Path,
    default_workspace: bool,
    options: &Options,
    args: &Value,
    stop: &CancellationToken,
    task_id: &str,
    catalog: &crate::mcp::Catalog,
) -> Output {
    let spec = match parse(args) {
        Ok(spec) => spec,
        Err(error) => return Output::fail(format!("{error:#}")),
    };
    if stop.is_cancelled() {
        return Output::fail("Операция отменена");
    }
    let nested = e.nested(task_id.to_owned());
    let mut developer = prompt::child_instructions(
        root,
        default_workspace,
        &options.model.id,
        &options.model.name,
        options.access,
        spec.kind == Kind::Explore,
    );
    developer.push_str(&super::context::Context::load(root).prompt_section());
    let schemas = schemas(spec.kind, &catalog.schemas);
    prompt::append_mcp(&mut developer, &schemas);
    let input = vec![types::message("user", &spec.prompt)];
    // Child agents compact in memory only: boundaries carry no stored seq.
    let bounds = vec![super::compact::Boundary {
        start: 0,
        seq: None,
        user: true,
    }];
    // Boxed to break the async recursion between the shared loop and `task`.
    let result = Box::pin(runner::run_loop(
        state,
        &nested,
        root,
        default_workspace,
        options,
        input,
        stop,
        developer,
        schemas,
        catalog,
        MAX_STEPS,
        true,
        bounds,
    ))
    .await;
    match result {
        Ok(summary) => Output {
            output: clip_summary(&summary),
            ..Default::default()
        },
        Err(Error::Cancelled) => Output::fail("Операция отменена"),
        Err(error) => Output::fail(format!("Дочерний агент «{}»: {error}", spec.description)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_task_and_defaults_to_general() {
        let spec =
            parse(&json!({"description": "  Изучить проект  ", "prompt": " Найди точку входа "}))
                .unwrap();
        assert_eq!(spec.description, "Изучить проект");
        assert_eq!(spec.prompt, "Найди точку входа");
        assert_eq!(spec.kind, Kind::General);
        let explore = parse(&json!({
            "description": "Найти файлы",
            "prompt": "Где лежат тесты?",
            "subagent_type": "explore"
        }))
        .unwrap();
        assert_eq!(explore.kind, Kind::Explore);
        let empty_type = parse(&json!({
            "description": "a",
            "prompt": "b",
            "subagent_type": ""
        }))
        .unwrap();
        assert_eq!(empty_type.kind, Kind::General);
    }

    #[test]
    fn rejects_bad_task_arguments() {
        for args in [
            json!({}),
            json!({"description": "  ", "prompt": "b"}),
            json!({"description": "a", "prompt": ""}),
            json!({"description": "a".repeat(MAX_DESCRIPTION + 1), "prompt": "b"}),
            json!({"description": "a", "prompt": "b".repeat(MAX_PROMPT + 1)}),
            json!({"description": "a", "prompt": "b", "subagent_type": "unknown"}),
        ] {
            assert!(parse(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn child_catalog_excludes_chat_tools_and_explore_is_read_only() {
        let mcp = [json!({"name":"mcp__x__y"})];
        let general = schemas(Kind::General, &mcp);
        let names: Vec<&str> = general
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        let total = tools::schemas().len();
        assert_eq!(names.len(), total - 4 + mcp.len());
        assert!(names.contains(&"mcp__x__y"));
        for excluded in ["task", "question", "todowrite", "todoread"] {
            assert!(!names.contains(&excluded), "{excluded}");
        }
        for included in [
            "read_file",
            "write_file",
            "edit_file",
            "apply_patch",
            "bash",
            "webfetch",
            "skill",
            "browser_open",
        ] {
            assert!(names.contains(&included), "{included}");
        }
        let explore = schemas(Kind::Explore, &mcp);
        let names: Vec<&str> = explore
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(
            names,
            ["webfetch", "skill", "read_file", "list_dir", "glob", "grep"]
        );
    }

    #[test]
    fn summary_is_clipped_and_never_empty() {
        assert_eq!(
            clip_summary("  "),
            "Дочерний агент завершил задачу без итогового ответа."
        );
        assert_eq!(clip_summary("  Готово: 2 файла. "), "Готово: 2 файла.");
        let long = clip_summary(&"я".repeat(MAX_SUMMARY + 50));
        assert!(long.ends_with("\n… сводка обрезана"));
        assert_eq!(
            long.chars().count(),
            MAX_SUMMARY + "\n… сводка обрезана".chars().count()
        );
    }
}
