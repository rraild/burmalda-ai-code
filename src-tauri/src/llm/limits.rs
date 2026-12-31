use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const DAY_MINUTES: i64 = 24 * 60;
const MAX_WINDOW_MINUTES: i64 = 14 * DAY_MINUTES;

/// One usage window reported by ChatGPT.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    /// Used part of the window, 0..100 as reported by the server.
    pub used_percent: f64,
    /// Window length in minutes when known (300 = five hours, 10080 = week).
    pub window_minutes: Option<i64>,
    /// Unix seconds when the window resets.
    pub resets_at: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AccountLimits {
    /// Five-hour session limit (top half of the ring).
    pub session: Option<LimitWindow>,
    /// Weekly limit (bottom half of the ring).
    pub weekly: Option<LimitWindow>,
    pub plan: Option<String>,
    pub credits: Option<String>,
    pub updated_at: i64,
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)?
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

fn header_f64(headers: &HeaderMap, name: &str) -> Option<f64> {
    header_str(headers, name)?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn header_i64(headers: &HeaderMap, name: &str) -> Option<i64> {
    header_str(headers, name)?.parse::<i64>().ok()
}

fn header_window(headers: &HeaderMap, prefix: &str, at: i64) -> Option<LimitWindow> {
    let used_percent = header_f64(headers, &format!("x-codex-{prefix}-used-percent"))?;
    let window_minutes = header_i64(headers, &format!("x-codex-{prefix}-window-minutes"))
        .filter(|minutes| *minutes > 0);
    let resets_at = header_i64(headers, &format!("x-codex-{prefix}-reset-at"))
        .filter(|seconds| *seconds > 0)
        .or_else(|| {
            header_i64(headers, &format!("x-codex-{prefix}-reset-after-seconds"))
                .filter(|seconds| *seconds > 0)
                .map(|seconds| at.saturating_add(seconds))
        });
    // Accounts without a session window receive a zeroed secondary set; a
    // window with no data must not be drawn as an untouched limit.
    if used_percent == 0.0 && window_minutes.is_none() && resets_at.is_none() {
        return None;
    }
    Some(LimitWindow {
        used_percent,
        window_minutes,
        resets_at,
    })
}

fn header_credits(headers: &HeaderMap) -> Option<String> {
    if header_str(headers, "x-codex-credits-has-credits")
        .is_some_and(|value| value.eq_ignore_ascii_case("false"))
    {
        return None;
    }
    if header_str(headers, "x-codex-credits-unlimited")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        return Some("безлимит".into());
    }
    header_str(headers, "x-codex-credits-balance").map(str::to_owned)
}

/// Reads the quota snapshot Codex attaches to `/responses` headers.
pub fn from_headers(headers: &HeaderMap, at: i64) -> Option<AccountLimits> {
    let mut limits = AccountLimits {
        updated_at: at,
        ..Default::default()
    };
    for (prefix, position_session) in [("primary", true), ("secondary", false)] {
        if let Some(window) = header_window(headers, prefix, at) {
            place(&mut limits, window, position_session);
        }
    }
    if limits.session.is_none() && limits.weekly.is_none() {
        return None;
    }
    limits.plan = header_str(headers, "x-codex-active-limit").map(str::to_owned);
    limits.credits = header_credits(headers);
    Some(limits)
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|v: &f64| v.is_finite() && *v >= 0.0)
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn json_window(window: &Value, at: i64) -> Option<LimitWindow> {
    let used_percent = number(window.get("used_percent")?)?;
    let window_minutes = window
        .get("limit_window_seconds")
        .and_then(number)
        .filter(|seconds| *seconds > 0.0)
        .map(|seconds| (seconds / 60.0).ceil() as i64)
        .or_else(|| {
            window
                .get("window_minutes")
                .and_then(integer)
                .filter(|minutes| *minutes > 0)
        });
    let resets_at = window
        .get("reset_at")
        .and_then(integer)
        .filter(|seconds| *seconds > 0)
        .or_else(|| {
            window
                .get("reset_after_seconds")
                .and_then(integer)
                .filter(|seconds| *seconds > 0)
                .map(|seconds| at.saturating_add(seconds))
        });
    if used_percent == 0.0 && window_minutes.is_none() && resets_at.is_none() {
        return None;
    }
    Some(LimitWindow {
        used_percent,
        window_minutes,
        resets_at,
    })
}

