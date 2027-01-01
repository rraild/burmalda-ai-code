use super::{
    client::{CONNECT, Client, LOST},
    protocol::{MAX_BYTES, Rpc},
};
use eventsource_stream::{Event, Eventsource};
use futures_util::{Stream, StreamExt};
use reqwest::{RequestBuilder, Response, StatusCode, Url, header};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{sync::oneshot, time::timeout};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub struct Session {
    pub version: Option<String>,
    id: Option<String>,
    legacy: Option<Url>,
    stream: CancellationToken,
    pub(super) generation: u64,
}

// A caller may cancel while renewing an expired session. Roll back the
// incomplete handshake so the next call can retry with the previous id.
struct Renewal<'a> {
    client: &'a Client,
    previous: Option<Session>,
}
impl Drop for Renewal<'_> {
    fn drop(&mut self) {
        if let Some(old) = self.previous.take() {
            let mut active = self.client.session.lock().unwrap();
            active.stream.cancel();
            *active = old;
        }
    }
}

fn status(s: StatusCode) -> String {
    let code = s.as_u16();
    match code {
        401 | 403 => format!("Сервер отклонил авторизацию (HTTP {code})"),
        300..=399 => format!("Перенаправление MCP запрещено (HTTP {code})"),
        _ => format!("Ошибка MCP-сервера (HTTP {code})"),
    }
}
fn network(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "Истекло время ожидания HTTP".into()
    } else {
        "Не удалось подключиться к MCP-серверу по HTTP".into()
    }
}
fn content_type(response: &Response) -> &str {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
}
async fn json_body(client: &Client, mut response: Response) -> Rpc<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(network)
        .inspect_err(|reason| client.disconnect(reason.clone()))?
    {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err("Ответ MCP превышает 10 МиБ".into());
        }
        bytes.extend(chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Некорректный JSON в ответе HTTP".into())
}

// Limit the frame before the SSE decoder buffers it, including unterminated data.
fn events(r: Response) -> impl Stream<Item = Rpc<Event>> {
    let (mut length, mut empty) = (0usize, true);
    r.bytes_stream()
        .map(move |part| {
            let chunk = part.map_err(|_| LOST)?;
            for &b in &chunk {
                length += 1;
                if length > MAX_BYTES {
                    return Err("Событие MCP превышает 10 МиБ");
                }
                if b == b'\n' {
                    if empty {
                        length = 0
                    }
                    empty = true;
                } else if b != b'\r' {
                    empty = false
                }
            }
            Ok(chunk)
        })
        .eventsource()
        .map(|event| event.map_err(|_| "Ошибка чтения SSE или событие больше 10 МиБ".into()))
}

