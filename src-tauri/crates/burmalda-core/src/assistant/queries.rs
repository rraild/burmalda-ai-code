use super::target;
use crate::{Engine, Result, commands::Runs, err};
use regex::{Regex, RegexBuilder};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

const MAX_LIMIT: usize = 50;
const MAX_WORKSPACES: usize = 50;
const MAX_SESSIONS: usize = 2_000;
const MAX_PARTS: usize = 16;
const MAX_QUEUE: usize = 10;
const SEARCH_CHARS: usize = 32_768;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    query: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Read {
    session_id: String,
    after_seq: Option<i64>,
    limit: Option<usize>,
    #[serde(default)]
    include_tools: bool,
}

fn parse<'a, T: Deserialize<'a>>(args: &'a Value) -> Result<T> {
    // Serde also accepts positional arrays for structs and null for Option.
    let Some(fields) = args.as_object() else {
        return Err(err("Ожидается объект с параметрами"));
    };
    if fields
        .values()
        .any(|v| v.is_null() || v.as_str().is_some_and(|s| s.len() > 4 * 200))
    {
        return Err(err(
            "Недопустимый параметр: null или слишком длинная строка",
        ));
    }
    T::deserialize(args).map_err(|_| err("Некорректные параметры запроса чатов"))
}

fn limit(value: Option<usize>) -> Result<usize> {
    let n = value.unwrap_or(20);
    if !(1..=MAX_LIMIT).contains(&n) {
        return Err(err(format!("limit должен быть от 1 до {MAX_LIMIT}")));
    }
    Ok(n)
}

// SQLite's built-in lower()/NOCASE only handle ASCII. Escape the literal
// query and use Unicode case folding with offsets in the original string.
fn pattern(query: &str) -> Result<Regex> {
    if query.chars().nth(200).is_some() || query.trim().is_empty() || query.contains('\0') {
        return Err(err("Укажите query длиной от 1 до 200 символов"));
    }
    RegexBuilder::new(&regex::escape(query.trim()))
        .case_insensitive(true)
        .build()
        .map_err(|_| err("Некорректный запрос поиска"))
}

// Keep the history, queue and plan in one read snapshot. Neither the SQLite
// connection nor the runs lock is held across an await.
async fn fetch(
    engine: &Engine,
    read: impl FnOnce(&Connection) -> Result<Value> + Send + 'static,
) -> Result<Value> {
    let db = engine.db.clone();
    tokio::task::spawn_blocking(move || {
        let mut connection = db.conn()?;
        let tx = connection.transaction()?;
        let value = read(&tx)?;
        tx.commit()?;
        Ok(value)
    })
    .await
    .map_err(|_| err("Не удалось прочитать историю чатов"))?
}

impl Engine {
    pub(super) async fn list_chats(&self, args: &Value) -> Result<Value> {
        let args: Find = parse(args)?;
        let query = args.query.as_deref().map(pattern).transpose()?;
        let limit = limit(args.limit)?;
        let mut out = fetch(self, move |db| list(db, query.as_ref(), limit)).await?;
        let runs = self.runs.lock().await;
        if let Some(chats) = out["chats"].as_array_mut() {
            for chat in chats {
                set_status(chat, &runs, false);
            }
        }
        Ok(out)
    }

    pub(super) async fn read_chat(&self, args: &Value) -> Result<Value> {
        let args: Read = parse(args)?;
        target(&args.session_id)?;
        if args.session_id.len() > 128 || args.session_id.chars().any(char::is_control) {
            return Err(err("Некорректный sessionId"));
        }
        // The first stored message has seq=0. An explicit -1 starts there.
        if args.after_seq.is_some_and(|seq| seq < -1) {
            return Err(err("afterSeq должен быть не меньше -1"));
        }
        let limit = limit(args.limit)?;
        let mut chat = fetch(self, move |db| read(db, &args, limit)).await?;
        let runs = self.runs.lock().await;
        set_status(&mut chat, &runs, true);
        Ok(chat)
    }

    pub(super) async fn search_chats(&self, args: &Value) -> Result<Value> {
        let args: Find = parse(args)?;
        let query = pattern(args.query.as_deref().unwrap_or_default())?;
        let limit = limit(args.limit)?;
        fetch(self, move |db| search(db, &query, limit)).await
    }
}

