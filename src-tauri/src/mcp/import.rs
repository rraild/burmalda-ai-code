use super::{
    Manager,
    config::{Pair, ServerInput, Transport},
};
use crate::error::{Result, err};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{IgnoredAny, MapAccess, Visitor},
};
use serde_json::Value;
use std::{collections::HashSet, fmt};

#[derive(Default, Serialize)]
pub struct McpImportResult {
    pub imported: usize,
    pub updated: usize,
    pub errors: Vec<ImportError>,
}

#[derive(Serialize)]
pub struct ImportError {
    pub name: String,
    pub error: String,
}

type Entries = Vec<(String, Value)>;

// Read entries in source order, including repeated keys. A JSON Value map
// can sort names or silently replace the first copy of a duplicate.
fn entries<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Entries, D::Error> {
    struct Ordered;
    impl<'de> Visitor<'de> for Ordered {
        type Value = Entries;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("объект серверов")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Entries, A::Error> {
            let mut rows = Vec::new();
            while let Some(row) = map.next_entry()? {
                rows.push(row);
                if rows.len() > 100 {
                    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                    break;
                }
            }
            Ok(rows)
        }
    }
    d.deserialize_map(Ordered)
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum Section {
    Servers(#[serde(deserialize_with = "entries")] Entries),
    Invalid(IgnoredAny),
    #[default]
    Missing,
}

#[derive(Deserialize)]
struct Document {
    #[serde(default, rename = "mcpServers")]
    primary: Section,
    #[serde(default)]
    servers: Section,
}

fn parse(text: &str) -> Result<Entries> {
    if text.len() > 1024 * 1024 {
        return Err(err("Размер JSON превышает 1 МБ"));
    }
    let missing = || err("В JSON нет объекта mcpServers");
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if !text.starts_with('{') {
        return Err(missing());
    }
    let doc: Document = serde_json::from_str(text).map_err(|_| err("Не удалось разобрать JSON"))?;
    let selected = match doc.primary {
        Section::Missing => doc.servers,
        section => section,
    };
    let Section::Servers(rows) = selected else {
        return Err(missing());
    };
    if rows.len() > 100 {
        return Err(err("За один раз можно импортировать не более 100 серверов"));
    }
    Ok(rows)
}

fn pairs(value: Option<&Value>) -> Result<Vec<Pair>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let obj = value
        .as_object()
        .ok_or_else(|| err("Поля env и headers должны быть объектами"))?;
    obj.iter()
        .map(|(key, v)| {
            let value = match v {
                Value::String(s) => s.clone(),
                Value::Number(_) | Value::Bool(_) => v.to_string(),
                _ => {
                    return Err(err(
                        "В env и headers допустимы только строки, числа и логические значения",
                    ));
                }
            };
            Ok(Pair {
                key: key.clone(),
                value,
            })
        })
        .collect()
}

fn transport(value: Value) -> Result<Transport> {
    let obj = value
        .as_object()
        .ok_or_else(|| err("Настройки сервера должны быть объектом"))?;
    if obj.contains_key("cwd") {
        return Err(err(
            "Поле cwd не поддерживается: сервер запускается в домашней папке",
        ));
    }
    let kind = match (obj.contains_key("command"), obj.contains_key("url")) {
        (true, false) => "stdio",
        (false, true) => "http",
        _ => return Err(err("Укажите ровно одно поле — command или url")),
    };
    if let Some(t) = obj.get("type") {
        let valid = match kind {
            "stdio" => t == "stdio",
            _ => matches!(
                t.as_str(),
                Some("http" | "streamable-http" | "streamableHttp" | "sse")
            ),
        };
        if !valid {
            return Err(err("Тип сервера не соответствует транспорту"));
        }
    }
    let args: Vec<String> = match obj.get("args") {
        None => vec![],
        Some(v) => {
            Deserialize::deserialize(v).map_err(|_| err("Поле args должно быть массивом строк"))?
        }
    };
    let mut config = Transport {
        transport: kind.into(),
        command: value["command"].as_str().unwrap_or_default().into(),
        url: value["url"].as_str().unwrap_or_default().into(),
        args,
        env: pairs(obj.get("env"))?,
        headers: pairs(obj.get("headers"))?,
        ..Default::default()
    };
    config.validate()?;
    Ok(config)
}

impl Manager {
    pub(super) fn import_json(&self, text: &str) -> Result<McpImportResult> {
        let rows = parse(text)?;
        self.ensure_loaded()?;
        let mut state = self.0.state.lock().unwrap();
        let mut result = McpImportResult::default();
        let mut seen = HashSet::new();
        for (raw, value) in rows {
            let name = raw.trim();
            let key = name.to_lowercase();
            let saved = (|| -> Result<ServerInput> {
                if name.is_empty() || name.chars().count() > 40 {
                    return Err(err("Введите название MCP-сервера от 1 до 40 символов"));
                }
                if !seen.insert(key.clone()) {
                    return Err(err("Название повторяется в этом JSON"));
                }
                let mut input = ServerInput {
                    name: name.into(),
                    enabled: true,
                    config: transport(value)?,
                    ..Default::default()
                };
                if let Some(server) = state
                    .servers
                    .values()
                    .find(|s| s.input.name.to_lowercase() == key)
                {
                    if server.input.config.transport.is_empty() {
                        return Err(err("Удалите повреждённую запись перед импортом"));
                    }
                    input.id.clone_from(&server.input.id);
                    input.enabled = server.input.enabled;
                    input
                        .config
                        .disabled_tools
                        .clone_from(&server.input.config.disabled_tools);
                }
                let new = input.id.is_empty();
                self.0
                    .db
                    .mcp_save(&mut input)
                    .map_err(|_| err("Не удалось сохранить настройки MCP-сервера"))?;
                if new {
                    result.imported += 1
                } else {
                    result.updated += 1
                }
                Ok(input)
            })();
            match saved {
                Ok(input) => self.install(&mut state, input, None),
                Err(e) => result.errors.push(ImportError {
                    name: name.into(),
                    error: e.to_string(),
                }),
            }
        }
        if result.imported + result.updated > 0 {
            state.rebuild();
            drop(state);
            self.0.emit();
        }
        Ok(result)
    }
}
