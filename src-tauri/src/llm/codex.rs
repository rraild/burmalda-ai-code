use super::{
    limits::{self, AccountLimits},
    sse,
    types::{Failure, Step},
};
use crate::auth::{oauth::ORIGIN, tokens::Credentials};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder, header::HeaderValue};
use serde_json::Value;
use std::time::Duration;
use tokio::time::sleep;

const ENDPOINT: &str = "https://chatgpt.com/backend-api/codex/responses";
const USAGE_ENDPOINT: &str = "https://chatgpt.com/backend-api/wham/usage";
const ROUTING: &str = "x-codex-turn-state";

pub fn user_agent() -> String {
    #[cfg(windows)]
    let system = {
        let v = windows_version::OsVersion::current();
        format!("Windows {}.{}.{}", v.major, v.minor, v.build)
    };
    #[cfg(not(windows))]
    let system = std::env::consts::OS;
    let version = env!("CARGO_PKG_VERSION");
    let arch = std::env::consts::ARCH;
    format!("{ORIGIN}/{version} ({system}; {arch}) Burmalda-AI-Code/{version}")
}

// Routing state belongs to one turn and one signed-in identity, never the DB.
#[derive(Default)]
pub struct TurnState {
    routing: Option<(String, String, HeaderValue)>,
    // Quota headers seen on the latest response, handed to the pool after send.
    observed: Option<AccountLimits>,
}

impl TurnState {
    fn capture(&mut self, c: &Credentials, value: &HeaderValue) {
        // Codex uses a OnceLock: the first token is sticky for the turn.
        if self.routing.is_none() && value.to_str().is_ok() {
            let mut value = value.clone();
            value.set_sensitive(true);
            self.routing = Some((c.account.clone(), c.email.clone(), value));
        }
    }

    pub fn take_limits(&mut self) -> Option<AccountLimits> {
        self.observed.take()
    }

    fn request(
        &mut self,
        client: &Client,
        c: &Credentials,
        session: &str,
        body: &Value,
    ) -> RequestBuilder {
        let mut request = client
            .post(ENDPOINT)
            .bearer_auth(&c.access)
            .header("chatgpt-account-id", &c.account)
            .header("originator", ORIGIN)
            .header("session-id", session)
            .header("thread-id", session)
            .header("x-client-request-id", session)
            .header("x-codex-exclude", "tools,usage.attribution")
            .header(
                "x-codex-exclude-stream-fields",
                "delta.sequence_number,reasoning.added.encrypted_content",
            )
            .header("Accept", "text/event-stream");
        if let Some((account, email, value)) = &self.routing {
            if account == &c.account && email == &c.email {
                request = request.header(ROUTING, value.clone());
            } else {
                self.routing = None;
            }
        }
        request.json(body)
    }
}

pub async fn stream(
    client: &Client,
    c: &Credentials,
    session: &str,
    body: &Value,
    step: &mut Step,
    turn: &mut TurnState,
    mut emit: impl FnMut(&str, &str),
) -> Result<(), Failure> {
    let mut attempt = 0;
    loop {
        let response = turn.request(client, c, session, body).send().await;
        let r = match response {
            Ok(r) => r,
            Err(_) if attempt < 2 => {
                attempt += 1;
                sleep(Duration::from_millis(400 * attempt)).await;
                continue;
            }
            Err(_) => return Err(Failure::Network),
        };
        if let Some(snapshot) = limits::from_headers(r.headers(), crate::db::now()) {
            turn.observed = Some(snapshot);
        }
        if !r.status().is_success() {
            let status = r.status().as_u16();
            let retry = [
                "retry-after",
                "resets-in-seconds",
                "x-ratelimit-reset-seconds",
                "x-codex-primary-reset-after-seconds",
                "x-codex-secondary-reset-after-seconds",
            ]
            .iter()
            .find_map(|k| r.headers().get(*k)?.to_str().ok()?.parse().ok());
            return Err(sse::failure(
                status,
                &r.json::<Value>().await.unwrap_or_default(),
                retry,
            ));
        }
        if let Some(value) = r.headers().get(ROUTING) {
            turn.capture(c, value);
        }
        match read_stream(r, step, &mut emit).await {
            Err(Failure::Network) if attempt < 2 => {
                attempt += 1;
                sleep(Duration::from_millis(400 * attempt)).await;
            }
            result => return result,
        }
    }
}