fn set_status(chat: &mut Value, runs: &Runs, pending: bool) {
    let run = runs.values().find(|r| chat["id"] == r.session.as_str());
    let waiting = run.and_then(|r| r.waiting.as_ref());
    let status = match waiting.and_then(|w| w["status"].as_str()) {
        Some(s @ ("waiting_approval" | "waiting_question")) => s,
        _ if run.is_some() => "running",
        // A shared client cannot see the owner's local pending request.
        _ => match chat["task"]["status"].as_str() {
            Some("running") => "running",
            Some("waiting_approval") => "waiting_approval",
            Some("waiting_question") => "waiting_question",
            _ => "idle",
        },
    };
    chat["status"] = json!(status);
    if pending {
        chat["pending"] = match waiting {
            Some(w) if status.starts_with("waiting_") => json!({
                "status":status, "text":sanitize(w["text"].as_str().unwrap_or_default(), 300)
            }),
            _ => Value::Null,
        };
    }
}

// A text part or a tool's textual output can itself contain a data URL.
fn sanitize(text: &str, max: usize) -> String {
    static DATA_URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)data:[^,\s]*;base64,[a-z0-9+/=_-]*").unwrap());
    if max == 0 {
        return String::new();
    }
    super::safe(&DATA_URL.replace_all(text, "[вложение]"), max)
}

fn clipped(text: &str, max: usize, truncated: &mut bool) -> String {
    *truncated |= text.chars().nth(max).is_some();
    sanitize(text, max)
}

const CHATS: &str = "SELECT s.id,substr(s.title,1,241),s.workspace_id,substr(w.name,1,161),
    substr(w.path,1,513),s.model,s.effort,s.access,s.updated_at
    FROM sessions s LEFT JOIN workspaces w ON w.id=s.workspace_id WHERE s.kind='chat'";

fn chat_row(row: &Row<'_>, truncated: &mut bool) -> rusqlite::Result<Value> {
    Ok(json!({
        "id":row.get::<_,String>(0)?,
        "title":clipped(&row.get::<_,String>(1)?,240,truncated),
        "workspaceId":row.get::<_,Option<String>>(2)?,
        "workspaceName":row.get::<_,Option<String>>(3)?.map(|s| clipped(&s,160,truncated)),
        "workspacePath":row.get::<_,Option<String>>(4)?.map(|s| clipped(&s,512,truncated)),
        "model":sanitize(&row.get::<_,String>(5)?,128),
        "effort":row.get::<_,String>(6)?, "access":row.get::<_,String>(7)?,
        "updatedAt":row.get::<_,i64>(8)?
    }))
}

fn task(db: &Connection, id: &str) -> Result<Value> {
    let mut stmt = db.prepare_cached(
        "SELECT id,status,updated_at FROM assistant_tasks WHERE target_session=?
         ORDER BY updated_at DESC,rowid DESC LIMIT 1",
    )?;
    let task = stmt.query_row([id], |r| {
        Ok(json!({
            "id":r.get::<_,String>(0)?, "status":r.get::<_,String>(1)?, "updatedAt":r.get::<_,i64>(2)?
        }))
    }).optional()?;
    Ok(task.unwrap_or(Value::Null))
}

