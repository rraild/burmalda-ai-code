use super::tokens::{Credentials, Grant};
use crate::LinkOpener;
use crate::error::{Error, Result, err};
use axum::{Router, extract::Query, http::StatusCode, response::Html, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rand::{RngCore, rngs::OsRng};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_util::sync::CancellationToken;

const CLIENT: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const TOKEN: &str = "https://auth.openai.com/oauth/token";
pub const ORIGIN: &str = "codex_cli_rs";

#[derive(Deserialize)]
struct Callback {
    code: Option<String>,
    state: Option<String>,
}

fn random<const N: usize>() -> String {
    let mut bytes = [0; N];
    OsRng.fill_bytes(&mut bytes);
    B64.encode(bytes)
}

fn authorize_url(state: &str, verifier: &str, redirect: &str) -> String {
    let mut url = Url::parse("https://auth.openai.com/oauth/authorize").unwrap();
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", CLIENT),
        ("redirect_uri", redirect),
        (
            "scope",
            "openid profile email offline_access api.connectors.read api.connectors.invoke",
        ),
        ("code_challenge", &B64.encode(Sha256::digest(verifier))),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        ("originator", ORIGIN),
    ]);
    url.into()
}

async fn exchange(
    builder: reqwest::RequestBuilder,
    prev: Option<&Credentials>,
) -> Result<Credentials> {
    let response = builder
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| err("Нет соединения с сервером входа OpenAI"))?;
    if !response.status().is_success() {
        return Err(err(format!(
            "OpenAI отклонил вход (HTTP {})",
            response.status().as_u16()
        )));
    }
    response
        .json::<Grant>()
        .await
        .map_err(|_| err("Неожиданный ответ сервера входа"))?
        .credentials(prev)
}

pub async fn refresh(client: &Client, c: &Credentials, unauthorized: bool) -> Result<Credentials> {
    exchange(
        client.post(TOKEN).json(
            &json!({"grant_type":"refresh_token", "refresh_token": c.refresh, "client_id": CLIENT,
        "refresh_reason": if unauthorized {"unauthorized_recovery"} else {"proactive_expiry"}}),
        ),
        Some(c),
    )
    .await
}

async fn bind_callback(primary: u16, fallback: u16) -> Result<(TcpListener, String)> {
    use std::{io::ErrorKind, net::Ipv4Addr};
    // Do not cancel a login opened by a different application on the primary port.
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, primary)).await {
        Ok(listener) => listener,
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            TcpListener::bind((Ipv4Addr::LOCALHOST, fallback)).await.map_err(|_| {
                err(format!("Для входа нужен свободный порт {primary} или {fallback}. Завершите другой вход и повторите попытку."))
            })?
        }
        Err(_) => return Err(err("Не удалось открыть локальный порт для входа в ChatGPT")),
    };
    let redirect = format!("http://{}/auth/callback", listener.local_addr()?);
    Ok((listener, redirect))
}

fn callback_router(state: String, tx: mpsc::Sender<Option<String>>) -> Router {
    Router::new().route("/auth/callback",get(move |Query(query): Query<Callback>| async move {
        if query.state.as_deref() != Some(state.as_str()) {
            return (StatusCode::BAD_REQUEST, Html("<meta charset=utf-8>Неверный параметр state. Вернитесь в Burmalda AI Code."));
        }
        let _ = tx.try_send(query.code);
        (StatusCode::OK, Html("<!doctype html><meta charset=utf-8><meta name=referrer content=no-referrer><title>Burmalda AI Code</title><h2>Можно закрыть вкладку</h2>Вернитесь в Burmalda AI Code."))
    }))
}

