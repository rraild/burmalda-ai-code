use super::{
    config::Transport,
    http::Session,
    protocol::{self, MAX_BYTES, Rpc, Tool},
    stdio,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

pub const CONNECT: Duration = Duration::from_secs(60);
pub const REFRESH: Duration = Duration::from_secs(30);
pub const CALL: Duration = Duration::from_secs(120);
pub const LOST: &str = "Соединение с MCP-сервером потеряно";

pub struct Client {
    pub connection_id: String,
    pub config: Transport,
    pub http: reqwest::Client,
    pub session: Mutex<Session>,
    pub renew: tokio::sync::Mutex<()>,
    pub stop: CancellationToken,
    pub changed: Notify,
    pub log: Mutex<String>,
    pub failure: Mutex<Option<String>>,
    writer: mpsc::Sender<Value>,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
}

// Removing the sender on drop also covers timeouts and abandoned futures.
struct Pending<'a>(&'a Client, u64);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap().remove(&self.1);
    }
}

impl Client {
    pub fn new(config: Transport, http: reqwest::Client) -> Arc<Self> {
        let (writer, rx) = mpsc::channel(32);
        let c = Arc::new(Self {
            connection_id: crate::db::id(),
            config,
            http,
            session: Mutex::default(),
            renew: tokio::sync::Mutex::default(),
            stop: CancellationToken::new(),
            changed: Notify::new(),
            log: Mutex::default(),
            failure: Mutex::default(),
            writer,
            next: AtomicU64::new(1),
            pending: Mutex::default(),
        });
        if c.config.transport == "stdio" {
            let conn = c.clone();
            tokio::spawn(async move {
                tokio::select! {biased;
                    _=conn.stop.cancelled()=>(),
                    err=stdio::serve(&conn,rx)=>conn.disconnect(err),
                }
            });
        }
        c
    }
    pub fn disconnect(&self, reason: String) {
        *self.failure.lock().unwrap() = Some(reason);
        self.stop.cancel();
    }
    pub fn diagnostic(&self, line: &str) {
        let safe = self.config.redact(line);
        let mut log = self.log.lock().unwrap();
        log.push_str(&safe);
        log.push('\n');
        if log.len() > 4096 {
            let cut = log.ceil_char_boundary(log.len() - 4096);
            log.drain(..cut);
        }
    }
    pub fn incoming(&self, msg: Value) -> Rpc<Option<Value>> {
        if msg["jsonrpc"] != "2.0" {
            return Err("Некорректное сообщение JSON-RPC".into());
        }
        if let Some(method) = msg["method"].as_str() {
            if msg.get("id").is_some() {
                return Ok(Some(protocol::response(&msg)));
            }
            if method == "notifications/tools/list_changed" {
                self.changed.notify_one()
            }
        } else if let Some(id) = msg["id"].as_u64()
            && let Some(tx) = self.pending.lock().unwrap().remove(&id)
        {
            let _ = tx.send(msg);
        }
        Ok(None)
    }
    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.pending.lock().unwrap().len()
    }
    fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }
    pub async fn send(&self, msg: Value) -> Rpc<()> {
        if self.config.transport == "stdio" {
            self.writer.send(msg).await.map_err(|_| LOST.to_owned())
        } else {
            self.post_one_way(&msg).await
        }
    }
    async fn exchange(self: &Arc<Self>, id: u64, method: &str, params: Value) -> Rpc<Value> {
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        if msg.to_string().len() > MAX_BYTES {
            return Err("Запрос MCP превышает 10 МиБ".into());
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let _pending = Pending(self, id);
        if self.config.transport == "http" {
            if let Some(reply) = self.post_request(&msg).await? {
                return protocol::result(reply);
            }
        } else {
            self.send(msg).await?
        }
        protocol::result(rx.await.map_err(|_| LOST.to_owned())?)
    }
    pub async fn handshake(self: &Arc<Self>) -> Rpc<()> {
        let reply = self
            .exchange(self.id(), "initialize", protocol::initialize())
            .await?;
        let v = protocol::version(&reply)?;
        self.session.lock().unwrap().version = Some(v);
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        self.listen_http();
        Ok(())
    }
    pub async fn list(self: &Arc<Self>) -> Rpc<Vec<Tool>> {
        let mut params = json!({});
        let mut all = Vec::new();
        let mut seen = 0;
        for page in 0..10 {
            let mut reply = self.exchange(self.id(), "tools/list", params).await?;
            let items = reply["tools"]
                .as_array_mut()
                .ok_or("Сервер не вернул список инструментов MCP")?;
            for item in items {
                if seen >= 500 {
                    self.diagnostic("Получены первые 500 инструментов");
                    break;
                }
                seen += 1;
                let mut t: Tool = serde_json::from_value(item.take())
                    .map_err(|_| "Некорректное описание инструмента MCP")?;
                if t.name.is_empty() || t.name.len() > 4096 {
                    self.diagnostic("Пропущено недопустимое имя инструмента");
                    continue;
                }
                t.description = protocol::cut(&t.description, 1000);
                if t.input_schema["type"] != "object" {
                    t.input_schema = Value::Null;
                }
                if t.input_schema.to_string().len() > 16384 {
                    self.diagnostic("Пропущена схема размером более 16 КБ");
                    continue;
                }
                all.push(t);
            }
            let Some(cursor) = reply["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                break;
            };
            if page == 9 || seen >= 500 {
                self.diagnostic("Достигнут предел списка инструментов MCP");
                break;
            }
            params = json!({"cursor":cursor});
        }
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all.dedup_by(|a, b| a.name == b.name);
        Ok(all)
    }
    pub async fn call(
        self: &Arc<Self>,
        name: &str,
        args: &Value,
        stop: &CancellationToken,
        wait: Duration,
    ) -> Rpc<Value> {
        let id = self.id();
        let request = self.exchange(id, "tools/call", json!({"name":name,"arguments":args}));
        let reason = tokio::select! {biased;
            _=self.stop.cancelled()=>return Err(LOST.into()),
            _=stop.cancelled()=>"Операция отменена",
            result=timeout(wait,request)=>match result{Ok(r)=>return r,Err(_)=>"Время ожидания вызова MCP истекло"},
        };
        let conn = self.clone();
        tokio::spawn(async move {
            let msg = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id,"reason":reason}});
            let _ = timeout(Duration::from_secs(3), conn.send(msg)).await;
        });
        Err(reason.into())
    }
}
