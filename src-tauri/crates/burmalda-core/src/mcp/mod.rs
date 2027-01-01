mod client;
pub mod commands;
mod config;
mod http;
mod import;
mod protocol;
mod stdio;
#[cfg(test)]
mod tests;

use crate::{
    db::Db,
    error::{Result, err},
    tools::Output,
};
use client::{CALL, CONNECT, Client, REFRESH};
pub use config::ServerInput;
pub use import::McpImportResult;
use protocol::Tool;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub fn is_tool(name: &str) -> bool {
    name.starts_with("mcp__")
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    #[serde(flatten)]
    input: ServerInput,
    status: &'static str,
    tools_count: usize,
    tools: Vec<Tool>,
    error: Option<String>,
    log: Option<String>,
}
struct Server {
    lifetime: CancellationToken,
    input: ServerInput,
    client: Option<Arc<Client>>,
    tools: Option<Vec<Tool>>,
    error: Option<String>,
    warning: Option<String>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.lifetime.cancel();
        if let Some(c) = &self.client {
            c.stop.cancel()
        }
    }
}
impl Server {
    fn enabled_tools(&self) -> impl Iterator<Item = &Tool> {
        self.tools
            .iter()
            .flatten()
            .filter(|t| !self.input.config.disabled_tools.contains(&t.name))
    }
    fn view(&self) -> ServerView {
        let status = if self.input.config.transport.is_empty() {
            "error"
        } else if !self.input.enabled {
            "disabled"
        } else if self.error.is_some() {
            "reconnecting"
        } else if self.tools.is_some() {
            "ready"
        } else {
            "connecting"
        };
        let tools = self.tools.clone().unwrap_or_default();
        let mut log = self
            .client
            .as_ref()
            .map(|c| c.log.lock().unwrap().trim().to_owned())
            .unwrap_or_default();
        if let Some(warning) = &self.warning {
            log.push('\n');
            log.push_str(warning)
        }
        ServerView {
            input: self.input.clone(),
            status,
            tools_count: self.enabled_tools().count(),
            tools,
            error: self.error.clone(),
            log: (!log.is_empty()).then_some(log),
        }
    }
}

struct Route {
    server: String,
    original: String,
    client: Weak<Client>,
    generation: u64,
}

impl Route {
    // A Streamable HTTP 404 can renew a session without replacing its Client.
    fn active_client(&self) -> Option<Arc<Client>> {
        let c = self.client.upgrade()?;
        if c.stop.is_cancelled() || c.session.lock().unwrap().generation != self.generation {
            return None;
        }
        Some(c)
    }
}

#[derive(Default)]
pub struct Catalog {
    pub schemas: Vec<Value>,
    routes: HashMap<String, Route>,
}
impl Catalog {
    pub(crate) fn grant_key(
        &self,
        root: &std::path::Path,
        name: &str,
        args: &Value,
    ) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let scope = if is_tool(name) {
            let route = self.routes.get(name)?;
            let client = route.active_client()?;
            json!([
                root,
                name,
                args,
                client.connection_id,
                route.generation,
                route.original
            ])
        } else {
            json!([root, name, args])
        };
        Some(Sha256::digest(scope.to_string()).into())
    }
    pub fn reference(&self, name: &str) -> Option<Value> {
        self.routes
            .get(name)
            .map(|r| json!({"server":r.server,"tool":r.original}))
    }
}

#[derive(Default)]
struct Registry {
    loaded: bool,
    servers: HashMap<String, Server>,
    catalog: Arc<Catalog>,
}
impl Registry {
    fn rebuild(&mut self) {
        let (entries, mut warnings) = protocol::catalog(
            self.servers
                .iter()
                .map(|(id, s)| (id.as_str(), s.input.name.as_str(), s.enabled_tools())),
        );
        for (id, s) in &mut self.servers {
            s.warning = warnings.remove(id)
        }
        let mut catalog = Catalog::default();
        for entry in entries {
            let server = &self.servers[&entry.id];
            let Some(client) = &server.client else {
                continue;
            };
            let name = entry.schema["name"].as_str().unwrap().to_owned();
            catalog.routes.insert(
                name,
                Route {
                    server: server.input.name.clone(),
                    original: entry.original,
                    client: Arc::downgrade(client),
                    generation: client.session.lock().unwrap().generation,
                },
            );
            catalog.schemas.push(entry.schema);
        }
        self.catalog = Arc::new(catalog);
    }
}

