pub mod access;
pub(crate) mod bash;
mod edit;
mod fs;
mod grep;
mod patch;
mod webfetch;
use crate::attachments;
use access::Access;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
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
            "Run PowerShell on Windows, bash on Unix, in the project root (or cwd). Timeout 120s, max 600s. Optional env object adds environment variables.",
            json!({"command":s,"timeout_sec":n,"cwd":s,"env":{"type":"object","additionalProperties":{"type":"string"}}}),
            &["command"],
        ),
        tool(
            "apply_patch",
            "Apply a unified diff to one or more text files. Paths are relative to the project root. Supports creating, editing and deleting files; renames are not supported.",
            json!({"patch":s}),
            &["patch"],
        ),
        tool(
            "webfetch",
            "Fetch an http/https URL and return readable content. format is markdown (default) or text; responses are limited to 2 MiB and 100 000 characters.",
            json!({"url":s,"format":{"type":"string","enum":["text","markdown"]},"timeout_sec":n}),
            &["url"],
        ),
        tool(
            "skill",
            "Load the full instructions of an available skill by name. Use it when the task matches a skill from the system prompt.",
            json!({"name":s}),
            &["name"],
        ),
        tool(
            "todowrite",
            "Replace the task plan for this chat and show it in the plan panel. Use it for multi-step work and update statuses as you go. At most 50 items.",
            json!({
                "todos": {
                    "type": "array",
                    "maxItems": 50,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": s,
                            "content": s,
                            "status": {"type": "string", "enum": ["pending", "in_progress", "completed", "cancelled"]},
                            "priority": {"type": "string", "enum": ["high", "medium", "low"]}
                        },
                        "required": ["content", "status"],
                        "additionalProperties": false
                    }
                }
            }),
            &["todos"],
        ),
        tool(
            "todoread",
            "Read the current task plan of this chat.",
            json!({}),
            &[],
        ),
        tool(
            "question",
            "Ask the user one or more multiple-choice questions and wait for the answers. Use it only when you cannot continue without the user's decision. Each question needs 2-8 options with a label and optional description; multiple allows selecting several options; the user can also type a custom answer.",
            json!({
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 5,
                    "items": {
                        "type": "object",
                        "properties": {
                            "header": s,
                            "question": s,
                            "options": {
                                "type": "array",
                                "minItems": 2,
                                "maxItems": 8,
                                "items": {
                                    "type": "object",
                                    "properties": {"label": s, "description": s},
                                    "required": ["label"],
                                    "additionalProperties": false
                                }
                            },
                            "multiple": b
                        },
                        "required": ["question", "options"],
                        "additionalProperties": false
                    }
                }
            }),
            &["questions"],
        ),
        tool(
            "task",
            "Delegate a self-contained subtask to a child agent with its own context and tools. The child cannot ask the user, spawn tasks or change the chat plan; it returns a concise summary. subagent_type=explore is read-only (read_file, list_dir, glob, grep, skill, webfetch); general has the full file, bash, webfetch, skill and browser tools.",
            json!({"description":s,"prompt":s,"subagent_type":{"type":"string","enum":["general","explore"]}}),
            &["description", "prompt"],
        ),
        tool(
            "read_file",
            "Read a UTF-8 file, with 1-based line numbers. Default limit: 2000. PNG, JPEG, WebP and GIF images are returned as image content.",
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
        tool(
            "browser_open",
            "Open an http/https URL in this chat's browser tab and return a page snapshot with element refs. The browser closes when the turn ends.",
            json!({"url":s}),
            &["url"],
        ),
        tool(
            "browser_snapshot",
            "Return the current page URL, title, visible text and interactive elements with ref ids (e1, e2, ...).",
            json!({}),
            &[],
        ),
        tool(
            "browser_click",
            "Click an element by ref from browser_snapshot or by a CSS selector, then return a fresh snapshot.",
            json!({"ref":s,"selector":s}),
            &[],
        ),
        tool(
            "browser_type",
            "Replace the contents of a text field (ref) with text; optionally press Enter to submit.",
            json!({"ref":s,"text":s,"submit":b}),
            &["ref", "text"],
        ),
        tool(
            "browser_key",
            "Press one key: Enter, Escape, Tab, Backspace, Delete, ArrowUp/Down/Left/Right, Home, End, PageUp, PageDown, Space, or a single character.",
            json!({"key":s}),
            &["key"],
        ),
        tool(
            "browser_scroll",
            "Scroll the page or a scrollable element (ref) by delta pixels; defaults to 600.",
            json!({"ref":s,"delta":{"type":"integer"}}),
            &[],
        ),
        tool(
            "browser_wait",
            "Wait for ms, or until text appears or selector matches (ms is the timeout when text or selector is given).",
            json!({"ms":{"type":"integer","minimum":1},"text":s,"selector":s}),
            &[],
        ),
        tool(
            "browser_screenshot",
            "Capture a PNG screenshot of the viewport (or the full page). Vision models receive the image; other models receive a text snapshot with a note.",
            json!({"fullPage":b}),
            &[],
        ),
        tool(
            "browser_back",
            "Go back to the previous page in the browser history and return a snapshot.",
            json!({}),
            &[],
        ),
        tool(
            "browser_close",
            "Close this chat's browser and delete its temporary profile.",
            json!({}),
            &[],
        ),
        tool(
            "browser_eval",
            "Evaluate JavaScript in the page and return the JSON result. Available only in Full access mode.",
            json!({"expression":s}),
            &["expression"],
        ),
    ]
}

