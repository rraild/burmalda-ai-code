use super::{compact, prompt};
use crate::{
    Engine,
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
    pub(crate) turn_lock: std::sync::Arc<std::fs::File>,
    pub(crate) wake: Option<crate::assistant::Batch>,
}

// System instructions for a chat turn, shared with manual `/compact` so the
// model input matches the one built by the regular agent loop.
pub(crate) fn developer_prompt(root: &Path, default_workspace: bool, options: &Options) -> String {
    let mut developer = prompt::instructions(
        root,
        default_workspace,
        &options.model.id,
        &options.model.name,
        options.access,
    );
    developer.push_str(&super::context::Context::load(root).prompt_section());
    developer
}

// Browser tools ask inside the page session (new domain, file download) instead
// of using the per-call approval dialog.
pub fn is_browser(name: &str) -> bool {
    name.starts_with("browser_")
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    state: &std::sync::Arc<Engine>,
    e: &Events,
    root: &Path,
    default_workspace: bool,
    options: &Options,
    input: Vec<Value>,
    bounds: Vec<compact::Boundary>,
    stop: &CancellationToken,
    inbox: tokio::sync::mpsc::UnboundedReceiver<String>,
) -> Result<()> {
    let (catalog, schemas, developer) = if let Some(batch) = &options.wake {
        // A notification is not an instruction from the user. No side effects.
        let developer = state.assistant_prompt()? + &batch.prompt();
        (std::sync::Arc::default(), Vec::new(), developer)
    } else if e.session == crate::assistant::ID {
        (
            std::sync::Arc::default(),
            crate::assistant::schemas(),
            state.assistant_prompt()?,
        )
    } else {
        let catalog = state.mcp.catalog();
        let mut schemas = tools::schemas();
        schemas.extend_from_slice(&catalog.schemas);
        let mut developer = developer_prompt(root, default_workspace, options);
        prompt::append_mcp(&mut developer, &schemas);
        (catalog, schemas, developer)
    };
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
        &catalog,
        Some(inbox),
        bounds,
    )
    .await
    .map(|_| ())
}

fn usage_tokens(usage: &Value) -> Option<usize> {
    if let Some(total) = usage["total_tokens"].as_u64().filter(|n| *n > 0) {
        return Some(total as usize);
    }
    let input = usage["input_tokens"].as_u64()?;
    let output = usage["output_tokens"].as_u64().unwrap_or(0);
    let total = input + output;
    (total > 0).then_some(total as usize)
}

pub(crate) fn context_event(
    e: &Events,
    tokens: usize,
    limit: usize,
    compacting: bool,
    compacted: bool,
    error: Option<&str>,
) {
    let mut context = json!({
        "tokens": tokens,
        "limit": limit,
        "compacting": compacting,
        "compacted": compacted
    });
    if let Some(error) = error {
        context["error"] = json!(error);
    }
    e.emit("context", json!({"context": context}));
}

async fn summarize_once(
    state: &Engine,
    events: &Events,
    options: &Options,
    stop: &CancellationToken,
    text: String,
) -> Result<String> {
    let input = vec![
        types::message("developer", compact::SUMMARY_PROMPT),
        types::message("user", &text),
    ];
    let effort = options.model.effort("low");
    let body = types::summary_request(&events.session, &options.model.id, effort, &input);
    let mut step = Step::default();
    let mut turn = crate::llm::codex::TurnState::default();
    let outcome = tokio::select! {
        biased;
        _ = stop.cancelled() => Err(Error::Cancelled),
        result = state.respond(events, &body, &mut step, &mut turn,crate::pool::AccountPolicy::Normal) => result,
    };
    outcome?;
    let text = step.text.trim();
    if text.is_empty() {
        return Err(err("Модель вернула пустую сводку"));
    }
    Ok(text.to_owned())
}

pub(crate) enum CompactOutcome {
    // Nothing worth summarizing (too little history or no split point).
    Skipped,
    Compacted(usize),
    // Summarization failed; the error was already reported through `context`.
    Failed(String),
}