fn list(db: &Connection, query: Option<&Regex>, limit: usize) -> Result<Value> {
    let mut truncated = false;
    let mut chats = Vec::new();
    let scan = if query.is_some() { MAX_SESSIONS } else { limit };
    let mut stmt = db.prepare(&format!(
        "{CHATS} ORDER BY s.updated_at DESC,s.rowid DESC LIMIT ?"
    ))?;
    let mut rows = stmt.query([scan + 1])?;
    let mut seen = 0;
    while let Some(row) = rows.next()? {
        if seen == scan {
            truncated = true;
            break;
        }
        seen += 1;
        let mut chat = chat_row(row, &mut truncated)?;
        if let Some(query) = query {
            let fields = [
                "id",
                "title",
                "workspaceId",
                "workspaceName",
                "workspacePath",
                "model",
            ];
            if !fields
                .iter()
                .any(|&k| chat[k].as_str().is_some_and(|s| query.is_match(s)))
            {
                continue;
            }
        }
        if chats.len() == limit {
            truncated = true;
            break;
        }
        chat["task"] = task(db, &row.get::<_, String>(0)?)?;
        chats.push(chat);
    }
    let mut workspaces = Vec::new();
    let mut stmt = db.prepare(
        "SELECT id,substr(name,1,161),substr(path,1,513),is_default FROM workspaces
         ORDER BY is_default DESC,rowid DESC LIMIT ?",
    )?;
    let mut rows = stmt.query([MAX_WORKSPACES + 1])?;
    while let Some(row) = rows.next()? {
        if workspaces.len() == MAX_WORKSPACES {
            truncated = true;
            break;
        }
        workspaces.push(json!({
            "id":row.get::<_,String>(0)?, "isDefault":row.get::<_,bool>(3)?,
            "name":clipped(&row.get::<_,String>(1)?,160,&mut truncated),
            "path":clipped(&row.get::<_,String>(2)?,512,&mut truncated)
        }));
    }
    Ok(json!({"chats":chats,"workspaces":workspaces,"truncated":truncated}))
}

fn read(db: &Connection, args: &Read, limit: usize) -> Result<Value> {
    let id = &args.session_id;
    let mut truncated = false;
    let mut chat = db
        .query_row(&format!("{CHATS} AND s.id=?"), [id], |row| {
            chat_row(row, &mut truncated)
        })
        .optional()?
        .ok_or_else(|| err("Чат не найден"))?;
    chat["task"] = task(db, id)?;
    chat["context"] = db.query_row(
        "SELECT COALESCE((SELECT tokens FROM session_context WHERE session_id=?1),0),
                COALESCE((SELECT limit_tokens FROM session_context WHERE session_id=?1),0),
                EXISTS(SELECT 1 FROM compactions WHERE session_id=?1)",
        [id],
        |r| {
            Ok(json!({
                "tokens":r.get::<_,i64>(0)?.max(0), "limit":r.get::<_,i64>(1)?.max(0),
                "compacted":r.get::<_,bool>(2)?
            }))
        },
    )?;
    chat["todos"] = todos(db, id, &mut truncated)?;
    let queue = page(db, id, Some(-1), MAX_QUEUE, false, true)?;
    let history = page(db, id, args.after_seq, limit, args.include_tools, false)?;
    let mut errors = Vec::new();
    for message in &history.messages {
        for part in message["parts"].as_array().into_iter().flatten() {
            if part["type"] == "error" {
                errors.push(json!({"seq":message["seq"],"text":part["text"]}));
            } else if part["status"] == "error" {
                errors
                    .push(json!({"seq":message["seq"],"name":part["name"],"text":part["output"]}));
            }
        }
    }
    chat["errors"] = Value::Array(errors);
    chat["queue"] = Value::Array(queue.messages);
    chat["queueTruncated"] = json!(queue.more || queue.truncated);
    chat["firstSeq"] = json!(history.messages.first().map(|m| &m["seq"]));
    chat["lastSeq"] = json!(history.messages.last().map(|m| &m["seq"]));
    chat["messages"] = Value::Array(history.messages);
    chat["hasMore"] = json!(history.more);
    chat["truncated"] =
        json!(truncated || history.more || history.truncated || queue.more || queue.truncated);
    Ok(chat)
}

fn todos(db: &Connection, id: &str, truncated: &mut bool) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT substr(j.value->>'id',1,65),substr(j.value->>'content',1,201),
                substr(j.value->>'status',1,24),substr(j.value->>'priority',1,16)
         FROM todos t, json_each(CASE WHEN json_valid(t.data) THEN t.data ELSE '[]' END) j
         WHERE t.session_id=? AND j.type='object' LIMIT ?",
    )?;
    let max = crate::agent::todos::MAX_TODOS;
    let mut rows = stmt.query(params![id, max + 1])?;
    let mut todos = Vec::new();
    while let Some(row) = rows.next()? {
        if todos.len() == max {
            *truncated = true;
            break;
        }
        let field = |i: usize| {
            row.get::<_, Option<String>>(i)
                .map(Option::unwrap_or_default)
        };
        todos.push(json!({
            "id":sanitize(&field(0)?,64), "content":clipped(&field(1)?,200,truncated),
            "status":sanitize(&field(2)?,24), "priority":sanitize(&field(3)?,16)
        }));
    }
    Ok(Value::Array(todos))
}