struct Inner {
    db: Db,
    http: reqwest::Client,
    sink: Mutex<Option<Arc<dyn crate::EventSink>>>,
    state: Mutex<Registry>,
    delays: [Duration; 5],
}
impl Inner {
    // Each installed server owns a single retry loop. Never keep the manager
    // alive while waiting for I/O, a list change or the next retry.
    async fn monitor(
        owner: Weak<Self>,
        id: String,
        mut client: Arc<Client>,
        lifetime: CancellationToken,
        delays: [Duration; 5],
    ) {
        let mut attempt = 0;
        loop {
            let mut initial = true;
            loop {
                let request = async {
                    if initial {
                        let connect = async {
                            client.handshake().await?;
                            client.list().await
                        };
                        tokio::time::timeout(CONNECT, connect)
                            .await
                            .unwrap_or_else(|_| Err("Время подключения истекло (60 с)".into()))
                    } else {
                        client.changed.notified().await;
                        tokio::time::timeout(REFRESH, client.list())
                            .await
                            .unwrap_or_else(|_| {
                                Err("Истекло время обновления списка инструментов".into())
                            })
                    }
                };
                let result = tokio::select! {
                    biased;
                    _ = lifetime.cancelled() => break,
                    _ = client.stop.cancelled() => Err(client.failure.lock().unwrap().clone()
                        .unwrap_or_else(|| client::LOST.into())),
                    result = request => result,
                };
                let Some(manager) = owner.upgrade() else {
                    break;
                };
                let failed = result.is_err();
                manager.update(&id, &client, result);
                if failed {
                    break;
                }
                initial = false;
                attempt = 0;
            }
            client.stop.cancel();
            let deadline = tokio::time::Instant::now() + delays[attempt];
            attempt = (attempt + 1).min(delays.len() - 1);
            // Bound cleanup by the retry deadline. Closing a replaced connection
            // remains best-effort even when the lifetime is already cancelled.
            let _ = tokio::time::timeout_at(deadline, client.close_http()).await;
            tokio::select! {
                biased;
                _ = lifetime.cancelled() => return,
                _ = tokio::time::sleep_until(deadline) => {}
            }
            let Some(manager) = owner.upgrade() else {
                return;
            };
            let mut state = manager.state.lock().unwrap();
            let Some(server) = state.servers.get_mut(&id) else {
                return;
            };
            if lifetime.is_cancelled() || !server.input.enabled {
                return;
            }
            client = Client::new(server.input.config.clone(), manager.http.clone());
            server.client = Some(client.clone());
        }
    }
    fn emit(&self) {
        if let Some(sink) = self.sink.lock().unwrap().as_ref() {
            sink.emit("mcp-changed", Value::Null);
        }
    }
    fn update(&self, id: &str, c: &Arc<Client>, result: protocol::Rpc<Vec<Tool>>) {
        let mut state = self.state.lock().unwrap();
        let Some(s) = state.servers.get_mut(id) else {
            return;
        };
        if !s
            .client
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, c))
        {
            return;
        }
        match result {
            Ok(tools) => {
                s.tools = Some(tools);
                s.error = None;
            }
            Err(error) => {
                s.tools = None;
                s.error = Some(format!(
                    "MCP-сервер «{}»: {}",
                    s.input.name,
                    protocol::cut(&c.config.redact(&error), 2048)
                ));
                c.stop.cancel();
            }
        }
        state.rebuild();
        drop(state);
        self.emit();
    }
}