#[derive(Debug, Default)]
pub struct Output {
    pub output: String,
    pub diff: Option<String>,
    pub error: bool,
    // Model-ready image content items: { mediaType, dataUrl, name }.
    pub images: Vec<Value>,
}
impl Output {
    pub fn fail(error: impl ToString) -> Self {
        Self {
            output: error.to_string(),
            error: true,
            ..Default::default()
        }
    }
}
// Files a modifying tool is about to touch, resolved the same way the tool
// itself resolves them. Used to snapshot originals before the call.
pub(crate) fn mutation_targets(
    root: &Path,
    name: &str,
    args: &Value,
    mode: Access,
) -> Result<Vec<(String, PathBuf)>> {
    let paths: Vec<String> = match name {
        "write_file" | "edit_file" => vec![arg(args, "path")?.to_owned()],
        "apply_patch" => patch::paths(arg(args, "patch")?)?,
        _ => return Ok(vec![]),
    };
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for path in paths {
        let target = fs::target(root, &path, mode)?;
        if !seen.insert(target.clone()) {
            continue;
        }
        let display = match target.strip_prefix(root) {
            Ok(relative) if !relative.as_os_str().is_empty() => relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            _ => target.to_string_lossy().to_string(),
        };
        targets.push((display, target));
    }
    Ok(targets)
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
        "apply_patch" => return patch::apply(root, args, stop, mode),
        "skill" => crate::agent::context::skill_tool(root, args)?,
        "read_file" => {
            let path = fs::target(root, arg(args, "path")?, mode)?;
            if attachments::looks_like_image(&path) {
                ensure!(!stop.is_cancelled(), "Операция отменена");
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("image");
                let (media_type, data_url, width, height) =
                    attachments::image_content(&path, name)?;
                return Ok(Output {
                    output: format!(
                        "Изображение {name}: {width}×{height}, {media_type}. Содержимое передано как изображение."
                    ),
                    images: vec![
                        json!({"mediaType": media_type, "dataUrl": data_url, "name": name}),
                    ],
                    ..Default::default()
                });
            }
            fs::read(
                &path,
                args["offset"].as_u64().unwrap_or(1) as usize,
                args["limit"].as_u64().unwrap_or(2000) as usize,
            )?
        }
        "list_dir" | "grep" | "glob" => grep::search(root, name, args, stop, mode)?,
        _ => bail!("Неизвестный инструмент: {name}"),
    };
    Ok(Output {
        output: clip(&output),
        ..Default::default()
    })
}
fn bash_options(
    root: &Path,
    args: &Value,
    mode: Access,
) -> Result<(std::path::PathBuf, Vec<(String, String)>)> {
    let cwd = match args
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(cwd) => {
            let path = fs::target(root, cwd, mode)?;
            ensure!(path.is_dir(), "cwd не является каталогом");
            path
        }
        None => root.to_owned(),
    };
    let mut env = Vec::new();
    match args.get("env") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (key, value) in map {
                ensure!(
                    !key.is_empty() && !key.contains('=') && !key.contains('\0'),
                    "Некорректное имя переменной окружения"
                );
                let value = value
                    .as_str()
                    .with_context(|| format!("Значение переменной {key} должно быть строкой"))?;
                ensure!(!value.contains('\0'), "Нулевой байт в переменной {key}");
                env.push((key.clone(), value.to_owned()));
            }
        }
        Some(_) => bail!("env должен быть объектом строк"),
    }
    Ok((cwd, env))
}

