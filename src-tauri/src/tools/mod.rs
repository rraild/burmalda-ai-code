pub mod access;
mod bash;
mod edit;
mod fs;
mod grep;
use access::Access;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub fn schemas() -> Vec<Value> {
    let s = json!({"type":"string"});
    let n = json!({"type":"integer","minimum":1});
    let b = json!({"type":"boolean"});
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| json!({"type":"function","name":name,"description":description,"parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false},"strict":false});
    vec![
        tool(
            "write_file",
            "Create or replace a UTF-8 file.",
            json!({"path":s,"content":s}),
            &["path", "content"],
        ),
        tool(
            "edit_file",
            "Replace one exact match or all matches when replace_all is true.",
            json!({"path":s,"old_string":s,"new_string":s,"replace_all":b}),
            &["path", "old_string", "new_string"],
        ),
        tool(
            "bash",
            "Run PowerShell on Windows, bash on Unix, at project root. Timeout 120s, max 600s.",
            json!({"command":s,"timeout_sec":n}),
            &["command"],
        ),
        tool(
            "read_file",
            "Read a UTF-8 file, with 1-based line numbers. Default limit: 2000.",
            json!({"path":s,"offset":n,"limit":n}),
            &["path"],
        ),
        tool(
            "list_dir",
            "List paths below a directory. Defaults: project root, depth 1.",
            json!({"path":s,"depth":n}),
            &[],
        ),
        tool(
            "glob",
            "Find files matching a glob.",
            json!({"path":s,"pattern":s}),
            &["pattern"],
        ),
        tool(
            "grep",
            "Find lines by regex or literal, optionally filtered by a file glob.",
            json!({"path":s,"pattern":s,"include":s,"case_insensitive":b,"literal":b}),
            &["pattern"],
        ),
    ]
}

#[derive(Default)]
pub struct Output {
    pub output: String,
    pub diff: Option<String>,
    pub error: bool,
}
impl Output {
    pub fn fail(error: impl ToString) -> Self {
        Self {
            output: error.to_string(),
            error: true,
            diff: None,
        }
    }
}
fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .with_context(|| format!("Не указан параметр {key}"))
}
fn execute(
    root: &Path,
    name: &str,
    args: &Value,
    stop: &CancellationToken,
    mode: Access,
) -> Result<Output> {
    let output = match name {
        "edit_file" | "write_file" => return edit::change(root, name, args, stop, mode),
        "read_file" => fs::read(
            &fs::target(root, arg(args, "path")?, mode)?,
            args["offset"].as_u64().unwrap_or(1) as usize,
            args["limit"].as_u64().unwrap_or(2000) as usize,
        )?,
        "list_dir" | "grep" | "glob" => grep::search(root, name, args, stop, mode)?,
        _ => bail!("Неизвестный инструмент: {name}"),
    };
    Ok(Output {
        output: clip(&output),
        ..Default::default()
    })
}
fn clip(output: &str) -> String {
    let mut clipped = output.chars().take(100_000).collect::<String>();
    if clipped.len() < output.len() {
        clipped.push_str("\n… вывод обрезан")
    }
    clipped
}
pub async fn run(
    root: &Path,
    name: &str,
    args: &Value,
    stop: &CancellationToken,
    mode: Access,
    emit: impl FnMut(&str),
) -> Output {
    if name == "bash" {
        let Ok(command) = arg(args, "command") else {
            return Output::fail("Не указана команда");
        };
        return bash::run(
            root,
            command,
            args["timeout_sec"].as_u64().unwrap_or(120),
            stop,
            emit,
        )
        .await
        .unwrap_or_else(Output::fail);
    }
    let (root, name, args, cancel) = (root.to_owned(), name.to_owned(), args.clone(), stop.clone());
    let worker = tokio::task::spawn_blocking(move || execute(&root, &name, &args, &cancel, mode));
    match worker.await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => Output::fail(format!("{e:#}")),
        Err(_) => Output::fail("Инструмент завершился с ошибкой"),
    }
}