fn credits_text(credits: &Value) -> Option<String> {
    let object = credits.as_object()?;
    if object.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some("безлимит".into());
    }
    let balance = object
        .get("balance")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|balance| !balance.is_empty());
    let has = object
        .get("has_credits")
        .and_then(Value::as_bool)
        .unwrap_or(balance.is_some());
    if !has {
        return None;
    }
    balance.map(str::to_owned)
}

/// Reads `GET /backend-api/wham/usage`, the endpoint Codex calls for the
/// account's remaining quota. Windows are placed by their real length when
/// the server reports one: some plans put the weekly window in `primary`.
pub fn from_usage(usage: &Value, at: i64) -> Option<AccountLimits> {
    let mut limits = AccountLimits {
        updated_at: at,
        ..Default::default()
    };
    let rate = usage.get("rate_limit").unwrap_or(usage);
    for (key, position_session) in [("primary_window", true), ("secondary_window", false)] {
        if let Some(window) = rate.get(key).and_then(|value| json_window(value, at)) {
            place(&mut limits, window, position_session);
        }
    }
    if limits.session.is_none() && limits.weekly.is_none() {
        // Tolerate shorter field names if the endpoint changes shape.
        for (key, position_session) in [("primary", true), ("secondary", false)] {
            if let Some(window) = rate.get(key).and_then(|value| json_window(value, at)) {
                place(&mut limits, window, position_session);
            }
        }
    }
    if limits.session.is_none() && limits.weekly.is_none() {
        return None;
    }
    limits.plan = usage
        .get("plan_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(str::to_owned);
    limits.credits = usage.get("credits").and_then(credits_text);
    Some(limits)
}

fn place(limits: &mut AccountLimits, window: LimitWindow, position_session: bool) {
    let slot = match window.window_minutes {
        Some(minutes) if minutes > 0 && minutes <= DAY_MINUTES / 2 => Some(true),
        Some(minutes) if minutes > DAY_MINUTES / 2 && minutes <= MAX_WINDOW_MINUTES => Some(false),
        // Monthly or longer windows are not part of the two-half ring.
        Some(minutes) if minutes > MAX_WINDOW_MINUTES => None,
        _ => Some(position_session),
    };
    match slot {
        Some(true) => limits.session = Some(window),
        Some(false) => limits.weekly = Some(window),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    fn headers(values: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in values {
            headers.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }

    #[test]
    fn reads_primary_session_and_secondary_weekly_headers() {
        let parsed = from_headers(
            &headers(&[
                ("x-codex-primary-used-percent", "55"),
                ("x-codex-primary-window-minutes", "300"),
                ("x-codex-primary-reset-at", "1700003600"),
                ("x-codex-secondary-used-percent", "28.5"),
                ("x-codex-secondary-window-minutes", "10080"),
                ("x-codex-secondary-reset-at", "1700600000"),
            ]),
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(parsed.updated_at, 1_700_000_000);
        let session = parsed.session.unwrap();
        assert_eq!(session.used_percent, 55.0);
        assert_eq!(session.window_minutes, Some(300));
        assert_eq!(session.resets_at, Some(1_700_003_600));
        let weekly = parsed.weekly.unwrap();
        assert_eq!(weekly.used_percent, 28.5);
        assert_eq!(weekly.window_minutes, Some(10080));
        assert_eq!(weekly.resets_at, Some(1_700_600_000));
    }

    #[test]
    fn places_weekly_primary_and_skips_zeroed_secondary() {
        let parsed = from_headers(
            &headers(&[
                ("x-codex-primary-used-percent", "40"),
                ("x-codex-primary-window-minutes", "10080"),
                ("x-codex-primary-reset-at", "1700600000"),
                ("x-codex-secondary-used-percent", "0"),
                ("x-codex-secondary-window-minutes", "0"),
                ("x-codex-secondary-reset-at", ""),
            ]),
            1_700_000_000,
        )
        .unwrap();
        assert!(parsed.session.is_none());
        let weekly = parsed.weekly.unwrap();
        assert_eq!(weekly.used_percent, 40.0);
        assert_eq!(weekly.window_minutes, Some(10080));
    }

    #[test]
    fn ignores_empty_or_invalid_headers() {
        assert!(from_headers(&HeaderMap::new(), 100).is_none());
        assert!(
            from_headers(
                &headers(&[
                    ("x-codex-primary-used-percent", "NaN"),
                    ("x-codex-secondary-used-percent", "-5"),
                    ("x-codex-secondary-window-minutes", "abc"),
                ]),
                100,
            )
            .is_none()
        );
    }

    #[test]
    fn reads_reset_after_seconds_and_credits() {
        let parsed = from_headers(
            &headers(&[
                ("x-codex-primary-used-percent", "12"),
                ("x-codex-primary-window-minutes", "300"),
                ("x-codex-primary-reset-after-seconds", "600"),
                ("x-codex-credits-has-credits", "true"),
                ("x-codex-credits-balance", "$5.00"),
            ]),
            1_000,
        )
        .unwrap();
        assert_eq!(parsed.session.unwrap().resets_at, Some(1_600));
        assert_eq!(parsed.credits.as_deref(), Some("$5.00"));
    }

    #[test]
    fn parses_wham_usage_and_classifies_by_window_length() {
        let usage: Value = serde_json::from_str(
            r#"{
                "plan_type": "pro",
                "rate_limit": {
                    "allowed": true,
                    "primary_window": {
                        "used_percent": 40,
                        "limit_window_seconds": 604800,
                        "reset_after_seconds": 172800,
                        "reset_at": 1700172800
                    },
                    "secondary_window": {
                        "used_percent": 12.5,
                        "limit_window_seconds": 18000,
                        "reset_after_seconds": 1200,
                        "reset_at": 1700001200
                    }
                },
                "credits": { "has_credits": true, "unlimited": false, "balance": "10.00" }
            }"#,
        )
        .unwrap();
        let parsed = from_usage(&usage, 1_700_000_000).unwrap();
        assert_eq!(parsed.plan.as_deref(), Some("pro"));
        assert_eq!(parsed.credits.as_deref(), Some("10.00"));
        let session = parsed.session.unwrap();
        assert_eq!(session.used_percent, 12.5);
        assert_eq!(session.window_minutes, Some(300));
        assert_eq!(session.resets_at, Some(1_700_001_200));
        let weekly = parsed.weekly.unwrap();
        assert_eq!(weekly.used_percent, 40.0);
        assert_eq!(weekly.window_minutes, Some(10080));
        assert_eq!(weekly.resets_at, Some(1_700_172_800));
    }

    #[test]
    fn wham_usage_falls_back_to_reset_after_and_skips_empty_windows() {
        let usage: Value = serde_json::from_str(
            r#"{
                "plan_type": "plus",
                "rate_limit": {
                    "primary_window": { "used_percent": 25, "limit_window_seconds": 18000 },
                    "secondary_window": { "used_percent": 0, "limit_window_seconds": 0 }
                }
            }"#,
        )
        .unwrap();
        let parsed = from_usage(&usage, 1_000).unwrap();
        assert!(parsed.weekly.is_none());
        assert_eq!(parsed.session.unwrap().used_percent, 25.0);
        assert!(from_usage(&serde_json::json!({ "rate_limit": {} }), 1_000).is_none());
        assert!(from_usage(&serde_json::json!({ "plan_type": "plus" }), 1_000).is_none());
    }

    #[test]
    fn usage_credits_respect_unlimited_and_missing_balance() {
        let usage = serde_json::json!({
            "rate_limit": { "primary_window": { "used_percent": 1, "limit_window_seconds": 18000 } },
            "credits": { "unlimited": true }
        });
        assert_eq!(
            from_usage(&usage, 1_000).unwrap().credits.as_deref(),
            Some("безлимит")
        );
        let none = serde_json::json!({
            "rate_limit": { "primary_window": { "used_percent": 1, "limit_window_seconds": 18000 } },
            "credits": { "has_credits": false, "balance": "5" }
        });
        assert_eq!(from_usage(&none, 1_000).unwrap().credits, None);
    }

    #[test]
    fn serializes_in_camel_case_for_the_ui() {
        let limits = AccountLimits {
            session: Some(LimitWindow {
                used_percent: 10.0,
                window_minutes: Some(300),
                resets_at: Some(1_700_000_000),
            }),
            weekly: None,
            plan: Some("plus".into()),
            credits: None,
            updated_at: 1_700_000_000,
        };
        let json = serde_json::to_string(&limits).unwrap();
        assert!(json.contains("\"usedPercent\":10.0"));
        assert!(json.contains("\"windowMinutes\":300"));
        assert!(json.contains("\"resetsAt\":1700000000"));
        assert!(json.contains("\"updatedAt\":1700000000"));
        let back: AccountLimits = serde_json::from_str(&json).unwrap();
        assert_eq!(back, limits);
    }
}
