use super::types::{MODELS, name};
use serde::Serialize;
use serde_json::Value;

const LEVELS: &[&str] = &[
    "none",
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "ultra",
    "persistent",
];

// Context size assumed when the catalog does not advertise one. It is
// deliberately conservative so auto-compaction happens before a hard limit.
pub const DEFAULT_CONTEXT_WINDOW: usize = 128_000;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub levels: Vec<&'static str>,
    // Text-only models get a text snapshot instead of a PNG from browser_screenshot.
    pub supports_images: bool,
    // Input token limit used for auto-compaction and the context meter.
    pub context_window: usize,
}

fn context_window(item: &Value) -> Option<usize> {
    [
        "context_window",
        "contextWindow",
        "max_context_window",
        "maxContextWindow",
        "context_length",
    ]
    .iter()
    .find_map(|key| item.get(*key)?.as_u64())
    .map(|n| n as usize)
    .filter(|n| (8_000..=10_000_000).contains(n))
}

pub async fn fetch(state: &crate::Backend) -> Option<Vec<Model>> {
    let account = state
        .db
        .accounts()
        .ok()?
        .into_iter()
        .find(|a| a.enabled && a.status == "ok")?;
    let grant = state.db.active_grant(&account.id).ok()?;
    let c = grant.credentials;
    let response = state
        .client
        .get("https://chatgpt.com/backend-api/codex/models")
        .query(&[("client_version", env!("CARGO_PKG_VERSION"))])
        .bearer_auth(c.access)
        .header("chatgpt-account-id", c.account)
        .header("originator", crate::auth::oauth::ORIGIN)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let found = parse(&response.json().await.ok()?);
    (!found.is_empty()
        && state
            .db
            .accounts()
            .ok()?
            .iter()
            .find(|a| a.enabled && a.status == "ok")?
            .id
            == account.id)
        .then_some(found)
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

pub fn valid_effort(level: &str) -> bool {
    level == "infinity" || LEVELS.contains(&level)
}

impl Model {
    pub fn fallback(id: &str) -> Self {
        let end = match id {
            // Higher levels require explicit support from the remote catalog.
            "gpt-5.5" => 6,
            _ if MODELS.contains(&id) => 7,
            _ => 6,
        };
        Self {
            id: id.to_owned(),
            name: name(id),
            levels: LEVELS[2..end].to_vec(),
            supports_images: true,
            context_window: DEFAULT_CONTEXT_WINDOW,
        }
    }

    pub fn effort(&self, choice: &str) -> &'static str {
        if choice == "infinity" {
            return self.levels.last().copied().unwrap_or("medium");
        }
        let rank = |s: &str| LEVELS.iter().position(|l| *l == s).unwrap_or(3);
        self.levels
            .iter()
            .copied()
            .min_by_key(|l| rank(l).abs_diff(rank(choice)))
            .unwrap_or("medium")
    }
}

pub fn fallback() -> Vec<Model> {
    MODELS.iter().map(|id| Model::fallback(id)).collect()
}

pub fn parse(body: &Value) -> Vec<Model> {
    let mut models = Vec::<Model>::new();
    for item in body["models"].as_array().into_iter().flatten() {
        let Some(id) = item["slug"].as_str().filter(|id| valid_id(id)) else {
            continue;
        };
        if item["visibility"] != "list" || models.iter().any(|m| m.id == id) {
            continue;
        }
        let mut model = Model::fallback(id);
        if !MODELS.contains(&id)
            && let Some(display) = item["display_name"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 100 && !s.contains(char::is_control))
        {
            model.name = display.into();
        }
        if let Some(levels) = item["supported_reasoning_levels"].as_array() {
            let known = LEVELS
                .iter()
                .copied()
                .filter(|v| levels.iter().any(|l| l["effort"] == *v))
                .collect::<Vec<_>>();
            if known.is_empty() {
                continue;
            }
            model.levels = known;
        }
        // Respect advertised modalities; keep images on unless the catalog
        // explicitly says the model is text-only.
        let text_only = item["input_modalities"]
            .as_array()
            .is_some_and(|m| !m.iter().any(|v| v == "image"))
            || item["supports_images"] == false
            || item["supportsImages"] == false
            || item["supports_vision"] == false;
        if text_only {
            model.supports_images = false;
        }
        if let Some(window) = context_window(item) {
            model.context_window = window;
        }
        models.push(model);
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn visible_models_and_per_model_maximum() {
        let models = parse(&json!({"models":[
            {"slug":"private","visibility":"hide"},
            {"slug":"gpt-6.3-astra","visibility":"list","supported_reasoning_levels":[{"effort":"high"},{"effort":"low"}]},
            {"slug":"bad\nname","visibility":"list"},
            {"slug":"gpt-text","visibility":"list","input_modalities":["text"],"supported_reasoning_levels":[{"effort":"medium"}]},
            {"slug":"gpt-vision","visibility":"list","input_modalities":["text","image"],"supported_reasoning_levels":[{"effort":"medium"}],"context_window":272000},
            {"slug":"gpt-tiny","visibility":"list","supported_reasoning_levels":[{"effort":"medium"}],"context_window":100},
        ]}));
        assert_eq!(models.len(), 4);
        assert_eq!(models[0].name, "GPT-6.3 Astra");
        assert!(models[0].supports_images);
        assert_eq!(models[0].context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(models[0].effort("infinity"), "high");
        assert_eq!(models[0].effort("xhigh"), "high");
        assert_eq!(models[1].id, "gpt-text");
        assert!(!models[1].supports_images);
        assert_eq!(models[2].id, "gpt-vision");
        assert!(models[2].supports_images);
        assert_eq!(models[2].context_window, 272_000);
        // Out-of-range windows are ignored and the safe default stays.
        assert_eq!(models[3].context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(fallback().len(), 12);
        for model in fallback() {
            for choice in ["infinity", "persistent", "ultra"] {
                assert!(matches!(model.effort(choice), "max" | "xhigh"));
            }
        }
        assert_eq!(Model::fallback("gpt-6.3-astra").effort("infinity"), "max");
        assert_eq!(Model::fallback("gpt-5.5").effort("infinity"), "xhigh");
    }
}