#[derive(Clone)]
pub struct Manager(Arc<Inner>);
impl Manager {
    pub fn new(db: Db) -> Result<Self> {
        Self::with_delays(db, [2, 5, 10, 20, 30].map(Duration::from_secs))
    }
    fn with_delays(db: Db, delays: [Duration; 5]) -> Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| err("Не удалось создать клиент HTTP для MCP"))?;
        Ok(Self(Arc::new(Inner {
            db,
            http,
            delays,
            sink: Mutex::default(),
            state: Mutex::default(),
        })))
    }
    pub fn start(&self, sink: Arc<dyn crate::EventSink>) -> tokio::task::JoinHandle<()> {
        *self.0.sink.lock().unwrap() = Some(sink);
        let manager = self.clone();
        tokio::spawn(async move {
            if manager.ensure_loaded().is_ok() {
                manager.0.emit();
            }
        })
    }
    pub fn shutdown(&self) {
        self.0.sink.lock().unwrap().take();
        let mut state = self.0.state.lock().unwrap();
        state.servers.clear();
        state.loaded = true;
        state.rebuild();
    }
    fn ensure_loaded(&self) -> Result<()> {
        let mut state = self.0.state.lock().unwrap();
        if !state.loaded {
            for row in self.0.db.mcp_load()? {
                self.install(&mut state, row.input, row.error);
            }
            state.loaded = true;
        }
        Ok(())
    }
    fn install(&self, state: &mut Registry, input: ServerInput, error: Option<String>) {
        let id = input.id.clone();
        let lifetime = CancellationToken::new();
        let client = (input.enabled && error.is_none())
            .then(|| Client::new(input.config.clone(), self.0.http.clone()));
        state.servers.insert(
            id.clone(),
            Server {
                lifetime: lifetime.clone(),
                input,
                client: client.clone(),
                tools: None,
                error,
                warning: None,
            },
        );
        if let Some(c) = client {
            tokio::spawn(Inner::monitor(
                Arc::downgrade(&self.0),
                id,
                c,
                lifetime,
                self.0.delays,
            ));
        }
    }
    fn list(&self) -> Result<Vec<ServerView>> {
        self.ensure_loaded()?;
        let mut views: Vec<_> = self
            .0
            .state
            .lock()
            .unwrap()
            .servers
            .values()
            .map(Server::view)
            .collect();
        views.sort_by_cached_key(|s| s.input.name.to_lowercase());
        Ok(views)
    }
    fn change(&self, edit: impl FnOnce(&Registry) -> Result<ServerInput>) -> Result<ServerView> {
        self.ensure_loaded()?;
        let mut state = self.0.state.lock().unwrap();
        let mut input = edit(&state)?;
        self.0.db.mcp_save(&mut input)?;
        let id = input.id.clone();
        self.install(&mut state, input, None);
        state.rebuild();
        let view = state.servers[&id].view();
        drop(state);
        self.0.emit();
        Ok(view)
    }
    fn set_tool_enabled(&self, id: &str, tool: &str, enabled: bool) -> Result<ServerView> {
        self.ensure_loaded()?;
        let mut state = self.0.state.lock().unwrap();
        let server = state
            .servers
            .get_mut(id)
            .ok_or_else(|| err("MCP-сервер не найден"))?;
        let tools = server
            .tools
            .as_ref()
            .ok_or_else(|| err("Список инструментов ещё не получен"))?;
        if !tools.iter().any(|t| t.name == tool) {
            return Err(err("Инструмент не найден"));
        }
        let mut input = server.input.clone();
        let disabled = &mut input.config.disabled_tools;
        disabled.retain(|name| name != tool);
        if !enabled {
            disabled.push(tool.to_owned());
        }
        self.0.db.mcp_save(&mut input)?;
        server.input = input;
        state.rebuild();
        let view = state.servers[id].view();
        drop(state);
        self.0.emit();
        Ok(view)
    }
    fn toggle(&self, id: &str, enabled: Option<bool>) -> Result<ServerView> {
        self.change(|state| {
            let mut input = state
                .servers
                .get(id)
                .ok_or_else(|| err("MCP-сервер не найден"))?
                .input
                .clone();
            if let Some(v) = enabled {
                input.enabled = v
            } else if !input.enabled {
                return Err(err("Сначала включите MCP-сервер"));
            }
            Ok(input)
        })
    }
    fn delete(&self, id: &str) -> Result<()> {
        self.ensure_loaded()?;
        let mut state = self.0.state.lock().unwrap();
        self.0.db.mcp_delete(id)?;
        state.servers.remove(id);
        state.rebuild();
        drop(state);
        self.0.emit();
        Ok(())
    }
    pub fn catalog(&self) -> Arc<Catalog> {
        self.0.state.lock().unwrap().catalog.clone()
    }
    pub fn available(&self, catalog: &Catalog, name: &str) -> bool {
        catalog.routes.get(name).is_some_and(|route| {
            self.catalog().routes.get(name).is_some_and(|r| {
                r.client.ptr_eq(&route.client)
                    && r.original == route.original
                    && r.generation == route.generation
                    && route.active_client().is_some()
            })
        })
    }
    pub async fn call(
        &self,
        catalog: &Catalog,
        name: &str,
        args: &Value,
        stop: &CancellationToken,
        images: bool,
    ) -> Output {
        let unavailable = || Output::fail(format!("MCP-инструмент {name} больше недоступен"));
        let Some(route) = catalog.routes.get(name) else {
            return unavailable();
        };
        // An approval for a previous connection must never be routed to its replacement.
        if !self.available(catalog, name) {
            return unavailable();
        }
        let Some(c) = route.active_client() else {
            return unavailable();
        };
        match c.call(&route.original, args, stop, CALL).await {
            Ok(result) => {
                let mut out = protocol::output(result, images);
                if out.error {
                    out.output = c.config.redact(&out.output);
                }
                out
            }
            Err(_) if stop.is_cancelled() => Output::fail("Операция отменена"),
            Err(reason) => Output::fail(format!(
                "MCP-сервер «{}»: {}",
                route.server,
                protocol::cut(&c.config.redact(&reason), 2048)
            )),
        }
    }
}
