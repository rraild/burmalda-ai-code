use super::{clip, content_text};
use crate::llm::types;
use serde_json::Value;

const HEADER: &str = "\n\n<!-- burmalda:requests:v1 -->\n## Запросы пользователя (дословно)\n\n";
const BETWEEN: &str = "\n\n---\n\n";
const OMITTED: &str = "[Ранние запросы усечены]\n";
// About 8k tokens at the same density as estimate_text. The last request
// may exceed this soft budget; the hard limit is the remaining model window.
const QUOTE_CHARS: usize = 24_000;

// This item is outside the message boundaries. Never put it through the
// per-message transcript clipper. Legacy summaries have no quote section.
pub fn previous(input: &[Value], start: usize) -> (&str, &str) {
    let raw = input[1..start]
        .first()
        .and_then(types::summary_text)
        .unwrap_or_default();
    raw.split_once(HEADER).unwrap_or((raw, ""))
}

// Children have a single prompt and no database history. Subsequent splits
// inside that same turn carry its original quote forward without a model call.
pub fn child_requests(prefix: &[Value], prior: &str) -> Vec<String> {
    let mut quotes = Vec::new();
    if !prior.is_empty() {
        quotes.push(prior.to_owned());
    }
    quotes.extend(
        prefix
            .iter()
            .filter(|item| item["role"] == "user")
            .map(|item| content_text(&item["content"])),
    );
    quotes
}

fn excerpt(text: &str, budget: usize) -> String {
    if text.chars().count() <= budget {
        return text.to_owned();
    }
    // Search only between the retained edges, so numbered requirements
    // near the beginning or end aren't duplicated in the middle.
    let edge = budget / 2;
    let start = text.char_indices().nth(edge).unwrap().0;
    let end = text.char_indices().rev().nth(edge).unwrap().0;
    let mut points = String::new();
    let mut room = budget / 2;
    for line in text[start..end].split_inclusive('\n').skip(1) {
        if room < 24 {
            break;
        }
        let Some(line) = line.strip_suffix('\n') else {
            break;
        };
        let s = line.trim_start();
        if s.starts_with(['-', '*', '@', '['])
            || s.starts_with(char::is_numeric)
            || s.contains('@')
            || s.contains("не ")
            || s.contains("Не ")
            || s.to_lowercase().contains("обязател")
        {
            let point = clip(line, room.min(300) - 1);
            room -= point.chars().count() + 1;
            points.push('\n');
            points.push_str(&point);
        }
    }
    let mut out = clip(text, budget - points.chars().count());
    if !points.is_empty() {
        out = out.replacen("… сокращено …", &format!("… сокращено …{points}"), 1);
    }
    out
}

pub fn block(requests: &[String], available: usize, protect_latest: bool) -> String {
    let Some((latest, older)) = requests.split_last() else {
        return String::new();
    };
    let budget = available.min(QUOTE_CHARS);
    let size = latest.chars().count();
    // A giant active request is exempt from the soft cap. Don't let it
    // evict even a short initial specification when the window has space.
    let (mut left, older) = if protect_latest || size <= budget {
        (
            budget
                .saturating_sub(size)
                .max(budget / 4)
                .min(available.saturating_sub(size)),
            older,
        )
    } else {
        (budget, requests)
    };
    let mut first_full = older.len();
    let sep = BETWEEN.chars().count();
    // If everything fits, preserve every byte. Otherwise reserve a share for
    // excerpts rather than dropping an entire old specification at once.
    let lengths: Vec<_> = older.iter().map(|s| s.chars().count() + sep).collect();
    let reserve = if lengths.iter().sum::<usize>() > left {
        left / 4
    } else {
        0
    };
    for size in lengths.into_iter().rev() {
        if size + reserve > left {
            break;
        }
        first_full -= 1;
        left -= size;
    }
    let mut out = String::from(HEADER);
    if first_full > 0 {
        out.push_str(OMITTED);
        let room = left.saturating_sub(OMITTED.chars().count());
        let count = first_full.min(room / (96 + sep));
        if let Some(share) = room.checked_div(count) {
            let per = share - sep;
            // Keep the initial specification as well as the latest amendments.
            let selected = older[..1]
                .iter()
                .chain(&older[first_full - count + 1..first_full]);
            for text in selected {
                out.push_str(&excerpt(text, per));
                out.push_str(BETWEEN);
            }
        }
    }
    out.push_str(&requests[first_full..].join(BETWEEN));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_latest_and_old_points_even_if_the_model_ignores_them() {
        let spec = format!(
            "Задача\n{}\n2. Не менять @src/a.rs\n{}\nконец",
            "x".repeat(30_000),
            "y".repeat(30_000)
        );
        let recent = "\n  оставить пробелы\r\nи переносы\n";
        let quotes = block(&[spec, recent.into(), "дальше".into()], QUOTE_CHARS, true);
        for s in [
            "## Запросы пользователя (дословно)",
            "усечены",
            "2. Не менять @src/a.rs",
            "конец",
            recent,
            "дальше",
        ] {
            assert!(quotes.contains(s), "{s}");
        }
        assert!(quotes.chars().count() <= QUOTE_CHARS + HEADER.chars().count());
        let huge = "я".repeat(QUOTE_CHARS + 500);
        assert!(block(std::slice::from_ref(&huge), QUOTE_CHARS, true).ends_with(&huge));
    }

    #[test]
    fn exact_soft_limit_does_not_displace_the_spec_after_a_followup() {
        let users = ["1. Без новых зависимостей".into(), "я".repeat(QUOTE_CHARS)];
        let quotes = block(&users, 60_000, false);
        assert!(quotes.contains(&users[0]) && quotes.ends_with(&users[1]));
        let long = format!(
            "ТЗ\n1. API\n{}\nОбязателен режим XYZ\n{}\n2. БД",
            "а".repeat(13_000),
            "б".repeat(13_000)
        );
        let clipped = excerpt(&long, 1_000);
        for key in ["1. API", "Обязателен режим XYZ", "2. БД"] {
            assert_eq!(clipped.matches(key).count(), 1);
        }
    }

    #[test]
    fn child_carries_the_original_prompt_across_steps_without_duplication() {
        let text = format!("Проверить{HEADER}буквально");
        let quotes = child_requests(&[types::message("user", &text)], "");
        let body = format!("план{}", block(&quotes, 1_000, true));
        let input = [Value::Null, types::summary_message(&body)];
        let (plan, prior) = previous(&input, 2);
        assert_eq!(plan, "план");
        assert_eq!(child_requests(&[], prior), vec![text]);
    }
}
