use crate::{
    auth::tokens,
    db::{self, Db},
    error::{Result, err},
};
use reqwest::{
    Url,
    header::{HeaderName, HeaderValue},
};
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
pub struct Pair {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Transport {
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<Pair>,
    pub url: String,
    pub headers: Vec<Pair>,
    pub disabled_tools: Vec<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct ServerInput {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(flatten)]
    pub config: Transport,
}

impl Transport {
    pub fn validate(&mut self) -> Result<()> {
        self.disabled_tools.sort();
        self.disabled_tools.dedup();
        match self.transport.as_str() {
            "stdio" => {
                self.url.clear();
                self.headers.clear();
                self.command = self.command.trim().to_owned();
                if self.command.is_empty() || self.command.contains('\0') {
                    return Err(err("Укажите команду запуска MCP-сервера"));
                }
                if self.args.len() > 100 || self.args.iter().any(|a| a.contains('\0')) {
                    return Err(err("Допустимо до 100 аргументов без нулевых символов"));
                }
                if self.env.len() > 50 {
                    return Err(err("Допустимо до 50 переменных окружения"));
                }
                for p in &self.env {
                    if p.key.trim().is_empty()
                        || p.key.contains(['=', '\0'])
                        || p.value.contains('\0')
                        || p.value.len() > 8192
                    {
                        return Err(err(
                            "Проверьте имя и значение переменной окружения (до 8 КБ)",
                        ));
                    }
                }
            }
            "http" => {
                self.command.clear();
                self.args.clear();
                self.env.clear();
                self.url = self.url.trim().to_owned();
                let url = Url::parse(&self.url).map_err(|_| err("Некорректный URL MCP-сервера"))?;
                if !matches!(url.scheme(), "http" | "https")
                    || !self
                        .url
                        .to_ascii_lowercase()
                        .starts_with(&format!("{}://", url.scheme()))
                    || url.host().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || self.url.chars().count() > 2048
                    || self.url.contains(['\r', '\n'])
                {
                    return Err(err(
                        "Укажите URL HTTP или HTTPS без данных входа (до 2048 символов)",
                    ));
                }
                if self.headers.len() > 30 {
                    return Err(err("Допустимо до 30 заголовков"));
                }
                for p in &self.headers {
                    let key = HeaderName::from_bytes(p.key.as_bytes())
                        .map_err(|_| err("Недопустимое имя HTTP-заголовка"))?;
                    if matches!(
                        key.as_str(),
                        "content-type"
                            | "accept"
                            | "mcp-session-id"
                            | "mcp-protocol-version"
                            | "host"
                            | "content-length"
                            | "transfer-encoding"
                    ) {
                        return Err(err("Служебные заголовки MCP и HTTP задаются приложением"));
                    }
                    if p.value.len() > 8192 || HeaderValue::from_str(&p.value).is_err() {
                        return Err(err("Недопустимое значение HTTP-заголовка (до 8 КБ)"));
                    }
                }
            }
            _ => return Err(err("Выберите транспорт stdio или HTTP")),
        }
        Ok(())
    }

    fn secrets(&mut self, seal: bool) -> Result<()> {
        for pair in self.env.iter_mut().chain(&mut self.headers) {
            pair.value = if seal {
                tokens::seal(&pair.value)
                    .map_err(|_| err("Не удалось защитить данные MCP-сервера"))?
            } else {
                tokens::open(&pair.value)
                    .map_err(|_| err("Не удалось расшифровать сохранённые данные MCP-сервера"))?
            };
        }
        Ok(())
    }
    pub fn redact(&self, text: &str) -> String {
        let mut safe = text.to_owned();
        for p in self.env.iter().chain(&self.headers) {
            for value in [
                p.value.as_str(),
                p.value.split_once(' ').map_or("", |(_, v)| v),
            ] {
                if !value.is_empty() {
                    safe = safe.replace(value, "•••");
                }
            }
        }
        safe
    }
}

pub struct LoadedServer {
    pub input: ServerInput,
    pub error: Option<String>,
}

fn read_transport(row: &rusqlite::Row<'_>) -> Result<Transport> {
    let damaged = || err("Повреждены настройки MCP-сервера");
    let raw: String = row.get(3).map_err(|_| damaged())?;
    let mut config: Transport = serde_json::from_str(&raw).map_err(|_| damaged())?;
    config.secrets(false)?;
    config.validate()?;
    Ok(config)
}

impl Db {
    pub fn mcp_load(&self) -> Result<Vec<LoadedServer>> {
        let db = self.conn()?;
        let mut stmt = db.prepare("SELECT id,name,enabled,config FROM mcp_servers")?;
        let mut rows = stmt.query([])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            // Keep the row addressable without exposing a partly decrypted config.
            let (config, error) = match read_transport(row) {
                Ok(config) => (config, None),
                Err(e) => (Transport::default(), Some(e.to_string())),
            };
            result.push(LoadedServer {
                input: ServerInput {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    enabled: row.get(2)?,
                    config,
                },
                error,
            });
        }
        Ok(result)
    }

    pub fn mcp_save(&self, input: &mut ServerInput) -> Result<()> {
        input.name = input.name.trim().to_owned();
        if input.name.is_empty() || input.name.chars().count() > 40 {
            return Err(err("Введите название MCP-сервера от 1 до 40 символов"));
        }
        input.config.validate()?;
        let mut config = input.config.clone();
        config.secrets(true)?;
        let encoded = serde_json::to_string(&config)?;
        let mut db = self.conn()?;
        let tx = db.transaction()?;
        let name = input.name.to_lowercase();
        for other in tx
            .prepare("SELECT name FROM mcp_servers WHERE id<>?")?
            .query_map([&input.id], |r| r.get::<_, String>(0))?
        {
            if other?.to_lowercase() == name {
                return Err(err("MCP-сервер с таким названием уже существует"));
            }
        }
        let now = db::now();
        if input.id.is_empty() {
            input.id = db::id();
            tx.execute("INSERT INTO mcp_servers(id,name,config,enabled,created_at,updated_at) VALUES(?,?,?,?,?,?)",params![input.id,input.name,encoded,input.enabled,now,now])?;
        } else if tx.execute(
            "UPDATE mcp_servers SET name=?,config=?,enabled=?,updated_at=? WHERE id=?",
            params![input.name, encoded, input.enabled, now, input.id],
        )? == 0
        {
            return Err(err("MCP-сервер не найден"));
        }
        tx.commit()?;
        Ok(())
    }
    pub fn mcp_delete(&self, id: &str) -> Result<()> {
        if self
            .conn()?
            .execute("DELETE FROM mcp_servers WHERE id=?", [id])?
            == 0
        {
            return Err(err("MCP-сервер не найден"));
        }
        Ok(())
    }
}
