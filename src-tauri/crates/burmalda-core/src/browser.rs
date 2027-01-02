use crate::{
    events::Events,
    tools::{Output, access::Access},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{
    process::{Child, Command},
    sync::{Mutex, mpsc, oneshot, watch},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;

const SNAPSHOT_JS: &str = r#"(() => {
  const clean = (s, n = 120) => (s || '').replace(/\s+/g, ' ').trim().slice(0, n);
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    const s = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none';
  };
  document.querySelectorAll('[data-burmalda-ref]').forEach((el) => el.removeAttribute('data-burmalda-ref'));
  const selector = 'a[href],button,input,textarea,select,summary,[role="button"],[role="link"],[role="textbox"],[role="searchbox"],[role="checkbox"],[role="radio"],[role="combobox"],[role="tab"],[role="menuitem"],[role="option"],[contenteditable="true"],[onclick],[tabindex]:not([tabindex="-1"])';
  const seen = new Set();
  const elements = [];
  for (const el of document.querySelectorAll(selector)) {
    if (seen.has(el) || !visible(el)) continue;
    if (el.tagName === 'INPUT' && el.type === 'hidden') continue;
    seen.add(el);
    if (elements.length >= 200) break;
    const ref = 'e' + (elements.length + 1);
    el.setAttribute('data-burmalda-ref', ref);
    let role = el.getAttribute('role') || el.tagName.toLowerCase();
    if (el.tagName === 'INPUT') role = 'input[' + (el.type || 'text') + ']';
    let name = el.getAttribute('aria-label') || el.getAttribute('placeholder') || el.getAttribute('title') ||
      (el.labels && el.labels[0] && el.labels[0].innerText) ||
      (['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) ? (el.name || el.id || '') : el.innerText) ||
      el.getAttribute('alt') || el.id || el.tagName.toLowerCase();
    const item = { ref, role, name: clean(name, 100) };
    if (el.tagName === 'A' && el.href) item.href = el.href;
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') item.disabled = true;
    if (el.type === 'checkbox' || el.type === 'radio') item.checked = !!el.checked;
    if (['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) && el.type !== 'password' && el.value) item.value = clean(el.value, 100);
    elements.push(item);
  }
  const raw = (document.body ? document.body.innerText : '').replace(/\r/g, '');
  const text = raw.split('\n').map((line) => line.replace(/[ \t]+/g, ' ').trim()).filter(Boolean).join('\n');
  return {
    url: location.href,
    title: document.title || '',
    text: text.slice(0, 8000),
    textTruncated: text.length > 8000,
    elements
  };
})()"#;

fn clip(output: String) -> String {
    if output.chars().count() <= 100_000 {
        return output;
    }
    let mut clipped = output.chars().take(100_000).collect::<String>();
    clipped.push_str("\n… вывод обрезан");
    clipped
}

fn text(output: impl Into<String>) -> Output {
    Output {
        output: clip(output.into()),
        ..Default::default()
    }
}

fn safe_key(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(100)
        .collect();
    if cleaned.is_empty() {
        "session".into()
    } else {
        cleaned
    }
}

pub fn normalize_url(input: &str) -> Result<String> {
    let raw = input.trim();
    ensure!(!raw.is_empty(), "Не указан URL");
    let candidate = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let url = reqwest::Url::parse(&candidate).map_err(|_| anyhow::anyhow!("Некорректный URL"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "Поддерживаются только адреса http и https"
    );
    ensure!(url.host_str().is_some(), "В URL не указан домен");
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "URL с логином и паролем не поддерживается"
    );
    Ok(url.to_string())
}

fn url_host(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    parsed.host_str().map(|h| h.to_ascii_lowercase())
}

fn safe_file_name(name: &str) -> Option<String> {
    let name = Path::new(name).file_name()?.to_str()?.trim();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some(name.to_owned())
}

fn format_snapshot(snapshot: &Value) -> String {
    let url = snapshot["url"].as_str().unwrap_or("");
    let title = snapshot["title"].as_str().unwrap_or("");
    let body = snapshot["text"].as_str().unwrap_or("");
    let mut out = format!("URL: {url}\nЗаголовок: {title}\n");
    if body.is_empty() {
        out.push_str("Текст страницы: (пусто)\n");
    } else {
        out.push_str("Текст страницы:\n");
        out.push_str(body);
        if snapshot["textTruncated"] == true {
            out.push_str("\n… текст обрезан");
        }
        out.push('\n');
    }
    let elements = snapshot["elements"].as_array();
    match elements {
        Some(items) if !items.is_empty() => {
            out.push_str("Интерактивные элементы:\n");
            for item in items {
                let reference = item["ref"].as_str().unwrap_or("?");
                let role = item["role"].as_str().unwrap_or("element");
                let name = item["name"].as_str().unwrap_or("");
                out.push_str(&format!("[{reference}] {role} \"{name}\""));
                if let Some(value) = item["value"].as_str().filter(|v| !v.is_empty()) {
                    out.push_str(&format!(" value=\"{value}\""));
                }
                if item["checked"].as_bool() == Some(true) {
                    out.push_str(" checked");
                }
                if item["disabled"].as_bool() == Some(true) {
                    out.push_str(" (disabled)");
                }
                if let Some(href) = item["href"].as_str().filter(|h| !h.is_empty()) {
                    out.push_str(&format!(" -> {href}"));
                }
                out.push('\n');
            }
        }
        _ => out.push_str("Интерактивных элементов не найдено.\n"),
    }
    out
}

fn find_browser_executable() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("BURMALDA_BROWSER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut candidates = Vec::new();
    #[cfg(windows)]
    {
        let roots = [
            std::env::var_os("PROGRAMFILES"),
            std::env::var_os("PROGRAMFILES(X86)"),
            std::env::var_os("PROGRAMW6432"),
            std::env::var_os("LOCALAPPDATA"),
        ];
        for root in roots.into_iter().flatten() {
            let root = PathBuf::from(root);
            candidates.push(root.join("Google/Chrome/Application/chrome.exe"));
            candidates.push(root.join("Microsoft/Edge/Application/msedge.exe"));
            candidates.push(root.join("Chromium/Application/chrome.exe"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let system = PathBuf::from("/Applications");
        let user = dirs::home_dir().map(|dir| dir.join("Applications"));
        for dir in std::iter::once(system).chain(user) {
            for name in ["Google Chrome", "Microsoft Edge", "Chromium"] {
                candidates.push(dir.join(format!("{name}.app/Contents/MacOS/{name}")));
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
        ];
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path) {
                for name in names {
                    candidates.push(dir.join(name));
                }
            }
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

struct Shared {
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>,
    out: mpsc::UnboundedSender<String>,
    closed: AtomicBool,
}

#[derive(Clone)]
struct Cdp {
    shared: Arc<Shared>,
    session: String,
}

impl Cdp {
    async fn send_raw(
        shared: &Arc<Shared>,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value> {
        ensure!(
            !shared.closed.load(Ordering::SeqCst),
            "Соединение с браузером закрыто"
        );
        let id = shared.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        shared.pending.lock().await.insert(id, tx);
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        if shared.out.send(message.to_string()).is_err() {
            shared.pending.lock().await.remove(&id);
            bail!("Соединение с браузером закрыто");
        }
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => bail!("Соединение с браузером закрыто"),
            Err(_) => {
                shared.pending.lock().await.remove(&id);
                bail!("Браузер не ответил на команду {method}");
            }
        }
    }

    async fn send(&self, method: &str, params: Value) -> Result<Value> {
        Self::send_raw(&self.shared, method, params, Some(&self.session)).await
    }

    async fn browser(&self, method: &str, params: Value) -> Result<Value> {
        Self::send_raw(&self.shared, method, params, None).await
    }
}

async fn dispatch_message(shared: &Arc<Shared>, events: &mpsc::UnboundedSender<Value>, raw: &str) {
    let Ok(message) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    if let Some(id) = message["id"].as_u64() {
        if let Some(tx) = shared.pending.lock().await.remove(&id) {
            let result = match message.get("error") {
                Some(error) => Err(anyhow::anyhow!(
                    "{}",
                    error["message"]
                        .as_str()
                        .unwrap_or("Ошибка протокола браузера")
                )),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(result);
        }
    } else if message.get("method").is_some() {
        let _ = events.send(message);
    }
}

// Asks the user through the regular per-session approval dialog. The session
// owns the grant, so reloading the app or switching mode clears it.
pub struct Approver {
    ask_fn: Arc<dyn Fn(String, Value) -> BoxFuture<'static, bool> + Send + Sync>,
}

impl Clone for Approver {
    fn clone(&self) -> Self {
        Self {
            ask_fn: self.ask_fn.clone(),
        }
    }
}

impl Approver {
    pub fn backend(
        state: Arc<crate::Engine>,
        session: String,
        run: String,
        root: PathBuf,
        stop: CancellationToken,
    ) -> Self {
        let stop_for_ask = stop.clone();
        Self {
            ask_fn: Arc::new(move |name, args| {
                let state = state.clone();
                let session = session.clone();
                let run = run.clone();
                let root = root.clone();
                let stop = stop_for_ask.clone();
                Box::pin(async move {
                    let events = Events {
                        sink: state.events.clone(),
                        session,
                        run,
                        task: None,
                    };

                    state
                        .approve(&events, &root, &name, &args, &stop, &state.mcp.catalog())
                        .await
                })
            }),
        }
    }

    #[cfg(test)]
    fn custom(
        ask: impl Fn(String, Value) -> BoxFuture<'static, bool> + Send + Sync + 'static,
    ) -> Self {
        Self {
            ask_fn: Arc::new(ask),
        }
    }

    async fn ask(&self, name: &str, args: Value) -> bool {
        (self.ask_fn)(name.to_owned(), args).await
    }
}

pub struct Manager {
    profiles: PathBuf,
    downloads: PathBuf,
    browsers: Mutex<HashMap<String, Arc<Browser>>>,
}

impl Manager {
    pub fn new(base: PathBuf) -> Self {
        let profiles = base.join("profiles");
        let downloads = base.join("downloads");
        let _ = std::fs::remove_dir_all(&profiles);
        let _ = std::fs::create_dir_all(&profiles);
        let _ = std::fs::create_dir_all(&downloads);
        Self {
            profiles,
            downloads,
            browsers: Mutex::default(),
        }
    }

    async fn open(
        &self,
        session: &str,
        show_window: bool,
        access: Access,
        approver: Option<Approver>,
        stop: &CancellationToken,
    ) -> Result<Arc<Browser>> {
        let key = safe_key(session);
        {
            let map = self.browsers.lock().await;
            if let Some(browser) = map.get(&key)
                && !browser.is_closed()
            {
                return Ok(browser.clone());
            }
        }
        let stale = self.browsers.lock().await.remove(&key);
        if let Some(stale) = stale {
            stale.shutdown().await;
        }
        let browser = Browser::launch(
            self.profiles.join(&key),
            self.downloads.join(&key),
            show_window,
            access,
            approver,
            stop,
        )
        .await?;
        let mut map = self.browsers.lock().await;
        if let Some(existing) = map.get(&key).filter(|b| !b.is_closed()) {
            let existing = existing.clone();
            drop(map);
            browser.shutdown().await;
            return Ok(existing);
        }
        map.insert(key, browser.clone());
        Ok(browser)
    }

    async fn get(&self, session: &str) -> Result<Arc<Browser>> {
        let key = safe_key(session);
        let browser = self.browsers.lock().await.get(&key).cloned();
        let Some(browser) = browser.filter(|b| !b.is_closed()) else {
            bail!("Браузер не открыт. Сначала вызовите browser_open.");
        };
        Ok(browser)
    }

    pub async fn close(&self, session: &str) {
        let key = safe_key(session);
        let browser = self.browsers.lock().await.remove(&key);
        if let Some(browser) = browser {
            browser.shutdown().await;
        }
    }

    pub fn cleanup(&self, session: &str) {
        let key = safe_key(session);
        let _ = std::fs::remove_dir_all(self.profiles.join(&key));
        let _ = std::fs::remove_dir_all(self.downloads.join(&key));
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        session: &str,
        show_window: bool,
        access: Access,
        approver: Option<Approver>,
        name: &str,
        args: &Value,
        stop: &CancellationToken,
        supports_images: bool,
    ) -> Result<Output> {
        if name == "browser_eval" && access != Access::Full {
            return Ok(Output::fail(
                "browser_eval доступен только в режиме «Полный доступ»",
            ));
        }
        if name == "browser_close" {
            self.close(session).await;
            return Ok(text("Браузер закрыт."));
        }
        if name == "browser_open" {
            let url = normalize_url(args["url"].as_str().unwrap_or_default())?;
            let browser = self
                .open(session, show_window, access, approver, stop)
                .await?;
            return browser.open(&url, stop).await;
        }
        let browser = self.get(session).await?;
        match name {
            "browser_snapshot" => browser.snapshot().await,
            "browser_click" => browser.click(args, stop).await,
            "browser_type" => browser.type_text(args, stop).await,
            "browser_key" => browser.key(args, stop).await,
            "browser_scroll" => browser.scroll(args, stop).await,
            "browser_wait" => browser.wait(args, stop).await,
            "browser_screenshot" => browser.screenshot(args, supports_images).await,
            "browser_back" => browser.back(stop).await,
            "browser_eval" => browser.eval(args).await,
            _ => bail!("Неизвестный инструмент браузера: {name}"),
        }
    }
}

struct Browser {
    cdp: Cdp,
    shared: Arc<Shared>,
    child: Mutex<Option<Child>>,
    profile: PathBuf,
    downloads_dir: PathBuf,
    access: Access,
    approver: Option<Approver>,
    approved_domains: StdMutex<HashSet<String>>,
    main_frame: StdMutex<Option<String>>,
    loading_frames: StdMutex<HashSet<String>>,
    loading_tx: watch::Sender<bool>,
    load_tx: watch::Sender<u64>,
    notice: StdMutex<Option<String>>,
    downloads: StdMutex<Vec<String>>,
    pending_downloads: StdMutex<HashMap<String, String>>,
}

impl Browser {
    async fn launch(
        profile: PathBuf,
        downloads_dir: PathBuf,
        show_window: bool,
        access: Access,
        approver: Option<Approver>,
        _stop: &CancellationToken,
    ) -> Result<Arc<Self>> {
        let executable = find_browser_executable().ok_or_else(|| {
            anyhow::anyhow!(
                "Не найден Google Chrome или Microsoft Edge. Установите браузер или задайте путь в BURMALDA_BROWSER."
            )
        })?;
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).with_context(|| "Не удалось создать профиль браузера")?;
        std::fs::create_dir_all(&downloads_dir)
            .with_context(|| "Не удалось создать папку загрузок браузера")?;
        let mut command = Command::new(&executable);
        if !show_window {
            command.arg("--headless=new");
        }
        command
            .arg("--remote-debugging-port=0")
            .arg("--remote-allow-origins=*")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-sync",
                "--disable-extensions",
                "--disable-features=Translate,MediaRouter,OptimizationHints",
                "--metrics-recording-only",
                "--mute-audio",
                "--window-size=1280,900",
                "about:blank",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        if !show_window {
            command.arg("--disable-gpu");
        }
        let mut child = command
            .spawn()
            .with_context(|| "Не удалось запустить браузер")?;
        let port_file = profile.join("DevToolsActivePort");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let (port, path) = loop {
            if let Ok(content) = std::fs::read_to_string(&port_file) {
                let mut lines = content.lines();
                if let (Some(port), Some(path)) = (lines.next(), lines.next())
                    && let Ok(port) = port.trim().parse::<u16>()
                    && path.starts_with("/devtools/")
                {
                    break (port, path.trim().to_owned());
                }
            }
            if let Some(status) = child.try_wait()? {
                bail!(
                    "Браузер завершился при запуске (код {})",
                    status.code().unwrap_or(-1)
                );
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = std::fs::remove_dir_all(&profile);
                bail!("Браузер не запустился за 15 секунд");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let url = format!("ws://127.0.0.1:{port}{path}");
        let mut connected = None;
        for _ in 0..40 {
            match connect_async(url.as_str()).await {
                Ok(pair) => {
                    connected = Some(pair);
                    break;
                }
                Err(_) => {
                    if let Some(status) = child.try_wait()? {
                        let _ = std::fs::remove_dir_all(&profile);
                        bail!(
                            "Браузер завершился при подключении (код {})",
                            status.code().unwrap_or(-1)
                        );
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
        let Some((ws, _)) = connected else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = std::fs::remove_dir_all(&profile);
            bail!("Не удалось подключиться к браузеру по CDP");
        };
        let (mut writer, mut reader) = ws.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();
        let (events, event_rx) = mpsc::unbounded_channel::<Value>();
        let shared = Arc::new(Shared {
            next_id: AtomicU64::new(1),
            pending: Mutex::default(),
            out,
            closed: AtomicBool::new(false),
        });
        tokio::spawn(async move {
            while let Some(payload) = out_rx.recv().await {
                if writer.send(Message::Text(payload.into())).await.is_err() {
                    break;
                }
            }
            let _ = writer.close().await;
        });
        let reader_shared = shared.clone();
        let reader_events = events.clone();
        tokio::spawn(async move {
            while let Some(message) = reader.next().await {
                match message {
                    Ok(Message::Text(payload)) => {
                        dispatch_message(&reader_shared, &reader_events, payload.as_str()).await;
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
            reader_shared.closed.store(true, Ordering::SeqCst);
            let pending = {
                let mut map = reader_shared.pending.lock().await;
                map.drain().map(|(_, tx)| tx).collect::<Vec<_>>()
            };
            for tx in pending {
                let _ = tx.send(Err(anyhow::anyhow!("Соединение с браузером закрыто")));
            }
        });
        let result: Result<(Cdp, Option<String>)> = async {
            let target = Cdp::send_raw(
                &shared,
                "Target.createTarget",
                json!({"url": "about:blank"}),
                None,
            )
            .await?;
            let target_id = target["targetId"]
                .as_str()
                .context("Не удалось создать вкладку браузера")?
                .to_owned();
            let attached = Cdp::send_raw(
                &shared,
                "Target.attachToTarget",
                json!({"targetId": target_id, "flatten": true}),
                None,
            )
            .await?;
            let session = attached["sessionId"]
                .as_str()
                .context("Не удалось подключиться к вкладке браузера")?
                .to_owned();
            let cdp = Cdp {
                shared: shared.clone(),
                session,
            };
            cdp.send("Page.enable", json!({})).await?;
            cdp.send("Runtime.enable", json!({})).await?;
            let tree = cdp.send("Page.getFrameTree", json!({})).await?;
            let main_frame = tree["frameTree"]["frame"]["id"].as_str().map(str::to_owned);
            cdp.browser(
                "Browser.setDownloadBehavior",
                json!({
                    "behavior": "allow",
                    "downloadPath": downloads_dir.to_string_lossy(),
                    "eventsEnabled": true
                }),
            )
            .await?;
            if access == Access::Ask {
                cdp.send(
                    "Fetch.enable",
                    json!({"patterns":[{"urlPattern":"*","resourceType":"Document","requestStage":"Request"}]}),
                )
                .await?;
            }
            Ok((cdp, main_frame))
        }
        .await;
        let (cdp, main_frame) = match result {
            Ok(value) => value,
            Err(error) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = std::fs::remove_dir_all(&profile);
                return Err(error);
            }
        };
        let (loading_tx, _) = watch::channel(false);
        let (load_tx, _) = watch::channel(0u64);
        let browser = Arc::new(Self {
            cdp,
            shared,
            child: Mutex::new(Some(child)),
            profile,
            downloads_dir,
            access,
            approver,
            approved_domains: StdMutex::default(),
            main_frame: StdMutex::new(main_frame),
            loading_frames: StdMutex::default(),
            loading_tx,
            load_tx,
            notice: StdMutex::default(),
            downloads: StdMutex::default(),
            pending_downloads: StdMutex::default(),
        });
        Browser::spawn_events(&browser, event_rx);
        Ok(browser)
    }

    fn spawn_events(browser: &Arc<Self>, mut rx: mpsc::UnboundedReceiver<Value>) {
        let weak = Arc::downgrade(browser);
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                let Some(browser) = weak.upgrade() else {
                    break;
                };
                browser.handle_event(event).await;
            }
        });
    }

    fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    async fn shutdown(&self) {
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            self.cdp.browser("Browser.close", json!({})),
        )
        .await;
        let mut child = self.child.lock().await.take();
        if let Some(child_ref) = child.as_mut() {
            match tokio::time::timeout(Duration::from_secs(3), child_ref.wait()).await {
                Ok(_) => {}
                Err(_) => {
                    let _ = child_ref.kill().await;
                    let _ = child_ref.wait().await;
                }
            }
        }
        drop(child);
        self.shared.closed.store(true, Ordering::SeqCst);
        for _ in 0..10 {
            if tokio::fs::remove_dir_all(&self.profile).await.is_err() && self.profile.exists() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            } else {
                break;
            }
        }
    }

    fn is_main_frame(&self, frame: Option<&str>) -> bool {
        let main = self.main_frame.lock().unwrap();
        match (main.as_deref(), frame) {
            (Some(main), Some(frame)) => main == frame,
            _ => false,
        }
    }

    fn set_notice(&self, message: String) {
        *self.notice.lock().unwrap() = Some(message);
    }

    fn take_notice(&self) -> Option<String> {
        self.notice.lock().unwrap().take()
    }

    async fn domain_approved(&self, host: &str) -> bool {
        if self.access != Access::Ask {
            return true;
        }
        self.approved_domains.lock().unwrap().contains(host)
    }

    async fn ensure_domain(&self, host: &str) -> bool {
        if self.domain_approved(host).await {
            return true;
        }
        let Some(approver) = &self.approver else {
            return false;
        };
        if approver
            .ask("browser_domain", json!({"domain": host}))
            .await
        {
            self.approved_domains
                .lock()
                .unwrap()
                .insert(host.to_owned());
            true
        } else {
            false
        }
    }

    async fn ask(&self, name: &str, args: Value) -> bool {
        match &self.approver {
            Some(approver) => approver.ask(name, args).await,
            None => false,
        }
    }

    async fn handle_event(self: &Arc<Self>, event: Value) {
        let method = event["method"].as_str().unwrap_or_default();
        let params = &event["params"];
        match method {
            "Page.frameStartedLoading" => {
                let frame = params["frameId"].as_str().unwrap_or_default().to_owned();
                let mut frames = self.loading_frames.lock().unwrap();
                if frames.insert(frame) {
                    let _ = self.loading_tx.send(true);
                }
            }
            "Page.loadEventFired" => {
                self.loading_frames.lock().unwrap().clear();
                let _ = self.loading_tx.send(false);
                self.load_tx.send_modify(|v| *v = v.wrapping_add(1));
            }
            "Page.frameStoppedLoading" => {
                let frame = params["frameId"].as_str().unwrap_or_default();
                let mut frames = self.loading_frames.lock().unwrap();
                if frames.remove(frame) && frames.is_empty() {
                    let _ = self.loading_tx.send(false);
                }
            }
            "Page.frameNavigated" => {
                if params["frame"]["parentId"].is_null()
                    && let Some(id) = params["frame"]["id"].as_str()
                {
                    *self.main_frame.lock().unwrap() = Some(id.to_owned());
                }
            }
            "Fetch.requestPaused" => self.on_request_paused(params).await,
            "Browser.downloadWillBegin" => self.on_download_begin(params),
            "Browser.downloadProgress" => self.on_download_progress(params),
            _ => {}
        }
    }

    async fn on_request_paused(&self, params: &Value) {
        let Some(request_id) = params["requestId"].as_str() else {
            return;
        };
        let mut allow = true;
        if params["resourceType"] == "Document"
            && self.is_main_frame(params["frameId"].as_str())
            && self.access == Access::Ask
            && let Some(host) = params["request"]["url"].as_str().and_then(url_host)
            && !self.ensure_domain(&host).await
        {
            allow = false;
            self.set_notice(format!("Переход на домен {host} отклонён пользователем."));
        }
        if allow {
            let _ = self
                .cdp
                .send("Fetch.continueRequest", json!({"requestId": request_id}))
                .await;
        } else {
            let _ = self
                .cdp
                .send(
                    "Fetch.failRequest",
                    json!({"requestId": request_id, "errorReason": "BlockedByClient"}),
                )
                .await;
        }
    }

    fn on_download_begin(self: &Arc<Self>, params: &Value) {
        let guid = params["guid"].as_str().unwrap_or_default().to_owned();
        let url = params["url"].as_str().unwrap_or_default().to_owned();
        let filename = params["suggestedFilename"]
            .as_str()
            .and_then(safe_file_name)
            .unwrap_or_else(|| "download".into());
        self.pending_downloads
            .lock()
            .unwrap()
            .insert(guid.clone(), filename.clone());
        if self.access != Access::Ask {
            return;
        }
        let browser = self.clone();
        tokio::spawn(async move {
            let host = url_host(&url).unwrap_or_default();
            let filename_for_ask = filename.clone();
            let allowed = browser
                .ask(
                    "browser_download",
                    json!({
                        "url": url,
                        "domain": host,
                        "filename": filename_for_ask
                    }),
                )
                .await;
            if !allowed {
                browser.pending_downloads.lock().unwrap().remove(&guid);
                let _ = browser
                    .cdp
                    .browser("Browser.cancelDownload", json!({"guid": guid}))
                    .await;
                tokio::time::sleep(Duration::from_millis(150)).await;
                let path = browser.downloads_dir.join(&filename);
                let _ = tokio::fs::remove_file(&path).await;
                let partial = PathBuf::from(format!("{}.crdownload", path.display()));
                let _ = tokio::fs::remove_file(partial).await;
                let shown = path.to_string_lossy().to_string();
                browser
                    .downloads
                    .lock()
                    .unwrap()
                    .retain(|file| file != &shown);
                browser.set_notice(format!(
                    "Скачивание файла {filename} отклонено пользователем."
                ));
            }
        });
    }

    fn on_download_progress(&self, params: &Value) {
        let guid = params["guid"].as_str().unwrap_or_default();
        match params["state"].as_str().unwrap_or_default() {
            "completed" => {
                let suggested = self.pending_downloads.lock().unwrap().remove(guid);
                let path = params["filePath"]
                    .as_str()
                    .map(PathBuf::from)
                    .or_else(|| suggested.map(|name| self.downloads_dir.join(name)));
                if let Some(path) = path {
                    let shown = path.to_string_lossy().to_string();
                    let mut files = self.downloads.lock().unwrap();
                    if !files.contains(&shown) {
                        files.push(shown);
                    }
                }
            }
            "canceled" => {
                self.pending_downloads.lock().unwrap().remove(guid);
            }
            _ => {}
        }
    }

    async fn evaluate(&self, expression: &str) -> Result<Value> {
        let response = self
            .cdp
            .send(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                    "userGesture": true
                }),
            )
            .await?;
        if let Some(exception) = response.get("exceptionDetails") {
            let message = exception["exception"]["description"]
                .as_str()
                .or(exception["text"].as_str())
                .unwrap_or("Ошибка JavaScript на странице");
            bail!("{message}");
        }
        Ok(response["result"]
            .get("value")
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn snapshot_value(&self) -> Result<Value> {
        let snapshot = self.evaluate(SNAPSHOT_JS).await?;
        ensure!(snapshot.is_object(), "Не удалось получить снимок страницы");
        Ok(snapshot)
    }

    async fn snapshot_with_prefix(&self, prefix: &str) -> Result<Output> {
        let value = self.snapshot_value().await?;
        let mut output = String::new();
        if let Some(notice) = self.take_notice() {
            output.push_str(&notice);
            output.push('\n');
        }
        output.push_str(prefix);
        output.push_str(&format_snapshot(&value));
        let files = self.downloads.lock().unwrap().clone();
        if !files.is_empty() {
            output.push_str("\nСкачанные файлы:\n");
            for file in files {
                output.push_str(&format!("- {file}\n"));
            }
        }
        Ok(text(output))
    }

    async fn snapshot(&self) -> Result<Output> {
        self.snapshot_with_prefix("").await
    }

    async fn wait_for_load(
        &self,
        mut changes: watch::Receiver<u64>,
        stop: &CancellationToken,
        timeout: Duration,
    ) -> Result<()> {
        tokio::select! {
            biased;
            _ = stop.cancelled() => bail!("Операция отменена"),
            result = changes.changed() => {
                result.map_err(|_| anyhow::anyhow!("Соединение с браузером закрыто"))?;
                Ok(())
            }
            _ = tokio::time::sleep(timeout) => bail!("Страница не загрузилась за {} секунд", timeout.as_secs()),
        }
    }

    async fn open(self: &Arc<Self>, url: &str, stop: &CancellationToken) -> Result<Output> {
        let host = url_host(url).context("В URL не указан домен")?;
        if !self.ensure_domain(&host).await {
            bail!("Доступ к домену {host} отклонён пользователем");
        }
        let mut changes = self.load_tx.subscribe();
        let _ = *changes.borrow_and_update();
        let response = self.cdp.send("Page.navigate", json!({"url": url})).await?;
        if let Some(error) = response["errorText"].as_str().filter(|s| !s.is_empty()) {
            bail!("Не удалось открыть страницу: {error}");
        }
        self.wait_for_load(changes, stop, Duration::from_secs(25))
            .await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        self.snapshot_with_prefix("Страница открыта.\n").await
    }

    async fn settle(&self, stop: &CancellationToken) {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(350);
        loop {
            if *self.loading_tx.borrow() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_millis(120)) => return,
                }
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_millis(35)) => {}
            }
        }
        let mut loading = self.loading_tx.subscribe();
        let waited = tokio::select! {
            biased;
            _ = stop.cancelled() => false,
            _ = async {
                while *loading.borrow() {
                    if loading.changed().await.is_err() {
                        break;
                    }
                }
                true
            } => true,
            _ = tokio::time::sleep(Duration::from_secs(20)) => false,
        };
        if !waited {
            self.loading_frames.lock().unwrap().clear();
            let _ = self.loading_tx.send(false);
        }
        tokio::select! {
            _ = stop.cancelled() => {}
            _ = tokio::time::sleep(Duration::from_millis(120)) => {}
        }
    }

    fn selector_for_click(args: &Value) -> Result<String> {
        if let Some(reference) = args["ref"].as_str().filter(|s| !s.trim().is_empty()) {
            let reference = reference.trim();
            ensure!(
                reference.starts_with('e')
                    && reference.len() > 1
                    && reference[1..].chars().all(|c| c.is_ascii_digit()),
                "Некорректный ref. Вызовите browser_snapshot и используйте ref вида e1."
            );
            return Ok(format!("[data-burmalda-ref=\"{reference}\"]"));
        }
        if let Some(selector) = args["selector"].as_str().filter(|s| !s.trim().is_empty()) {
            return Ok(selector.trim().to_owned());
        }
        bail!("Укажите ref из снимка или selector")
    }

    async fn click(&self, args: &Value, stop: &CancellationToken) -> Result<Output> {
        let selector = Self::selector_for_click(args)?;
        let selector_json = serde_json::to_string(&selector)?;
        let expression = format!(
            r#"(() => {{
  const el = document.querySelector({selector_json});
  if (!el) return {{ok:false, error:"Элемент не найден. Обновите снимок через browser_snapshot."}};
  if (el.disabled === true || el.getAttribute('aria-disabled') === 'true') return {{ok:false, error:"Элемент недоступен для нажатия."}};
  el.scrollIntoView({{block:'center', inline:'center'}});
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return {{ok:false, error:"Элемент не виден на странице."}};
  return {{ok:true, x: Math.min(Math.max(r.left + r.width / 2, 1), innerWidth - 1), y: Math.min(Math.max(r.top + r.height / 2, 1), innerHeight - 1)}};
}})()"#
        );
        let result = self.evaluate(&expression).await?;
        if result["ok"] != true {
            bail!(
                "{}",
                result["error"]
                    .as_str()
                    .unwrap_or("Не удалось нажать на элемент")
            );
        }
        let x = result["x"]
            .as_f64()
            .context("Не удалось определить координаты элемента")?;
        let y = result["y"]
            .as_f64()
            .context("Не удалось определить координаты элемента")?;
        self.cdp
            .send(
                "Input.dispatchMouseEvent",
                json!({"type":"mouseMoved","x":x,"y":y}),
            )
            .await?;
        self.cdp
            .send(
                "Input.dispatchMouseEvent",
                json!({"type":"mousePressed","x":x,"y":y,"button":"left","buttons":1,"clickCount":1}),
            )
            .await?;
        self.cdp
            .send(
                "Input.dispatchMouseEvent",
                json!({"type":"mouseReleased","x":x,"y":y,"button":"left","buttons":0,"clickCount":1}),
            )
            .await?;
        self.settle(stop).await;
        self.snapshot_with_prefix("Клик выполнен.\n").await
    }

    async fn type_text(&self, args: &Value, stop: &CancellationToken) -> Result<Output> {
        let reference = args["ref"].as_str().context("Не указан ref")?.trim();
        ensure!(
            reference.starts_with('e')
                && reference.len() > 1
                && reference[1..].chars().all(|c| c.is_ascii_digit()),
            "Некорректный ref. Вызовите browser_snapshot и используйте ref вида e1."
        );
        let value = args["text"].as_str().context("Не указан text")?;
        ensure!(
            value.chars().count() <= 10_000,
            "Слишком длинный текст для ввода"
        );
        let selector = format!("[data-burmalda-ref=\"{reference}\"]");
        let selector_json = serde_json::to_string(&selector)?;
        let expression = format!(
            r#"(() => {{
  const el = document.querySelector({selector_json});
  if (!el) return {{ok:false, error:"Элемент не найден. Обновите снимок через browser_snapshot."}};
  const tag = el.tagName;
  const editable = tag === 'INPUT' || tag === 'TEXTAREA' || el.isContentEditable;
  if (!editable) return {{ok:false, error:"Элемент не является текстовым полем."}};
  if (tag === 'INPUT' && ['checkbox','radio','file','submit','button','hidden'].includes(el.type)) return {{ok:false, error:"Элемент не является текстовым полем."}};
  el.scrollIntoView({{block:'center', inline:'center'}});
  el.focus();
  if (tag === 'INPUT' || tag === 'TEXTAREA') {{
    if (el.disabled || el.readOnly) return {{ok:false, error:"Поле недоступно для ввода."}};
    el.select();
  }} else {{
    const range = document.createRange();
    range.selectNodeContents(el);
    const selection = getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
  }}
  return {{ok:true}};
}})()"#
        );
        let result = self.evaluate(&expression).await?;
        if result["ok"] != true {
            bail!(
                "{}",
                result["error"]
                    .as_str()
                    .unwrap_or("Не удалось выбрать поле")
            );
        }
        if !value.is_empty() {
            self.cdp
                .send("Input.insertText", json!({"text": value}))
                .await?;
        }
        if args["submit"] == true {
            self.press_named_key("Enter").await?;
        }
        self.settle(stop).await;
        self.snapshot_with_prefix("Текст введён.\n").await
    }

    async fn press_named_key(&self, key: &str) -> Result<()> {
        let (code, vk, text) = match key {
            "Enter" => ("Enter", 13, Some("\r")),
            "Escape" => ("Escape", 27, None),
            "Tab" => ("Tab", 9, None),
            "Backspace" => ("Backspace", 8, None),
            "Delete" => ("Delete", 46, None),
            "ArrowUp" => ("ArrowUp", 38, None),
            "ArrowDown" => ("ArrowDown", 40, None),
            "ArrowLeft" => ("ArrowLeft", 37, None),
            "ArrowRight" => ("ArrowRight", 39, None),
            "Home" => ("Home", 36, None),
            "End" => ("End", 35, None),
            "PageUp" => ("PageUp", 33, None),
            "PageDown" => ("PageDown", 34, None),
            "Space" | " " => ("Space", 32, Some(" ")),
            _ => bail!(
                "Неизвестная клавиша: {key}. Используйте Enter, Escape, Tab, стрелки, Home, End, PageUp, PageDown, Backspace, Delete, Space или один символ."
            ),
        };
        let mut down = json!({
            "type": "keyDown",
            "key": if key == "Space" { " " } else { key },
            "code": code,
            "windowsVirtualKeyCode": vk,
            "nativeVirtualKeyCode": vk
        });
        if let Some(text) = text {
            down["text"] = json!(text);
        }
        self.cdp.send("Input.dispatchKeyEvent", down).await?;
        self.cdp
            .send(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": if key == "Space" { " " } else { key },
                    "code": code,
                    "windowsVirtualKeyCode": vk,
                    "nativeVirtualKeyCode": vk
                }),
            )
            .await?;
        Ok(())
    }

    async fn key(&self, args: &Value, stop: &CancellationToken) -> Result<Output> {
        let key = args["key"].as_str().context("Не указан key")?.trim();
        ensure!(!key.is_empty(), "Не указан key");
        if key.chars().count() == 1 {
            self.cdp
                .send("Input.insertText", json!({"text": key}))
                .await?;
        } else {
            self.press_named_key(key).await?;
        }
        self.settle(stop).await;
        self.snapshot_with_prefix("Клавиша нажата.\n").await
    }

    async fn scroll(&self, args: &Value, stop: &CancellationToken) -> Result<Output> {
        let delta = args["delta"].as_i64().unwrap_or(600);
        let mut expression = String::new();
        if let Some(reference) = args["ref"].as_str().filter(|s| !s.trim().is_empty()) {
            let reference = reference.trim();
            ensure!(
                reference.starts_with('e')
                    && reference.len() > 1
                    && reference[1..].chars().all(|c| c.is_ascii_digit()),
                "Некорректный ref. Вызовите browser_snapshot и используйте ref вида e1."
            );
            let selector = format!("[data-burmalda-ref=\"{reference}\"]");
            let selector_json = serde_json::to_string(&selector)?;
            expression.push_str(&format!(
                r#"(() => {{
  const el = document.querySelector({selector_json});
  if (!el) return {{ok:false, error:"Элемент не найден. Обновите снимок через browser_snapshot."}};
  el.scrollIntoView({{block:'nearest'}});
  if (el.scrollHeight > el.clientHeight + 1) el.scrollBy(0, {delta});
  else window.scrollBy(0, {delta});
  return {{ok:true}};
}})()"#
            ));
        } else {
            expression =
                format!("(() => {{ window.scrollBy(0, {delta}); return {{ok:true}}; }})()");
        }
        let result = self.evaluate(&expression).await?;
        if result["ok"] != true {
            bail!(
                "{}",
                result["error"]
                    .as_str()
                    .unwrap_or("Не удалось прокрутить страницу")
            );
        }
        tokio::select! {
            _ = stop.cancelled() => bail!("Операция отменена"),
            _ = tokio::time::sleep(Duration::from_millis(120)) => {}
        }
        self.snapshot_with_prefix("Страница прокручена.\n").await
    }

    async fn wait(&self, args: &Value, stop: &CancellationToken) -> Result<Output> {
        let text_value = args["text"].as_str().filter(|s| !s.is_empty());
        let selector = args["selector"].as_str().filter(|s| !s.is_empty());
        let ms = args["ms"].as_u64();
        if text_value.is_none() && selector.is_none() {
            let Some(ms) = ms else {
                bail!("Укажите ms, text или selector");
            };
            tokio::select! {
                biased;
                _ = stop.cancelled() => bail!("Операция отменена"),
                _ = tokio::time::sleep(Duration::from_millis(ms.clamp(1, 60_000))) => {}
            }
            return self.snapshot_with_prefix("Ожидание завершено.\n").await;
        }
        let timeout = ms.unwrap_or(15_000).clamp(100, 60_000);
        let mut checks = Vec::new();
        if let Some(selector) = selector {
            let selector_json = serde_json::to_string(selector)?;
            checks.push(format!("Boolean(document.querySelector({selector_json}))"));
        }
        if let Some(text_value) = text_value {
            let text_json = serde_json::to_string(text_value)?;
            checks.push(format!(
                "(document.body ? document.body.innerText : '').includes({text_json})"
            ));
        }
        let expression = format!(
            "(() => {{ try {{ return {{ok: {}, error: null}}; }} catch (e) {{ return {{ok:false, error:String(e)}}; }} }})()",
            checks.join(" && ")
        );
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
        loop {
            let result = self.evaluate(&expression).await?;
            if let Some(error) = result["error"].as_str().filter(|s| !s.is_empty()) {
                bail!("Ошибка ожидания: {error}");
            }
            if result["ok"] == true {
                return self.snapshot_with_prefix("Ожидание завершено.\n").await;
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("Не дождались нужного состояния страницы за {timeout} мс");
            }
            tokio::select! {
                biased;
                _ = stop.cancelled() => bail!("Операция отменена"),
                _ = tokio::time::sleep(Duration::from_millis(150)) => {}
            }
        }
    }

    async fn screenshot(&self, args: &Value, supports_images: bool) -> Result<Output> {
        if !supports_images {
            let value = self.snapshot_value().await?;
            let mut output = String::new();
            if let Some(notice) = self.take_notice() {
                output.push_str(&notice);
                output.push('\n');
            }
            output.push_str(
                "Модель не поддерживает изображения, поэтому вместо PNG возвращён текстовый снимок страницы.\n",
            );
            output.push_str(&format_snapshot(&value));
            return Ok(text(output));
        }
        let params = if args["fullPage"] == true {
            let metrics = self.cdp.send("Page.getLayoutMetrics", json!({})).await?;
            let size = metrics
                .get("cssContentSize")
                .or_else(|| metrics.get("contentSize"))
                .cloned()
                .unwrap_or_else(|| json!({"width": 1280.0, "height": 900.0}));
            let width = size["width"].as_f64().unwrap_or(1280.0).max(1.0);
            let height = size["height"]
                .as_f64()
                .unwrap_or(900.0)
                .clamp(1.0, 12_000.0);
            json!({
                "format":"png",
                "fromSurface":true,
                "captureBeyondViewport":true,
                "clip":{"x":0,"y":0,"width":width,"height":height,"scale":1}
            })
        } else {
            json!({"format":"png","fromSurface":true})
        };
        let shot = self.cdp.send("Page.captureScreenshot", params).await?;
        let encoded = shot["data"].as_str().context("Браузер не вернул PNG")?;
        let bytes = STANDARD
            .decode(encoded)
            .context("Некорректный PNG от браузера")?;
        let (media_type, data_url, width, height) =
            crate::attachments::image_content_bytes(&bytes, "screenshot.png")?;
        let snapshot = self.snapshot_value().await?;
        let title = snapshot["title"].as_str().unwrap_or("");
        let url = snapshot["url"].as_str().unwrap_or("");
        let mut output = String::new();
        if let Some(notice) = self.take_notice() {
            output.push_str(&notice);
            output.push('\n');
        }
        output.push_str(&format!(
            "Снимок страницы: {title}\nURL: {url}\nРазмер: {width}×{height}, {media_type}.\n"
        ));
        Ok(Output {
            output: clip(output),
            images: vec![json!({
                "mediaType": media_type,
                "dataUrl": data_url,
                "name": "screenshot.png"
            })],
            ..Default::default()
        })
    }

    // History navigation can be served from the back-forward cache without a
    // load event, so wait for the address to reach the expected entry.
    async fn wait_for_url(
        &self,
        expected: &str,
        stop: &CancellationToken,
        timeout: Duration,
    ) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if stop.is_cancelled() {
                bail!("Операция отменена");
            }
            if let Ok(Value::String(current)) = self.evaluate("location.href").await
                && current == expected
            {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("Страница не загрузилась за {} секунд", timeout.as_secs());
            }
            tokio::select! {
                biased;
                _ = stop.cancelled() => bail!("Операция отменена"),
                _ = tokio::time::sleep(Duration::from_millis(60)) => {}
            }
        }
    }

    async fn back(self: &Arc<Self>, stop: &CancellationToken) -> Result<Output> {
        let history = self
            .cdp
            .send("Page.getNavigationHistory", json!({}))
            .await?;
        let index = history["currentIndex"].as_i64().unwrap_or(0);
        let entries = history["entries"].as_array().cloned().unwrap_or_default();
        let previous = entries
            .iter()
            .take(index.max(0) as usize)
            .rev()
            .find(|entry| {
                entry["url"]
                    .as_str()
                    .is_some_and(|url| url != "about:blank" && !url.is_empty())
            });
        let Some(previous) = previous else {
            return self
                .snapshot_with_prefix("Предыдущей страницы нет.\n")
                .await;
        };
        let entry_id = previous["id"]
            .as_i64()
            .context("Нет идентификатора записи истории")?;
        let expected = previous["url"]
            .as_str()
            .context("Нет адреса записи истории")?
            .to_owned();
        self.cdp
            .send("Page.navigateToHistoryEntry", json!({"entryId": entry_id}))
            .await?;
        self.wait_for_url(&expected, stop, Duration::from_secs(25))
            .await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        self.snapshot_with_prefix("Возврат назад.\n").await
    }

    async fn eval(&self, args: &Value) -> Result<Output> {
        let expression = args["expression"]
            .as_str()
            .context("Не указан expression")?;
        ensure!(!expression.trim().is_empty(), "Не указан expression");
        let value = self.evaluate(expression).await?;
        let rendered = if value.is_null() {
            "undefined".to_owned()
        } else if let Some(text_value) = value.as_str() {
            text_value.to_owned()
        } else {
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "null".into())
        };
        Ok(text(rendered))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Server {
        addr: std::net::SocketAddr,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn serve(bind: &str, cross_url: String, index: String) -> Server {
        let second = "<!doctype html><html><head><title>Second Page</title></head><body><h1>Second domain</h1><a id=\"dl2\" href=\"/download\">Download report</a><p>Cross domain content</p></body></html>";
        let app = axum::Router::new()
            .route(
                "/",
                axum::routing::get(move || {
                    let index = index.clone();
                    async move { axum::response::Html(index) }
                }),
            )
            .route(
                "/second",
                axum::routing::get(move || {
                    let second = second.to_owned();
                    async move { axum::response::Html(second) }
                }),
            )
            .route(
                "/download",
                axum::routing::get(|| async {
                    (
                        [("content-disposition", "attachment; filename=\"report.txt\"")],
                        "downloaded",
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let _ = cross_url;
        Server { addr, task }
    }

    fn index_html(cross_url: &str) -> String {
        format!(
            r#"<!doctype html><html><head><title>Burmalda Test</title></head><body>
<h1>Burmalda Browser</h1>
<label for="name">Your name</label><input id="name" placeholder="Your name">
<button id="btn" onclick="document.getElementById('out').textContent='Clicked '+document.getElementById('name').value">Click me</button>
<p id="out">Initial</p>
<form id="search" onsubmit="event.preventDefault(); document.getElementById('out').textContent='Submitted '+document.getElementById('q').value"><input id="q" placeholder="Search query"><button type="submit">Go</button></form>
<a id="next" href="/second">Second page</a>
<a id="cross" href="{cross_url}">Cross domain</a>
<a id="dl" href="/download">Download report</a>
<div style="height:2000px"></div><p id="bottom">Bottom text</p>
</body></html>"#
        )
    }

    fn ref_for(output: &str, needle: &str) -> String {
        output
            .lines()
            .find(|line| line.starts_with('[') && line.contains(needle))
            .and_then(|line| line.strip_prefix('['))
            .and_then(|line| line.split(']').next())
            .unwrap_or_else(|| panic!("ref for {needle} not found in:\n{output}"))
            .to_owned()
    }

    #[test]
    fn urls_and_snapshots_are_safe_and_readable() {
        assert_eq!(
            normalize_url("example.com").unwrap(),
            "https://example.com/"
        );
        assert_eq!(
            normalize_url("http://127.0.0.1:8080/a?b=1").unwrap(),
            "http://127.0.0.1:8080/a?b=1"
        );
        for bad in [
            "",
            "file:///C:/secret",
            "javascript:alert(1)",
            "http://user:pass@example.com",
        ] {
            assert!(normalize_url(bad).is_err(), "{bad}");
        }
        let snap = json!({
            "url": "https://example.com/",
            "title": "Example",
            "text": "Hello\nWorld",
            "elements": [
                {"ref":"e1","role":"button","name":"Send"},
                {"ref":"e2","role":"input[email]","name":"Email","value":"a@b.c"},
                {"ref":"e3","role":"link","name":"Docs","href":"https://example.com/docs"}
            ]
        });
        let rendered = format_snapshot(&snap);
        assert!(rendered.contains("URL: https://example.com/"));
        assert!(rendered.contains("[e1] button \"Send\""));
        assert!(rendered.contains("value=\"a@b.c\""));
        assert!(rendered.contains("-> https://example.com/docs"));
        assert_eq!(safe_key("../../bad"), "bad");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "requires a local Chrome-compatible browser; exercised in arm64 CI"]
    async fn macos_cdp_lifecycle() {
        let executable = find_browser_executable().expect("no browser found");
        if let Some(path) = std::env::var_os("BURMALDA_BROWSER") {
            assert_eq!(executable, PathBuf::from(path));
        }
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("Тест CDP"));
        let browser = manager
            .open(
                "smoke",
                false,
                Access::Auto,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let version = browser.cdp.browser("Browser.getVersion", json!({})).await;
        manager.close("smoke").await;
        assert!(version.unwrap()["product"].is_string());
        assert!(browser.is_closed() && browser.child.lock().await.is_none());
        assert!(!browser.profile.exists());
        assert!(manager.get("smoke").await.is_err());
    }

    #[tokio::test]
    #[ignore]
    async fn real_browser_tools_work() {
        if find_browser_executable().is_none() {
            return;
        }
        let second_html = "<!doctype html><html><head><title>Second Page</title></head><body><h1>Second domain</h1><a id=\"dl2\" href=\"/download\">Download report</a><p>Cross domain content</p></body></html>".to_string();
        let second = serve("127.0.0.2:0", String::new(), second_html).await;
        let cross = format!("http://127.0.0.2:{}/", second.addr.port());
        let first = serve("127.0.0.1:0", cross.clone(), index_html(&cross)).await;
        let base = format!("http://127.0.0.1:{}/", first.addr.port());
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("browser"));
        let stop = CancellationToken::new();
        let session = "auto-session";
        let call = |name: &'static str, args: Value| {
            let manager = &manager;
            let stop = &stop;
            async move {
                manager
                    .execute(session, false, Access::Auto, None, name, &args, stop, true)
                    .await
                    .unwrap_or_else(|e| panic!("{name} failed: {e:#}"))
            }
        };
        let opened = call("browser_open", json!({"url": base})).await;
        assert!(!opened.error, "{}", opened.output);
        assert!(opened.output.contains("Burmalda Test"), "{}", opened.output);
        assert!(opened.output.contains("Click me"), "{}", opened.output);
        let input_ref = ref_for(&opened.output, "Your name");
        let typed = call(
            "browser_type",
            json!({"ref": input_ref, "text": "Burmalda"}),
        )
        .await;
        assert!(typed.output.contains("Burmalda"), "{}", typed.output);
        let clicked = call("browser_click", json!({"selector": "#btn"})).await;
        assert!(
            clicked.output.contains("Clicked Burmalda"),
            "{}",
            clicked.output
        );
        let search_ref = ref_for(&clicked.output, "Search query");
        let submitted = call(
            "browser_type",
            json!({"ref": search_ref, "text": "Rust", "submit": true}),
        )
        .await;
        assert!(
            submitted.output.contains("Submitted Rust"),
            "{}",
            submitted.output
        );
        let typed_key = call("browser_key", json!({"key": "!"})).await;
        assert!(typed_key.output.contains("Rust!"), "{}", typed_key.output);
        let nav = call("browser_click", json!({"selector": "#next"})).await;
        assert!(nav.output.contains("Second Page"), "{}", nav.output);
        let back = call("browser_back", json!({})).await;
        assert!(back.output.contains("Burmalda Test"), "{}", back.output);
        let scrolled = call("browser_scroll", json!({"delta": 900})).await;
        assert!(!scrolled.error, "{}", scrolled.output);
        let waited = call("browser_wait", json!({"text": "Bottom text", "ms": 3000})).await;
        assert!(
            waited.output.contains("Ожидание завершено"),
            "{}",
            waited.output
        );
        let shot = call("browser_screenshot", json!({"fullPage": true})).await;
        assert!(!shot.error, "{}", shot.output);
        assert_eq!(shot.images.len(), 1);
        assert!(
            shot.images[0]["dataUrl"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let eval = call("browser_eval", json!({"expression": "document.title"})).await;
        assert!(eval.error, "{}", eval.output);
        assert!(eval.output.contains("Полный доступ"));
        let _ = call("browser_click", json!({"selector": "#dl"})).await;
        let download_dir = dir.path().join("browser/downloads").join(session);
        let mut downloaded = false;
        for _ in 0..60 {
            if download_dir.join("report.txt").is_file() {
                downloaded = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            downloaded,
            "download file was not saved to {}",
            download_dir.display()
        );
        let mut listed = false;
        for _ in 0..30 {
            let snap = call("browser_snapshot", json!({})).await;
            if snap.output.contains("report.txt") {
                listed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(listed, "completed download was not listed");
        let closed = call("browser_close", json!({})).await;
        assert!(closed.output.contains("закрыт"), "{}", closed.output);
        let profile = dir.path().join("browser/profiles").join(session);
        assert!(
            !profile.exists(),
            "profile was not removed: {}",
            profile.display()
        );

        // Full access gets browser_eval.
        let full = manager
            .execute(
                "full-session",
                false,
                Access::Full,
                None,
                "browser_open",
                &json!({"url": base}),
                &stop,
                true,
            )
            .await
            .unwrap();
        assert!(!full.error, "{}", full.output);
        let eval = manager
            .execute(
                "full-session",
                false,
                Access::Full,
                None,
                "browser_eval",
                &json!({"expression": "document.title"}),
                &stop,
                true,
            )
            .await
            .unwrap();
        assert!(!eval.error, "{}", eval.output);
        assert_eq!(eval.output, "Burmalda Test");
        manager.close("full-session").await;

        // No-image models receive a text snapshot and a note instead of PNG.
        let plain = manager
            .execute(
                "plain-session",
                false,
                Access::Auto,
                None,
                "browser_open",
                &json!({"url": base}),
                &stop,
                false,
            )
            .await
            .unwrap();
        assert!(!plain.error, "{}", plain.output);
        let plain_shot = manager
            .execute(
                "plain-session",
                false,
                Access::Auto,
                None,
                "browser_screenshot",
                &json!({}),
                &stop,
                false,
            )
            .await
            .unwrap();
        assert!(plain_shot.images.is_empty());
        assert!(plain_shot.output.contains("не поддерживает изображения"));
        assert!(plain_shot.output.contains("Burmalda Test"));
        manager.close("plain-session").await;
    }

    #[tokio::test]
    #[ignore]
    async fn ask_mode_confirms_domains_and_downloads_only() {
        if find_browser_executable().is_none() {
            return;
        }
        let second_html = "<!doctype html><html><head><title>Second Page</title></head><body><h1>Second domain</h1><a id=\"dl2\" href=\"/download\">Download report</a><p>Cross domain content</p></body></html>".to_string();
        let second = serve("127.0.0.2:0", String::new(), second_html).await;
        let cross = format!("http://127.0.0.2:{}/", second.addr.port());
        let first = serve("127.0.0.1:0", cross.clone(), index_html(&cross)).await;
        let base = format!("http://127.0.0.1:{}/", first.addr.port());
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path().join("browser"));
        let stop = CancellationToken::new();
        let log = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let make_approver = |allow_download: bool| {
            let log = log.clone();
            Approver::custom(move |name, args| {
                log.lock().unwrap().push((name.clone(), args.clone()));
                let allow = name == "browser_domain" || allow_download;
                Box::pin(async move { allow })
            })
        };
        let approver = make_approver(false);
        let opened = manager
            .execute(
                "ask-session",
                false,
                Access::Ask,
                Some(approver.clone()),
                "browser_open",
                &json!({"url": base}),
                &stop,
                true,
            )
            .await
            .unwrap();
        assert!(!opened.error, "{}", opened.output);
        assert!(opened.output.contains("Burmalda Test"));
        let calls = log.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].0, "browser_domain");
        assert_eq!(calls[0].1["domain"], "127.0.0.1");
        // Clicking inside the approved site does not ask again.
        let clicked = manager
            .execute(
                "ask-session",
                false,
                Access::Ask,
                Some(approver.clone()),
                "browser_click",
                &json!({"selector": "#btn"}),
                &stop,
                true,
            )
            .await
            .unwrap();
        assert!(clicked.output.contains("Clicked"), "{}", clicked.output);
        assert_eq!(log.lock().unwrap().len(), 1);
        // Following a link to a new domain asks once before loading it.
        let crossed = manager
            .execute(
                "ask-session",
                false,
                Access::Ask,
                Some(approver.clone()),
                "browser_click",
                &json!({"selector": "#cross"}),
                &stop,
                true,
            )
            .await
            .unwrap();
        assert!(crossed.output.contains("Second Page"), "{}", crossed.output);
        let calls = log.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(calls[1].0, "browser_domain");
        assert_eq!(calls[1].1["domain"], "127.0.0.2");
        // A download is confirmed separately and can be denied.
        let click = manager
            .execute(
                "ask-session",
                false,
                Access::Ask,
                Some(approver.clone()),
                "browser_click",
                &json!({"selector": "#dl2"}),
                &stop,
                true,
            )
            .await
            .unwrap();
        // The denial can arrive before the click returns (and is reported there)
        // or shortly after it in a later snapshot.
        let mut denied_notice = click.output.contains("отклонено пользователем");
        for _ in 0..40 {
            let snap = manager
                .execute(
                    "ask-session",
                    false,
                    Access::Ask,
                    Some(approver.clone()),
                    "browser_snapshot",
                    &json!({}),
                    &stop,
                    true,
                )
                .await
                .unwrap();
            if snap.output.contains("отклонено пользователем") {
                denied_notice = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(denied_notice, "denied download notice was not shown");
        let calls = log.lock().unwrap().clone();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(calls[2].0, "browser_download");
        assert_eq!(calls[2].1["domain"], "127.0.0.2");
        let download_dir = dir.path().join("browser/downloads/ask-session");
        assert!(!download_dir.join("report.txt").exists());
        manager.close("ask-session").await;

        // A denied domain never navigates away from the current page.
        let deny = Approver::custom(move |name, _args| {
            let allow = name != "browser_domain";
            Box::pin(async move { allow })
        });
        let denied = manager
            .execute(
                "deny-session",
                false,
                Access::Ask,
                Some(deny),
                "browser_open",
                &json!({"url": base}),
                &stop,
                true,
            )
            .await
            .err()
            .unwrap()
            .to_string();
        assert!(denied.contains("отклонён"), "{denied}");
        manager.close("deny-session").await;
    }
}