pub(crate) fn clip(output: &str) -> String {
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
    if name == "webfetch" {
        return webfetch::run(args, stop)
            .await
            .unwrap_or_else(|e| Output::fail(format!("{e:#}")));
    }
    if name == "bash" {
        let Ok(command) = arg(args, "command") else {
            return Output::fail("Не указана команда");
        };
        let (cwd, env) = match bash_options(root, args, mode) {
            Ok(options) => options,
            Err(e) => return Output::fail(format!("{e:#}")),
        };
        return bash::run(
            command,
            args["timeout_sec"].as_u64().unwrap_or(120),
            &cwd,
            &env,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bash_cwd_env_and_access() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        let stop = CancellationToken::new();
        let line = if cfg!(windows) {
            "Write-Output $env:BURMALDA_X; Write-Output (Get-Location).Path"
        } else {
            "echo $BURMALDA_X; pwd"
        };
        let out = run(
            &root,
            "bash",
            &json!({"command":line,"cwd":"sub","env":{"BURMALDA_X":"value"}}),
            &stop,
            Access::Ask,
            |_| {},
        )
        .await;
        assert!(!out.error, "{}", out.output);
        assert!(out.output.contains("value"), "{}", out.output);
        assert!(out.output.contains("sub"), "{}", out.output);
        let outside = run(
            &root,
            "bash",
            &json!({"command":"pwd","cwd":"../"}),
            &stop,
            Access::Ask,
            |_| {},
        )
        .await;
        assert!(outside.error);
        let bad_env = run(
            &root,
            "bash",
            &json!({"command":"pwd","env":{"BAD=KEY":"x"}}),
            &stop,
            Access::Full,
            |_| {},
        )
        .await;
        assert!(bad_env.error);
    }

    #[tokio::test]
    async fn read_image_returns_model_content_and_replays_as_input_image() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            8,
            6,
            image::Rgba([10, 20, 30, 255]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
        std::fs::write(root.join("pic.png"), &png).unwrap();
        std::fs::write(root.join("broken.png"), b"oops").unwrap();
        let stop = CancellationToken::new();
        let out = run(
            &root,
            "read_file",
            &json!({"path":"pic.png"}),
            &stop,
            Access::Full,
            |_| {},
        )
        .await;
        assert!(!out.error, "{}", out.output);
        assert!(out.output.contains("8×6"), "{}", out.output);
        assert_eq!(out.images.len(), 1);
        assert_eq!(out.images[0]["mediaType"], "image/png");
        assert!(
            out.images[0]["dataUrl"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let mut replay = vec![];
        crate::agent::runner::replay(
            &mut replay,
            &[json!({
                "type": "tool_result",
                "callId": "c1",
                "output": out.output,
                "images": out.images,
            })],
        );
        assert_eq!(replay[0]["type"], "function_call_output");
        assert_eq!(replay[0]["output"][0]["type"], "input_text");
        assert_eq!(replay[0]["output"][1]["type"], "input_image");
        assert!(
            replay[0]["output"][1]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let broken = run(
            &root,
            "read_file",
            &json!({"path":"broken.png"}),
            &stop,
            Access::Full,
            |_| {},
        )
        .await;
        assert!(broken.error);
        assert!(broken.output.contains("broken.png"), "{}", broken.output);
        assert!(broken.images.is_empty());
    }
}