// Summarizes the old prefix of the model input and persists the split for
// later turns. Returns the new estimated token count when compaction happened.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn compact_now(
    state: &Engine,
    e: &Events,
    options: &Options,
    stop: &CancellationToken,
    input: &mut Vec<Value>,
    bounds: &mut Vec<compact::Boundary>,
    limit: usize,
    child: bool,
    compacted: &mut bool,
) -> Result<CompactOutcome> {
    let Some(mut k) = compact::choose_split(input, bounds, limit) else {
        return Ok(CompactOutcome::Skipped);
    };
    let before = compact::estimate_tokens(input);
    if !child {
        context_event(e, before, limit, true, *compacted, None);
    }
    let result = async {
        let (previous, prior) = compact::requests::previous(input, bounds[0].start);
        let system = compact::estimate_tokens(&input[..1]);
        let wrapper = compact::estimate_tokens(&[types::summary_message("")]);
        let (plan, upto, fixed, users) = loop {
            let split = bounds[k].start;
            let upto = if child {
                None
            } else {
                Some(
                    bounds[k - 1]
                        .seq
                        .ok_or_else(|| err("Нет номера сообщения для сжатия"))?,
                )
            };
            let users = match upto {
                Some(seq) => state.db.compaction_requests(&e.session, seq)?,
                None => compact::requests::child_requests(&input[bounds[0].start..split], prior),
            };
            let fixed = system + compact::estimate_tokens(&input[split..]);
            let protect_latest = !bounds[k..].iter().any(|b| b.user);
            match compact::Handoff::new(limit, fixed + wrapper, &users, protect_latest) {
                Ok(plan) => break (plan, upto, fixed, users),
                // A large active prompt can need more than its usual share.
                // Retry once, keeping only the last complete step verbatim.
                Err(_) if k + 1 < bounds.len() => k = bounds.len() - 1,
                Err(error) => return Err(error),
            }
        };
        let entries = compact::transcript(input, &bounds[..=k], &users);
        let silent = e.silent();
        let summary = plan
            .summarize(&entries, previous, |text| {
                summarize_once(state, &silent, options, stop, text)
            })
            .await?;
        let tokens = fixed + compact::estimate_tokens(&[types::summary_message(&summary)]);
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        // One transaction publishes the final result and its count. No partial
        // map, failed save or cancelled merge may change the live replay.
        if let Some(seq) = upto {
            state
                .db
                .save_compaction(&e.session, &summary, seq, tokens, limit)?;
        }
        compact::apply(input, bounds, k, &summary);
        Ok(tokens)
    }
    .await;
    match result {
        Ok(tokens) => {
            *compacted = true;
            if !child {
                context_event(e, tokens, limit, false, true, None);
            }
            Ok(CompactOutcome::Compacted(tokens))
        }
        Err(error) => {
            let reason = error.to_string();
            let cancelled = matches!(error, Error::Cancelled);
            if !child {
                context_event(
                    e,
                    before,
                    limit,
                    false,
                    *compacted,
                    (!cancelled).then_some(&reason),
                );
            }
            if cancelled {
                Err(Error::Cancelled)
            } else {
                Ok(CompactOutcome::Failed(reason))
            }
        }
    }
}