#[derive(Default)]
struct Page {
    messages: Vec<Value>,
    more: bool,
    truncated: bool,
}

const VISIBLE: &str = "(type IN ('text','error','image','file') OR
    (?1 AND type IN ('tool_call','tool_result')))";

fn page(
    db: &Connection,
    id: &str,
    after: Option<i64>,
    limit: usize,
    tools: bool,
    queued: bool,
) -> Result<Page> {
    let status = if queued { "queued" } else { "sent" };
    let order = if after.is_some() { "ASC" } else { "DESC" };
    let mut stmt = db.prepare(&format!(
        "SELECT m.id,m.seq,m.role,m.created_at,m.model FROM messages m
         WHERE m.session_id=?2 AND m.status=?3 AND m.seq>?4 AND EXISTS(
             SELECT 1 FROM parts WHERE message_id=m.id AND {VISIBLE})
         ORDER BY m.seq {order} LIMIT ?5"
    ))?;
    let mut rows = stmt.query(params![tools, id, status, after.unwrap_or(-1), limit + 1])?;
    // Only project public fields. Never pull raw_output, reasoning, args,
    // diffs, image data URLs or attachment bodies into the response builder.
    let mut parts = db.prepare(&format!(
        "SELECT seq,type,
           CASE WHEN type IN ('text','error') AND json_type(data,'$.text')='text'
                    THEN substr(data->>'text',1,2001)
                WHEN type='file' AND json_type(data,'$.path')='text' THEN substr(data->>'path',-257)
                WHEN json_type(data,'$.name')='text' THEN substr(data->>'name',1,161) END,
           CASE WHEN type='tool_result' AND json_type(data,'$.output')='text'
                     AND (data->>'name' IS NOT 'read_file' OR data->>'isError' IS 1)
                    THEN substr(data->>'output',1,401) END,
           CASE WHEN type='tool_result' THEN (data->>'isError') IS 1 ELSE 0 END
         FROM parts WHERE message_id=?2 AND {VISIBLE} AND json_valid(data)
         ORDER BY seq LIMIT ?3"
    ))?;
    let mut page = Page::default();
    let mut bytes = 0;
    let budget = if queued { 8_000 } else { 48_000 };
    while let Some(row) = rows.next()? {
        if page.messages.len() == limit {
            page.more = true;
            break;
        }
        let key: String = row.get(0)?;
        let mut items = Vec::new();
        let mut truncated = false;
        let mut left = if queued { 800 } else { 4_000 };
        let mut part_rows = parts.query(params![tools, key, MAX_PARTS + 1])?;
        while let Some(r) = part_rows.next()? {
            if items.len() == MAX_PARTS || left == 0 {
                truncated = true;
                break;
            }
            items.push(part(r, &mut left, &mut truncated)?);
        }
        let message = json!({
            "id":sanitize(&key,64), "seq":row.get::<_,i64>(1)?, "role":row.get::<_,String>(2)?,
            "createdAt":row.get::<_,i64>(3)?, "model":row.get::<_,Option<String>>(4)?.map(|s| sanitize(&s,128)),
            "status":status, "parts":items, "truncated":truncated
        });
        // Stop at a message boundary so afterSeq never skips part of a page.
        bytes += message.to_string().len();
        if bytes > budget && !page.messages.is_empty() {
            page.more = true;
            break;
        }
        page.truncated |= truncated;
        page.messages.push(message);
    }
    if after.is_none() {
        page.messages.reverse();
    }
    Ok(page)
}

