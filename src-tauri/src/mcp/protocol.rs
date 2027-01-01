use crate::tools::{Output, clip};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub const VERSION: &str = "2025-06-18";
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
pub type Rpc<T> = Result<T, String>;

pub fn initialize() -> Value {
    json!({"protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"burmalda-ai-code","version":env!("CARGO_PKG_VERSION")}})
}
pub fn version(response: &Value) -> Rpc<String> {
    let s = response["protocolVersion"].as_str().unwrap_or("не указана");
    if matches!(s, VERSION | "2025-03-26" | "2024-11-05") {
        Ok(s.into())
    } else {
        Err(format!(
            "Сервер использует неподдерживаемую версию протокола MCP: {}",
            s
        ))
    }
}
pub fn result(mut msg: Value) -> Rpc<Value> {
    if let Some(error) = msg.get("error") {
        return Err(format!(
            "Ошибка JSON-RPC: {}",
            error["message"]
                .as_str()
                .unwrap_or("сервер отклонил запрос")
        ));
    }
    msg.get_mut("result")
        .map(Value::take)
        .ok_or("Некорректный ответ JSON-RPC".into())
}
pub fn response(request: &Value) -> Value {
    let id = &request["id"];
    if request["method"] == "ping" {
        json!({"jsonrpc":"2.0","id":id,"result":{}})
    } else {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Метод не поддерживается"}})
    }
}
pub fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing)]
    pub input_schema: Value,
}
impl Tool {
    fn base(&self, server: &str) -> String {
        format!("mcp__{server}__{}", self.name)
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }
    fn schema(&self, server: &str, name: &str) -> Option<Value> {
        let description = if self.description.trim().is_empty() {
            format!("Инструмент MCP-сервера «{server}»")
        } else {
            format!("MCP-сервер «{server}»: {}", self.description)
        };
        let params = if self.input_schema["type"] == "object" {
            self.input_schema.clone()
        } else {
            json!({"type":"object","properties":{}})
        };
        if params.to_string().len() > 16384 {
            return None;
        }
        Some(
            json!({"type":"function","name":name,"description":cut(&description,1000),"parameters":params,"strict":false}),
        )
    }
}

pub struct Entry {
    pub id: String,
    pub original: String,
    pub schema: Value,
}

// Resolve collisions across the complete, sorted catalog before applying the model limit.
pub fn catalog<'a, T: IntoIterator<Item = &'a Tool>>(
    servers: impl Iterator<Item = (&'a str, &'a str, T)>,
) -> (Vec<Entry>, HashMap<String, String>) {
    let mut rows = Vec::new();
    let mut counts = HashMap::new();
    for (id, server, tools) in servers {
        for t in tools {
            let base = t.base(server);
            *counts.entry(base.clone()).or_insert(0) += 1;
            rows.push((id, server, t, base));
        }
    }
    rows.sort_by_cached_key(|(_, server, t, _)| (server.to_lowercase(), &t.name));
    let mut used = HashSet::new();
    let mut log = HashMap::new();
    let mut out = Vec::new();
    for (id, server, t, base) in rows {
        if out.len() >= 200 {
            log.insert(
                id.to_owned(),
                "Достигнут предел в 200 инструментов MCP".into(),
            );
            continue;
        }
        let mut name = base.clone();
        let mut attempt = 0;
        while name.len() > 64
            || counts.get(&name).copied().unwrap_or_default() > 1
            || used.contains(&name)
            || (attempt > 0 && counts.contains_key(&name))
        {
            let mut hash = Sha256::new();
            hash.update(format!("{id}\0{}", t.name));
            if attempt > 0 {
                hash.update(format!("\0{attempt}"))
            }
            name = format!("{}_{:.6}", cut(&base, 57), format!("{:x}", hash.finalize()));
            attempt += 1;
        }
        let Some(schema) = t.schema(server, &name) else {
            log.insert(id.into(), "Пропущена схема размером более 16 КБ".into());
            continue;
        };
        used.insert(name);
        out.push(Entry {
            id: id.into(),
            original: t.name.clone(),
            schema,
        });
    }
    (out, log)
}

fn text<'a>(block: &'a Value, key: &str) -> &'a str {
    block[key].as_str().unwrap_or("")
}
fn size(data: &str) -> usize {
    data.trim_end_matches('=').len() * 3 / 4
}
pub fn output(result: Value, images: bool) -> Output {
    let mut out = Output {
        error: result["isError"] == true,
        ..Default::default()
    };
    let mut parts = Vec::new();
    let mut has_text = false;
    for block in result["content"].as_array().into_iter().flatten() {
        let kind = text(block, "type");
        let body = if kind == "resource" {
            &block["resource"]
        } else {
            block
        };
        let mime = body["mimeType"]
            .as_str()
            .unwrap_or("application/octet-stream");
        let data = text(body, if kind == "resource" { "blob" } else { "data" });
        let bytes = size(data);
        let kb = bytes.div_ceil(1024);
        let uri = text(body, "uri");
        match kind {
            "text" => {
                let s = text(block, "text");
                if !s.is_empty() {
                    has_text = true;
                    parts.push(s.to_owned())
                }
            }
            "resource" if body["text"].is_string() => {
                has_text = true;
                parts.push(format!("[ресурс {uri} ({mime})]\n{}", text(body, "text")))
            }
            "resource" if !mime.starts_with("image/") => {
                parts.push(format!("[бинарный ресурс {uri}, {mime}, {kb} КБ]"))
            }
            "resource" | "image" => {
                if images
                    && bytes <= 4 * 1024 * 1024
                    && out.images.len() < 3
                    && mime.starts_with("image/")
                    && !data.is_empty()
                {
                    out.images.push(json!({"mediaType":mime,"dataUrl":format!("data:{mime};base64,{data}"),"name":format!("MCP {}",out.images.len()+1)}))
                } else {
                    parts.push(format!("[изображение: {mime}, {kb} КБ]"))
                }
            }
            "audio" => parts.push(format!("[аудио: {mime}, {kb} КБ]")),
            "resource_link" => {
                parts.push(format!("[ссылка на ресурс: {} {uri}]", text(body, "name")))
            }
            _ => parts.push(cut(&block.to_string(), 2048)),
        }
    }
    if !has_text && let Some(value) = result.get("structuredContent").filter(|v| !v.is_null()) {
        parts.push(value.to_string())
    }
    if parts.is_empty() && out.images.is_empty() {
        parts.push("MCP-инструмент завершился без вывода".into())
    }
    out.output = clip(&parts.join("\n\n"));
    out
}
