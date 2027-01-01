use crate::{
    Backend,
    events::Events,
    llm::{catalog, types},
};

pub const TITLE_PROMPT: &str = "Ты придумываешь короткое название для чата с AI-агентом для программирования. По первому сообщению пользователя и ответу ассистента верни только название: 3–6 слов, не длиннее 60 символов, на языке пользователя. Без кавычек, без пояснений и без точки в конце.";
const MAX_TITLE_CHARS: usize = 60;
const MAX_SOURCE_CHARS: usize = 1_500;

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let count = prefix.chars().count();
    let end = text
        .char_indices()
        .nth(count)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    let (head, rest) = text.split_at(end);
    head.to_lowercase().eq(prefix).then(|| rest.trim_start())
}

fn strip_quotes(mut text: String) -> String {
    loop {
        let trimmed = text.trim();
        let mut chars = trimmed.chars();
        let first = chars.next();
        let last = chars.next_back();
        let quoted = matches!(
            (first, last),
            (Some('"'), Some('"'))
                | (Some('\''), Some('\''))
                | (Some('«'), Some('»'))
                | (Some('“'), Some('”'))
                | (Some('`'), Some('`'))
        ) && trimmed.chars().count() >= 2;
        if !quoted {
            return trimmed.to_owned();
        }
        text = chars.as_str().trim().to_owned();
    }
}

// Accepts a raw model answer that may include markdown, quotes, a "Название:"
// prefix or a trailing full stop, and returns a clean single-line title.
pub fn clean(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut title = line
        .trim_start_matches(['#', '>', '-', '*', '•', ' ', '\t'])
        .trim();
    for prefix in ["название:", "заголовок:", "тема:", "title:"] {
        if let Some(rest) = strip_prefix_ci(title, prefix) {
            title = rest;
            break;
        }
    }
    let punctuation = |c: char| matches!(c, '.' | ',' | ':' | ';' | '!' | '?' | '…');
    let title = strip_quotes(title.trim_matches('*').trim().to_owned());
    let title = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(punctuation)
        .trim()
        .to_owned();
    let title = strip_quotes(title)
        .trim_matches(punctuation)
        .trim()
        .to_owned();
    if title.is_empty() {
        return None;
    }
    let mut out: String = title.chars().take(MAX_TITLE_CHARS).collect();
    out = out
        .trim_end_matches(|c: char| punctuation(c) || c.is_whitespace())
        .to_owned();
    (!out.is_empty()).then_some(out)
}

// Generates a short chat title once after a successful first turn. Failures
// are silent: the chat keeps the fallback title derived from its first message.
pub async fn generate(
    state: &Backend,
    app: &tauri::AppHandle,
    session: &str,
    model: &catalog::Model,
) {
    if !state.db.claim_title_generation(session).unwrap_or(false) {
        return;
    }
    let Ok(Some((user, assistant))) = state.db.title_source(session) else {
        return;
    };
    if user.trim().is_empty() && assistant.trim().is_empty() {
        return;
    }
    let user = if user.trim().is_empty() {
        "(пользователь прикрепил изображение без текста)".to_owned()
    } else {
        clip(&user, MAX_SOURCE_CHARS)
    };
    let assistant = clip(&assistant, MAX_SOURCE_CHARS);
    let source = format!("Сообщение пользователя:\n{user}\n\nОтвет ассистента:\n{assistant}");
    let input = vec![
        types::message("developer", TITLE_PROMPT),
        types::message("user", &source),
    ];
    let events = Events {
        app: app.clone(),
        session: session.to_owned(),
        run: format!("title:{session}"),
        task: None,
    };
    // Uses the usual request pipeline on low effort, without tools, under a
    // run id the UI never displays, so title tokens stay out of the chat bubble.
    let effort = model.effort("low");
    let body = types::summary_request(session, &model.id, effort, &input);
    let mut step = types::Step::default();
    let mut turn = crate::llm::codex::TurnState::default();
    if state
        .respond(
            &events,
            &body,
            &mut step,
            &mut turn,
            crate::pool::AccountPolicy::Normal,
        )
        .await
        .is_err()
    {
        return;
    }
    let Some(title) = clean(&step.text) else {
        return;
    };
    if state
        .db
        .set_generated_title(session, &title)
        .unwrap_or(false)
    {
        events.emit("session_title", serde_json::json!({"title": title}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_model_title_output() {
        assert_eq!(
            clean("«Настройка сборки проекта»").as_deref(),
            Some("Настройка сборки проекта")
        );
        assert_eq!(
            clean("# **Название: Исправление багов**\nПояснение").as_deref(),
            Some("Исправление багов")
        );
        assert_eq!(
            clean("  Title: \"Проверка   формы\".").as_deref(),
            Some("Проверка формы")
        );
        assert_eq!(
            clean("Обновление зависимостей и тестов").as_deref(),
            Some("Обновление зависимостей и тестов")
        );
        assert_eq!(clean("   \n  "), None);
        assert_eq!(clean("\"\"  "), None);
        assert_eq!(clean("..."), None);
        let long = "я".repeat(MAX_TITLE_CHARS + 20);
        let cleaned = clean(&long).unwrap();
        assert_eq!(cleaned.chars().count(), MAX_TITLE_CHARS);
        let clipped = clip(&long, 10);
        assert_eq!(clipped.chars().count(), 11);
        assert!(clipped.ends_with('…'));
        assert_eq!(clip("коротко", 10), "коротко");
    }
}