fn part(row: &Row<'_>, left: &mut usize, truncated: &mut bool) -> Result<Value> {
    let kind: String = row.get(1)?;
    let value = row.get::<_, Option<String>>(2)?.unwrap_or_default();
    let mut item = json!({"seq":row.get::<_,i64>(0)?,"type":kind});
    let mut take = |s: &str, max: usize| {
        let text = clipped(s, max.min(*left), truncated);
        *left = left.saturating_sub(text.chars().count());
        Value::String(text)
    };
    match kind.as_str() {
        "text" => item["text"] = take(&value, 2_000),
        "error" => item["text"] = take(&value, 600),
        "file" | "image" => {
            let name = value.rsplit(['/', '\\']).next().unwrap_or_default();
            item["name"] = take(name, 160);
        }
        "tool_call" => {
            item["name"] = take(&value, 96);
            item["status"] = json!("called");
        }
        "tool_result" => {
            item["name"] = take(&value, 96);
            let output: Option<String> = row.get(3)?;
            // The runner commits this placeholder before asking for approval.
            // It cannot be distinguished from a crash by history alone.
            let status = match (row.get::<_, bool>(4)?, output.as_deref()) {
                (true, Some("Выполнение прервано")) => "pending_or_interrupted",
                (true, _) => "error",
                (false, _) => "ok",
            };
            item["status"] = json!(status);
            if let Some(output) = output {
                item["output"] = take(&output, 400);
            }
        }
        _ => return Err(err("Неизвестная часть сообщения")),
    }
    Ok(item)
}

fn snippet(text: &str, query: &Regex) -> Option<String> {
    // Mask before choosing a window: cutting off a secret's prefix first
    // could prevent the sanitizer from recognizing the rest of it.
    if !query.is_match(text) {
        return None;
    }
    let text = sanitize(text, SEARCH_CHARS);
    let hit = query.find(&text)?;
    let start = text[..hit.start()]
        .char_indices()
        .rev()
        .nth(59)
        .map_or(0, |(i, _)| i);
    let end = text[hit.end()..]
        .char_indices()
        .nth(60)
        .map_or(text.len(), |(i, _)| hit.end() + i);
    let mut snippet = text[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < text.len() {
        snippet.push('…');
    }
    Some(snippet)
}

fn search(db: &Connection, query: &Regex, limit: usize) -> Result<Value> {
    let mut sessions = db.prepare(
        "SELECT id,substr(title,1,241) FROM sessions WHERE kind='chat'
         ORDER BY updated_at DESC,rowid DESC LIMIT ?",
    )?;
    let mut rows = sessions.query([MAX_SESSIONS + 1])?;
    let mut parts = db.prepare(
        "SELECT m.seq,substr(p.data->>'text',1,?2) FROM messages m JOIN parts p ON p.message_id=m.id
         WHERE m.session_id=?1 AND m.status='sent' AND p.type='text'
           AND json_valid(p.data) AND json_type(p.data,'$.text')='text'
         ORDER BY m.seq DESC,p.seq DESC LIMIT ?3",
    )?;
    let mut truncated = false;
    let mut results = Vec::new();
    let mut seen = 0;
    let mut remaining = 10_000usize;
    let mut bytes = 8 * 1024 * 1024usize;
    while let Some(row) = rows.next()? {
        if seen == MAX_SESSIONS {
            truncated = true;
            break;
        }
        seen += 1;
        let id: String = row.get(0)?;
        let title = clipped(&row.get::<_, String>(1)?, 240, &mut truncated);
        let mut hit = None;
        // One result per chat, preferring its newest matching sent text.
        // Keep checking titles even if the message scan budget is exhausted.
        if remaining > 0 && bytes > 0 {
            let scan = remaining.min(1_000);
            let mut texts = parts.query(params![id, SEARCH_CHARS + 1, scan + 1])?;
            let mut n = 0;
            while let Some(r) = texts.next()? {
                if n == scan || bytes == 0 {
                    truncated = true;
                    break;
                }
                n += 1;
                remaining -= 1;
                let text: String = r.get(1)?;
                bytes = bytes.saturating_sub(text.len());
                truncated |= text.chars().nth(SEARCH_CHARS).is_some();
                if let Some(snippet) = snippet(&text, query) {
                    hit = Some((r.get::<_, i64>(0)?, snippet));
                    break;
                }
            }
        } else {
            truncated = true;
        }
        if hit.is_none() && !query.is_match(&title) && !query.is_match(&id) {
            continue;
        }
        if results.len() == limit {
            truncated = true;
            break;
        }
        results.push(json!({
            "id":id,"title":title,"seq":hit.as_ref().map(|h| h.0),"snippet":hit.map(|h| h.1)
        }));
    }
    Ok(json!({"results":results,"truncated":truncated}))
}
