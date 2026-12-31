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

#[derive(Clone, Debug, Serialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub levels: Vec<&'static str>,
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
            "gpt-6.3-astra" => 9,
            "gpt-6-luna" | "gpt-5.6-luna" => 7,
            "gpt-5.5" => 6,
            _ if MODELS.contains(&id) => 8,
            _ => 6,
        };
        Self {
            id: id.to_owned(),
            name: name(id),
            levels: LEVELS[2..end].to_vec(),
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
            {"slug":"bad\nname","visibility":"list"}
        ]}));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "GPT-6.3 Astra");
        assert_eq!(models[0].effort("infinity"), "high");
        assert_eq!(models[0].effort("xhigh"), "high");
        assert_eq!(fallback().len(), 12);
        assert_eq!(fallback()[0].effort("infinity"), "persistent");
        assert_eq!(Model::fallback("gpt-5.5").effort("infinity"), "xhigh");
    }
}