/// Fetches the account quota from the endpoint Codex uses. Tokens never leave
/// the request and are not logged or stored with the snapshot.
pub async fn usage(client: &Client, c: &Credentials) -> Result<AccountLimits, Failure> {
    let response = client
        .get(USAGE_ENDPOINT)
        .bearer_auth(&c.access)
        .header("chatgpt-account-id", &c.account)
        .header("originator", ORIGIN)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| Failure::Network)?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        if status == 401 {
            return Err(Failure::Unauthorized);
        }
        return Err(Failure::Other(format!(
            "Не удалось получить лимиты ChatGPT (HTTP {status})"
        )));
    }
    let value = response
        .json::<Value>()
        .await
        .map_err(|_| Failure::Network)?;
    limits::from_usage(&value, crate::db::now())
        .ok_or_else(|| Failure::Other("ChatGPT не вернул данные о лимитах аккаунта".into()))
}

async fn read_stream(
    r: reqwest::Response,
    step: &mut Step,
    emit: &mut impl FnMut(&str, &str),
) -> Result<(), Failure> {
    let mut events = r.bytes_stream().eventsource();
    let interrupted =
        || Failure::Other("Ответ прерван. Проверьте соединение и повторите запрос.".into());
    let mut started = false;
    while let Some(event) = events.next().await {
        let e = event.map_err(|_| {
            if started {
                interrupted()
            } else {
                Failure::Network
            }
        })?;
        if e.data == "[DONE]" {
            break;
        }
        let v = serde_json::from_str(&e.data).map_err(|_| interrupted())?;
        match sse::apply(step, v, emit) {
            Ok(true) => return Ok(()),
            Ok(false) => started = true,
            Err(e) if started => return Err(Failure::Other(e.description())),
            Err(e) => return Err(e),
        }
    }
    Err(if started {
        interrupted()
    } else {
        Failure::Network
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types;
    #[test]
    fn sse_request_scopes_routing_to_the_original_account() {
        let client = Client::new();
        let mut c = Credentials {
            email: "a".into(),
            account: "org".into(),
            access: "example".into(),
            refresh: String::new(),
            plan: String::new(),
            expires: 0,
        };
        let mut turn = TurnState::default();
        turn.capture(&c, &HeaderValue::from_static("route"));
        turn.capture(&c, &HeaderValue::from_static("later"));
        let body = types::request(
            "s",
            types::MODELS[0],
            "high",
            &[
                types::message("developer", "prompt"),
                types::message("user", "hi"),
            ],
            &crate::tools::schemas(),
        );
        let req = turn.request(&client, &c, "s", &body).build().unwrap();
        assert_eq!(req.url().as_str(), ENDPOINT);
        let h = req.headers();
        assert_eq!(h["accept"], "text/event-stream");
        assert_eq!(h["originator"], ORIGIN);
        assert_eq!(h["thread-id"], "s");
        assert_eq!(h["x-client-request-id"], "s");
        assert_eq!(h["chatgpt-account-id"], "org");
        assert_eq!(h["session-id"], "s");
        assert_eq!(h[ROUTING], "route");
        assert!(h[ROUTING].is_sensitive());
        assert_eq!(h["x-codex-exclude"], "tools,usage.attribution");
        assert_eq!(
            h["x-codex-exclude-stream-fields"],
            "delta.sequence_number,reasoning.added.encrypted_content"
        );
        assert!(!h.contains_key("OpenAI-Beta"));
        assert_eq!(body["input"][0]["role"], "developer");
        assert_eq!(body["tools"].as_array().unwrap().len(), 25);
        assert_eq!(body["reasoning"]["effort"], "high");
        let chat = types::request("s", "gpt-5.5", "low", &[], &[]);
        assert!(chat["tools"].as_array().unwrap().is_empty());
        assert_eq!(body["include"][0], "reasoning.encrypted_content");
        c.email = "b".into();
        assert!(
            !turn
                .request(&client, &c, "s", &body)
                .build()
                .unwrap()
                .headers()
                .contains_key(ROUTING)
        );
        assert!(turn.routing.is_none());
    }

    #[tokio::test]
    async fn never_retry_or_rotate_after_stream_started() {
        let limit = "data: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\"}\n\n";
        let delta = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"часть\"}\n\n";
        let response = |s: String| reqwest::Response::from(axum::http::Response::new(s));
        let mut step = Step::default();
        let mut emit = |_: &str, _: &str| {};
        assert_eq!(
            read_stream(response(String::new()), &mut step, &mut emit).await,
            Err(Failure::Network)
        );
        assert_eq!(
            read_stream(response(limit.into()), &mut step, &mut emit).await,
            Err(Failure::Limit(900))
        );
        assert!(matches!(
            read_stream(response(format!("{delta}{limit}")), &mut step, &mut emit).await,
            Err(Failure::Other(_))
        ));
        assert_eq!(step.text, "часть");
    }
}
