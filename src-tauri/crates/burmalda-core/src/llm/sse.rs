use super::types::{Failure, Step};
use crate::db::now;
use serde_json::Value;

pub fn failure(status: u16, body: &Value, retry: Option<i64>) -> Failure {
    let error = body.get("error").unwrap_or(body);
    let code = error["code"]
        .as_str()
        .or_else(|| error["type"].as_str())
        .unwrap_or("");
    if status == 401 {
        return Failure::Unauthorized;
    }
    if matches!(status, 0 | 429) && matches!(code, "usage_limit_reached" | "rate_limit_exceeded") {
        let delay = error["resets_in_seconds"]
            .as_i64()
            .or_else(|| error["resets_at"].as_i64().map(|s| s.saturating_sub(now())))
            .or(retry)
            .unwrap_or(900);
        return Failure::Limit(delay.max(1));
    }
    let info = match code {
        "invalid_value" if error["param"] == "reasoning.effort" => {
            "Модель отклонила уровень рассуждений. Выберите более низкий уровень."
        }
        "context_length_exceeded" | "context_window_exceeded" => {
            "История превысила контекст модели. Начните новый чат."
        }
        "model_not_found" | "unsupported_model" | "model_not_supported" => {
            "Модель недоступна. Выберите другую модель."
        }
        _ if status == 403 => "Доступ запрещён. Проверьте тариф и разрешения аккаунта.",
        _ if status == 429 => "Слишком много запросов. Повторите позже.",
        _ => "Не удалось получить ответ ChatGPT.",
    };
    let mut msg = info.to_string();
    if status > 0 {
        msg.push_str(&format!(" HTTP {status}"))
    }
    if !code.is_empty()
        && code.len() <= 48
        && code.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    {
        msg.push_str(&format!(" ({code})"))
    }
    Failure::Other(msg)
}

pub fn apply(
    step: &mut Step,
    v: Value,
    emit: &mut impl FnMut(&str, &str),
) -> Result<bool, Failure> {
    let delta = v["delta"].as_str().unwrap_or_default();
    match v["type"].as_str().unwrap_or_default() {
        "response.output_text.delta" => {
            step.text.push_str(delta);
            emit("text_delta", delta)
        }
        "response.reasoning_summary_text.delta" => {
            step.reasoning.push_str(delta);
            emit("reasoning_delta", delta)
        }
        "response.output_item.done" if v["item"].is_object() => step.output.push(v["item"].clone()),
        "response.completed" => {
            let response = &v["response"];
            step.usage = response["usage"].clone();
            if let Some(items) = response["output"].as_array().filter(|a| !a.is_empty()) {
                step.output.clone_from(items)
            }
            if step.text.is_empty() {
                for item in &step.output {
                    for content in item["content"].as_array().into_iter().flatten() {
                        if let Some(text) = content["text"]
                            .as_str()
                            .or_else(|| content["refusal"].as_str())
                        {
                            step.text.push_str(text);
                            emit("text_delta", text)
                        }
                    }
                }
            }
            return Ok(true);
        }
        "response.failed" => return Err(failure(0, &v["response"], None)),
        "error" => return Err(failure(0, &v, None)),
        "response.incomplete" => {
            return Err(Failure::Other("Модель вернула неполный ответ".into()));
        }
        _ => (),
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn retains_raw_items_and_usage() {
        let mut s = Step::default();
        let raw = json!({"type":"reasoning","encrypted_content":"opaque"});
        for e in [
            json!({"type":"response.output_text.delta","delta":"привет"}),
            json!({"type":"response.output_item.done","item":raw}),
            json!({"type":"response.completed","response":{"usage":{"total_tokens":5},"output":[raw]}}),
        ] {
            apply(&mut s, e, &mut |_, _| {}).unwrap();
        }
        assert_eq!(s.text, "привет");
        assert_eq!(s.output, vec![raw]);
        assert_eq!(s.usage["total_tokens"], 5);
    }
    #[test]
    fn invalid_effort_explains_the_setting_without_echoing_server_text() {
        let v = json!({"error":{"code":"invalid_value","param":"reasoning.effort","message":"private"}});
        let msg = failure(400, &v, None).description();
        assert!(msg.contains("уровень рассуждений"));
        assert!(!msg.contains("private"));
    }

    #[test]
    fn only_identified_limits_are_switched() {
        let v = json!({"error":{"type":"usage_limit_reached","resets_in_seconds":75}});
        assert_eq!(failure(429, &v, None), Failure::Limit(75));
        assert!(matches!(failure(400, &v, None), Failure::Other(_)));
        assert!(matches!(
            failure(429, &Value::Null, None),
            Failure::Other(_)
        ));
    }
}