// Shared loop for the chat agent and child `task` agents. Child runs use their
// own tool list and system prompt, and are never written to the chat history.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_loop(
    state: &std::sync::Arc<Engine>,
    e: &Events,
    root: &Path,
    default_workspace: bool,
    options: &Options,
    mut input: Vec<Value>,
    stop: &CancellationToken,
    developer: String,
    schemas: Vec<Value>,
    catalog: &crate::mcp::Catalog,
    inbox: Option<tokio::sync::mpsc::UnboundedReceiver<String>>,
    mut bounds: Vec<compact::Boundary>,
) -> Result<String> {
    let child = inbox.is_none();
    let assistant = !child && e.session == crate::assistant::ID;
    let mut live = super::followups::Followups {
        state,
        events: e,
        options,
        stop,
        inbox,
    };
    let model = &options.model.id;
    input.insert(0, types::message("developer", &developer));
    for bound in &mut bounds {
        bound.start += 1;
    }
    let limit = options.model.context_window.max(1);
    let mut compacted = !child && state.db.compacted(&e.session);
    let mut context_tokens = compact::estimate_tokens(&input);
    if !child {
        if let Ok(Some(previous)) = state.db.context_tokens(&e.session) {
            let last_user = bounds
                .iter()
                .rposition(|b| b.user)
                .map(|i| bounds[i].start)
                .unwrap_or(input.len());
            let added = if last_user < input.len() {
                compact::estimate_tokens(&input[last_user..])
            } else {
                0
            };
            context_tokens = context_tokens.max(previous.saturating_add(added));
        }
        context_event(e, context_tokens, limit, false, compacted, None);
    }
    let show_browser = state.db.settings().is_ok_and(|s| s.show_browser);
    let mut turn = crate::llm::codex::TurnState::default();
    loop {
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if compact::should_compact(context_tokens, limit) {
            match compact_now(
                state,
                e,
                options,
                stop,
                &mut input,
                &mut bounds,
                limit,
                child,
                &mut compacted,
            )
            .await
            {
                Ok(CompactOutcome::Compacted(tokens)) => context_tokens = tokens,
                Ok(CompactOutcome::Failed(reason)) if compact::estimate_tokens(&input) >= limit => {
                    return Err(err(reason));
                }
                Ok(CompactOutcome::Skipped | CompactOutcome::Failed(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let mut step = Step::default();
        let body = types::request(&e.session, model, options.effort, &input, &schemas);
        let mut redirect = None;
        let outcome = tokio::select! {
            biased;
            _=stop.cancelled()=>Err(Error::Cancelled),
            id = live.next() => { redirect = Some(id); Ok(()) },
            result=state.respond(e,&body,&mut step,&mut turn,crate::pool::AccountPolicy::Normal)=>result,
        };
        if options.wake.is_some() {
            if let Err(error) = outcome {
                return Err(error);
            }
            if stop.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if step.text.trim().is_empty()
                || step
                    .output
                    .iter()
                    .any(|item| item["type"] == "function_call")
            {
                return Err(err("Вместо уведомления ожидалось текстовое сообщение"));
            }
        }
        let final_text = step.text.clone();
        let mut parts = vec![];
        if !step.reasoning.is_empty() {
            parts.push(json!({"type":"reasoning","text":step.reasoning}))
        }
        if !step.text.is_empty() {
            parts.push(json!({"type":"text","text":step.text}))
        }
        if outcome.is_err() || redirect.is_some() {
            // A partial message is replayable; unmatched partial function calls are not.
            step.output.clear();
            if !step.text.is_empty() {
                step.output.push(json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":step.text}]}))
            }
        }
        parts.push(json!({"type":"raw_output","items":step.output}));
        if !step.usage.is_null() {
            if let Some(tokens) = usage_tokens(&step.usage) {
                context_tokens = tokens;
            }
            e.emit("usage", json!({"usage":step.usage}));
            if !child {
                let _ = state
                    .db
                    .save_context_tokens(&e.session, context_tokens, limit);
                context_event(e, context_tokens, limit, false, compacted, None);
            }
        }
        let mut calls = Vec::new();
        for call in step.output.iter().filter(|i| i["type"] == "function_call") {
            let id = call["call_id"]
                .as_str()
                .ok_or_else(|| err("Нет идентификатора вызова"))?;
            let name = call["name"].as_str().unwrap_or_default();
            let raw = call["arguments"].as_str().unwrap_or_default();
            let args: Value = if assistant {
                crate::assistant::arguments(raw)
            } else {
                serde_json::from_str(raw).unwrap_or_default()
            };
            let mut start = json!({"type":"tool_call","callId":id,"name":name,"args":args});
            if let Some(reference) = catalog.reference(name) {
                start["mcp"] = reference;
            }
            parts.push(start);
            let index = parts.len();
            parts.push(json!({"type":"tool_result","callId":id,"name":name,"output":"Выполнение прервано","isError":true}));
            calls.push((index, id, name, args));
        }
        // Commit the raw turn and a paired result for every call before side effects.
        // Even an unexpected exit while a command runs leaves valid replay input.
        // Child agents keep their transcript in memory only.
        let key = if child || (redirect.is_some() && parts.len() == 1) {
            None
        } else {
            if let Some(batch) = &options.wake {
                state.db.store_message(
                    &crate::db::id(),
                    &e.session,
                    "assistant",
                    &parts,
                    model,
                    "sent",
                    |db| batch.acknowledge(db),
                )?;
                return Ok(final_text);
            }
            Some(state.db.append(&e.session, "assistant", &parts, model)?)
        };
        // Replay paired placeholders before starting tools. A follow-up can
        // now be appended at the same position in memory and on disk.
        let replay_start = input.len();
        replay(&mut input, &parts);
        if input.len() > replay_start {
            let seq = key
                .as_deref()
                .and_then(|key| state.db.message_seq(key).ok().flatten());
            bounds.push(compact::Boundary {
                start: replay_start,
                seq,
                user: false,
            });
        }
        if let Some(id) = redirect {
            live.accept(id, &mut input, &mut bounds).await?;
            context_tokens =
                context_tokens.saturating_add(compact::estimate_tokens(&input[replay_start..]));
            continue;
        }
        let called = !calls.is_empty();
        let after_calls = input.len();
        let results_start = after_calls - calls.len();
        for item in &mut input[results_start..] {
            item["output"] = json!("Инструмент ещё работает, результат пока неизвестен.");
        }
        for (i, (index, id, name, args)) in calls.into_iter().enumerate() {
            e.emit("tool_start", parts[index - 1].clone());
            let redirected = input.len() > after_calls;
            let work = async {
                if stop.is_cancelled() {
                    tools::Output::fail("Операция отменена")
                } else if redirected {
                    tools::Output::fail("Вызов пропущен: пользователь уточнил задачу")
                } else if !args.is_object() {
                    tools::Output::fail("Аргументы должны быть объектом JSON")
                } else if crate::mcp::is_tool(name) && !state.mcp.available(catalog, name) {
                    tools::Output::fail(format!("MCP-инструмент {name} больше недоступен"))
                } else if !schemas.iter().any(|schema| schema["name"] == name) {
                    tools::Output::fail("Инструмент недоступен этому агенту")
                } else if assistant && name != "question" {
                    Box::pin(state.assistant_tool(name, &args)).await
                } else if name == "task" {
                    super::task::run(
                        state,
                        e,
                        root,
                        default_workspace,
                        options,
                        &args,
                        stop,
                        id,
                        catalog,
                    )
                    .await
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
                            state.clone(),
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
                    if !permitted && !state.approve(e, root, name, &args, stop, catalog).await {
                        tools::Output::fail("Действие отклонено пользователем")
                    } else if crate::mcp::is_tool(name) {
                        state
                            .mcp
                            .call(catalog, name, &args, stop, options.model.supports_images)
                            .await
                    } else {
                        let scope = if permitted {
                            options.access
                        } else {
                            tools::access::Access::Ask
                        };
                        // Journal the pre-change state of files this tool may touch
                        // so the turn can be undone later, including child agents.
                        let capture =
                            crate::undo::prepare(&e.session, &e.run, root, name, &args, scope);
                        let result = tools::run(root, name, &args, stop, scope, |chunk| {
                            e.emit("tool_output", json!({"callId":id,"chunk":chunk}))
                        })
                        .await;
                        if let Some(capture) = capture {
                            crate::undo::commit(&state.db, capture);
                        }
                        result
                    }
                }
            };
            let (result, steering) = live.during_tool(work, &mut input, &mut bounds).await;
            let mut end = json!({"type":"tool_result","callId":id,"name":name,"output":result.output,"isError":result.error,"diff":result.diff});
            if !result.images.is_empty() {
                end["images"] = json!(result.images);
            }
            e.emit("tool_end", end.clone());
            if let Some(ref key) = key {
                state.db.result(key, index, &end)?;
            }
            input[results_start + i]["output"] = tool_output(&end);
            steering?;
        }
        // Provider usage ends at the model output. Count tool results and live
        // messages before deciding whether the next request needs compaction.
        let added = if usage_tokens(&step.usage).is_some() {
            results_start
        } else {
            replay_start
        };
        context_tokens = context_tokens.saturating_add(compact::estimate_tokens(&input[added..]));
        outcome?;
        if stop.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if !called {
            return Ok(final_text);
        }
    }
}
