use super::prompt;
use crate::{
    Backend,
    error::{Error, Result, err},
    events::Events,
    llm::types::{self, Step},
    tools,
};
use serde_json::{Value, json};
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub fn replay(input: &mut Vec<Value>, parts: &[Value]) {
    for p in parts {
        match p["type"].as_str() {
            Some("raw_output") => {
                input.extend(p["items"].as_array().into_iter().flatten().cloned())
            }
            Some("tool_result") => input.push(json!({
                "type": "function_call_output",
                "call_id": p["callId"],
                "output": tool_output(p),
            })),
            _ => (),
        }
    }
}

// Text tool results stay plain strings. Results that carry images use the
// Responses API content array so the model actually sees the image.
fn tool_output(p: &Value) -> Value {
    let images = p["images"].as_array().filter(|items| !items.is_empty());
    let Some(images) = images else {
        return p["output"].clone();
    };
    let mut content = vec![json!({
        "type": "input_text",
        "text": p["output"].as_str().unwrap_or_default(),
    })];
    for image in images {
        if let Some(url) = image["dataUrl"].as_str() {
            content.push(json!({"type":"input_image","image_url":url}));
        }
    }
    Value::Array(content)
}

pub struct Options {
    pub access: tools::access::Access,
    pub model: crate::llm::catalog::Model,
    pub effort: &'static str,
}

// Browser tools ask inside the page session (new domain, file download) instead
// of using the per-call approval dialog.
pub fn is_browser(name: &str) -> bool {
    name.starts_with("browser_")
}

pub async fn run(
    state: &Backend,
    e: &Events,
    root: &Path,
    default_workspace: bool,
    options: &Options,
    input: Vec<Value>,
    stop: &CancellationToken,
) -> Result<()> {
    let model = &options.model.id;
    let mut developer = prompt::instructions(
        root,
        default_workspace,
        model,
        &options.model.name,
        options.access,
    );
    developer.push_str(&super::context::Context::load(root).prompt_section());
    let schemas = tools::schemas();
    run_loop(
        state,
        e,
        root,
        default_workspace,
        options,
        input,
        stop,
        developer,
        schemas,
        50,
        false,
    )
    .await
    .map(|_| ())
}

// Shared loop for the chat agent and child `task` agents. Child runs use their
// own tool list and system prompt, and are never written to the chat history.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_loop(
    state: &Backend,
    e: &Events,
    root: &Path,
    default_workspace: bool,
    options: &Options,
    mut input: Vec<Value>,
    stop: &CancellationToken,
    developer: String,
    schemas: Vec<Value>,
    max_steps: usize,
    child: bool,
) -> Result<String> {
    let model = &options.model.id;
    input.insert(0, types::message("developer", &developer));
    let show_browser = state.db.settings().is_ok_and(|s| s.show_browser);
    let mut turn = crate::llm::codex::TurnState::default();
    for _ in 0..max_steps {
        let mut step = Step::default();
        let body = types::request(&e.session, model, options.effort, &input, &schemas);
        let outcome = tokio::select! {
            biased;
            _=stop.cancelled()=>Err(Error::Cancelled),
            result=state.respond(e,&body,&mut step,&mut turn)=>result,
        };
        let final_text = step.text.clone();
        let mut parts = vec![];
        if !step.reasoning.is_empty() {
            parts.push(json!({"type":"reasoning","text":step.reasoning}))
        }
        if !step.text.is_empty() {
            parts.push(json!({"type":"text","text":step.text}))
        }
        if outcome.is_err() {
            // A partial message is replayable; unmatched partial function calls are not.
            step.output.clear();
            if !step.text.is_empty() {
                step.output.push(json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":step.text}]}))
            }
        }
        parts.push(json!({"type":"raw_output","items":step.output}));
        if !step.usage.is_null() {
            e.emit("usage", json!({"usage":step.usage}))
        }
        let mut calls = Vec::new();
        for call in step.output.iter().filter(|i| i["type"] == "function_call") {
            let id = call["call_id"]
                .as_str()
                .ok_or_else(|| err("Нет идентификатора вызова"))?;
            let name = call["name"].as_str().unwrap_or_default();
            let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap_or_default())
                .unwrap_or_default();
            let start = json!({"type":"tool_call","callId":id,"name":name,"args":args});
            parts.push(start);
            let index = parts.len();
            parts.push(json!({"type":"tool_result","callId":id,"name":name,"output":"Выполнение прервано","isError":true}));
            calls.push((index, id, name, args));
        }
        // Commit the raw turn and a paired result for every call before side effects.
        // Even an unexpected exit while a command runs leaves valid replay input.
        // Child agents keep their transcript in memory only.
        let key = if child {
            None
        } else {
            Some(state.db.append(&e.session, "assistant", &parts, model)?)
        };
        let called = !calls.is_empty();
        for (index, id, name, args) in calls {
            e.emit("tool_start", parts[index - 1].clone());
            let result = if stop.is_cancelled() {
                tools::Output::fail("Операция отменена")
            } else if !args.is_object() {
                tools::Output::fail("Аргументы должны быть объектом JSON")
            } else if child && matches!(name, "task" | "question" | "todowrite" | "todoread") {
                tools::Output::fail("Инструмент недоступен дочернему агенту")
            } else if name == "task" {
                super::task::run(state, e, root, default_workspace, options, &args, stop, id).await
            } else if name == "question" {
                // Asking the user only reads their decision; it never needs a
                // permission prompt and is handled before the access checks.
                state.ask(e, &args, stop).await
            } else if name == "todowrite" {
                crate::agent::todos::write(state, e, &args)
            } else if name == "todoread" {
                crate::agent::todos::read(state, e)
            } else if is_browser(name) {
                let approver = if options.access == tools::access::Access::Ask {
                    Some(crate::browser::Approver::backend(
                        e.app.clone(),
                        e.session.clone(),
                        e.run.clone(),
                        root.to_owned(),
                        stop.clone(),
                    ))
                } else {
                    None
                };
                state
                    .browsers
                    .execute(
                        &e.session,
                        show_browser,
                        options.access,
                        approver,
                        name,
                        &args,
                        stop,
                        options.model.supports_images,
                    )
                    .await
                    .unwrap_or_else(|error| tools::Output::fail(format!("{error:#}")))
            } else {
                let permitted = options.access.permits(root, name, &args);
                if !permitted && !state.approve(e, root, name, &args, stop).await {
                    tools::Output::fail("Действие отклонено пользователем")
                } else {
                    let scope = if permitted {
                        options.access
                    } else {
                        tools::access::Access::Ask
                    };
                    tools::run(root, name, &args, stop, scope, |chunk| {
                        e.emit("tool_output", json!({"callId":id,"chunk":chunk}))
                    })
                    .await
                }
            };
            let mut end = json!({"type":"tool_result","callId":id,"name":name,"output":result.output,"isError":result.error,"diff":result.diff});
            if !result.images.is_empty() {
                end["images"] = json!(result.images);
            }
            e.emit("tool_end", end.clone());
            if let Some(ref key) = key {
                state.db.result(key, index, &end)?;
            }
            parts[index] = end;
        }
        replay(&mut input, &parts);
        outcome?;
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if !called {
            return Ok(final_text);
        }
    }
    Err(err(format!(
        "Выполнено {max_steps} шагов. Чтобы продолжить, отправьте новое сообщение."
    )))
}