// The URL and PKCE state stay private to the login flow.
#[derive(Clone, Default)]
pub struct Pending {
    pub cancel: CancellationToken,
    url: std::sync::Arc<tokio::sync::Mutex<Option<String>>>,
}
impl Pending {
    async fn active_url(&self) -> Result<String> {
        self.url
            .lock()
            .await
            .as_ref()
            .filter(|_| !self.cancel.is_cancelled())
            .cloned()
            .ok_or_else(|| err("Окно входа уже закрыто или ещё не готово"))
    }
    pub async fn open(&self, opener: &dyn LinkOpener) -> Result<()> {
        opener.open_url(&self.active_url().await?)
    }
    pub async fn copy(&self) -> Result<()> {
        let url = self.active_url().await?;
        tokio::select! {
            _ = self.cancel.cancelled() => Err(Error::Cancelled),
            result = super::clipboard::copy(&url) => result,
        }
    }
}
pub async fn login(
    opener: &dyn LinkOpener,
    events: &dyn crate::EventSink,
    client: &Client,
    pending: &Pending,
) -> Result<Credentials> {
    let cancel = &pending.cancel;
    let (listener, redirect) = bind_callback(1455, 1457).await?;
    let verifier = random::<64>();
    let state = random::<32>();
    let url = authorize_url(&state, &verifier, &redirect);
    let (tx, mut rx) = mpsc::channel(1);
    let router = callback_router(state, tx);
    *pending.url.lock().await = Some(url);
    // Keep the callback alive for manual login even if the browser failed.
    let opened = pending.open(opener).await.is_ok();
    events.emit("oauth-ready", json!(opened));
    let stop = CancellationToken::new();
    let server =
        axum::serve(listener, router).with_graceful_shutdown(stop.clone().cancelled_owned());
    let task = tokio::spawn(async move {
        let _ = server.await;
    });
    let outcome = tokio::select! {
        _ = cancel.cancelled() => Err(Error::Cancelled),
        answer = timeout(Duration::from_secs(300),rx.recv()) => match answer {
            Ok(Some(Some(code))) if !code.is_empty() => Ok(code),
            Ok(_) => Err(err("Вход в ChatGPT отклонён")),
            Err(_) => Err(err("Пять минут истекли. Запустите вход заново.")),
        }
    };
    pending.url.lock().await.take();
    stop.cancel();
    let abort = task.abort_handle();
    if timeout(Duration::from_secs(1), task).await.is_err() {
        abort.abort();
    }
    let code = outcome?;
    let req = client.post(TOKEN).form(&[
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", CLIENT),
        ("code_verifier", &verifier),
    ]);
    tokio::select! { _ = cancel.cancelled() => Err(Error::Cancelled), result = exchange(req,None) => result }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_the_live_authorization_url_can_be_reused() {
        struct Browser;
        impl LinkOpener for Browser {
            fn open_url(&self, url: &str) -> Result<()> {
                assert_eq!(url, "https://example.invalid/?a=1&b=2");
                Ok(())
            }
        }
        let login = Pending::default();
        assert!(login.copy().await.is_err());
        *login.url.lock().await = Some("https://example.invalid/?a=1&b=2".into());
        login.open(&Browser).await.unwrap();
        assert_eq!(
            login.active_url().await.unwrap(),
            "https://example.invalid/?a=1&b=2"
        );
        login.cancel.cancel();
        assert!(login.copy().await.is_err());
        assert!(login.open(&Browser).await.is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_login_clipboard_roundtrip() {
        // Never overwrite a developer's clipboard, even with --include-ignored.
        if std::env::var("BURMALDA_CLIPBOARD_TEST_RUNNER").as_deref() != Ok("github-hosted") {
            return;
        }
        let url = "https://example.invalid/login?redirect_uri=http%3A%2F%2F127.0.0.1&state=test&scope=a+b";
        let login = Pending::default();
        *login.url.lock().await = Some(url.into());
        login.copy().await.unwrap();
        let check = tokio::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "if ((Get-Clipboard -Raw) -cne $env:EXPECTED_TEST_URL) { exit 1 }",
            ])
            .env("EXPECTED_TEST_URL", url)
            .status()
            .await
            .unwrap();
        assert!(check.success());
    }

    #[test]
    fn pkce_matches_rfc7636() {
        let url = authorize_url(
            "state",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
            "http://127.0.0.1:1455/auth/callback",
        );
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!url.contains("dBjft"));
    }

    #[tokio::test]
    async fn callback_uses_bound_port_and_rejects_wrong_state() {
        let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = busy.local_addr().unwrap().port();
        let (listener, redirect) = bind_callback(port, 0).await.unwrap();
        assert_ne!(listener.local_addr().unwrap().port(), port);
        let auth = Url::parse(&authorize_url("valid", "verifier", &redirect)).unwrap();
        assert!(
            auth.query_pairs()
                .any(|(k, v)| k == "redirect_uri" && v == redirect)
        );
        let (tx, mut rx) = mpsc::channel(1);
        let server = tokio::spawn(async move {
            axum::serve(listener, callback_router("valid".into(), tx))
                .await
                .unwrap()
        });
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let request = |state| {
            client
                .get(&redirect)
                .query(&[("state", state), ("code", "test")])
                .send()
        };
        assert_eq!(
            request("wrong").await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(request("valid").await.unwrap().status(), StatusCode::OK);
        assert_eq!(rx.try_recv().unwrap().as_deref(), Some("test"));
        server.abort();
    }
}