impl Client {
    fn headers(&self, mut req: RequestBuilder, s: &Session) -> RequestBuilder {
        for p in &self.config.headers {
            req = req.header(&p.key, &p.value)
        }
        if let Some(id) = &s.id {
            req = req.header("Mcp-Session-Id", id)
        }
        if let Some(v) = &s.version {
            req = req.header("MCP-Protocol-Version", v)
        }
        req
    }
    async fn post(&self, msg: &Value, s: &Session) -> Rpc<Response> {
        let target = s
            .legacy
            .as_ref()
            .map(Url::as_str)
            .unwrap_or(&self.config.url);
        let req = self
            .http
            .post(target)
            .header(header::ACCEPT, "application/json, text/event-stream")
            .json(msg);
        self.headers(req, s)
            .send()
            .await
            .map_err(network)
            .inspect_err(|reason| self.disconnect(reason.clone()))
    }
    pub async fn post_one_way(&self, msg: &Value) -> Rpc<()> {
        let session = self.session.lock().unwrap().clone();
        let response = self.post(msg, &session).await?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(status(response.status()))
        }
    }
    async fn event(&self, event: Event) -> Rpc<Option<Value>> {
        if event.data.trim().is_empty() {
            return Ok(None);
        }
        let msg: Value =
            serde_json::from_str(&event.data).map_err(|_| "Некорректный JSON в событии SSE")?;
        if msg.get("method").is_some() {
            if let Some(reply) = self.incoming(msg)? {
                timeout(Duration::from_secs(10), self.post_one_way(&reply))
                    .await
                    .map_err(|_| LOST)??;
            }
            Ok(None)
        } else {
            Ok(Some(msg))
        }
    }

    async fn stream(&self, s: Session, mut endpoint: Option<oneshot::Sender<()>>) -> Rpc<()> {
        let base = Url::parse(&self.config.url).map_err(|_| "Некорректный URL MCP")?;
        let req = self
            .http
            .get(base.clone())
            .header(header::ACCEPT, "text/event-stream");
        let response = self.headers(req, &s).send().await.map_err(network)?;
        if response.status() != StatusCode::OK {
            return Err(status(response.status()));
        }
        if content_type(&response) != "text/event-stream" {
            return Err("Сервер не открыл поток SSE".into());
        }
        let mut stream = Box::pin(events(response));
        while let Some(event) = stream.next().await {
            let event = event?;
            if let Some(tx) = endpoint.take() {
                if event.event != "endpoint" {
                    return Err("Сервер SSE не указал endpoint".into());
                }
                let url = base
                    .join(event.data.trim())
                    .map_err(|_| "Некорректный endpoint SSE")?;
                // Never send configured credentials to a different origin.
                if url.as_str().len() > 2048
                    || url.origin() != base.origin()
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    return Err("Адрес endpoint SSE должен принадлежать тому же источнику".into());
                }
                self.session.lock().unwrap().legacy = Some(url);
                let _ = tx.send(());
            } else if let Some(reply) = self.event(event).await? {
                self.incoming(reply)?;
            }
        }
        // Once the server accepted the event stream, EOF also ends our subscription.
        Err(LOST.into())
    }
    fn start_stream(self: &Arc<Self>, tx: Option<oneshot::Sender<()>>) {
        let required = tx.is_some();
        let s = self.session.lock().unwrap().clone();
        let c = self.clone();
        tokio::spawn(async move {
            tokio::select! {biased;
                _=c.stop.cancelled()=>(),
                _=s.stream.cancelled()=>(),
                result=c.stream(s.clone(),tx)=>{
                    // A standalone GET stream is optional for Streamable HTTP.
                    if let Err(reason)=result && (required || reason==LOST) {c.disconnect(reason)}
                }
            }
        });
    }
    pub fn listen_http(self: &Arc<Self>) {
        if self.config.transport == "http" && self.session.lock().unwrap().legacy.is_none() {
            self.start_stream(None)
        }
    }
    pub async fn close_http(&self) {
        let s = self.session.lock().unwrap().clone();
        if s.id.is_some() {
            let req = self.headers(
                self.http
                    .delete(&self.config.url)
                    .header(header::ACCEPT, "application/json, text/event-stream"),
                &s,
            );
            let _ = timeout(Duration::from_secs(3), req.send()).await;
        }
    }

    async fn recover(self: &Arc<Self>, old: &Session) -> Rpc<()> {
        let _guard = self.renew.lock().await;
        {
            let mut active = self.session.lock().unwrap();
            if active.generation != old.generation && active.version.is_some() {
                return Ok(());
            }
            active.stream.cancel();
            *active = Session {
                generation: old.generation + 1,
                ..Session::default()
            };
        }
        let mut renewal = Renewal {
            client: self,
            previous: Some(old.clone()),
        };
        timeout(CONNECT, Box::pin(self.handshake()))
            .await
            .map_err(|_| "Истекло время повторного подключения MCP")??;
        renewal.previous = None;
        self.changed.notify_one();
        Ok(())
    }
    pub async fn post_request(self: &Arc<Self>, msg: &Value) -> Rpc<Option<Value>> {
        let init = msg["method"] == "initialize";
        // Do not race a concurrent session renewal with a request missing its session ID.
        let mut s = if init {
            self.session.lock().unwrap().clone()
        } else {
            let _guard = self.renew.lock().await;
            self.session.lock().unwrap().clone()
        };
        let mut r = self.post(msg, &s).await?;
        if init && matches!(r.status().as_u16(), 404 | 405) && s.legacy.is_none() {
            let (tx, rx) = oneshot::channel();
            self.start_stream(Some(tx));
            rx.await.map_err(|_| "Не удалось получить endpoint SSE")?;
            s = self.session.lock().unwrap().clone();
            r = self.post(msg, &s).await?;
        } else if r.status() == StatusCode::NOT_FOUND && s.id.is_some() && !init {
            self.recover(&s)
                .await
                .inspect_err(|reason| self.disconnect(reason.clone()))?;
            s = self.session.lock().unwrap().clone();
            r = self.post(msg, &s).await?;
        }
        if s.legacy.is_some() && r.status() == StatusCode::ACCEPTED {
            return Ok(None);
        }
        if r.status() != StatusCode::OK {
            let reason = status(r.status());
            if matches!(r.status().as_u16(), 401 | 403)
                || (r.status() == StatusCode::NOT_FOUND && s.id.is_some())
            {
                self.disconnect(reason.clone());
            }
            return Err(reason);
        }
        if init && let Some(id) = r.headers().get("Mcp-Session-Id") {
            let id = id
                .to_str()
                .map_err(|_| "Некорректный идентификатор MCP-сессии")?;
            self.session.lock().unwrap().id = Some(id.into());
        }
        let reply = match content_type(&r) {
            "application/json" => json_body(self, r).await?,
            "text/event-stream" => {
                let mut stream = Box::pin(events(r));
                loop {
                    let event = stream
                        .next()
                        .await
                        .unwrap_or_else(|| Err(LOST.into()))
                        .inspect_err(|reason| self.disconnect(reason.clone()))?;
                    if let Some(value) = self.event(event).await?
                        && value["id"] == msg["id"]
                    {
                        break value;
                    }
                }
            }
            _ => return Err("Ожидался ответ JSON или поток SSE".into()),
        };
        if reply["jsonrpc"] != "2.0" || reply["id"] != msg["id"] {
            return Err("Неверный идентификатор ответа JSON-RPC".into());
        }
        Ok(Some(reply))
    }
}
