use super::{
    CHUNK_CHARS, MAX_SUMMARY_CHARS, SUMMARY_PROMPT, batches, chunk_entries, clip_summary,
    estimate_text, requests,
};
use crate::error::{Result, err};

// Two independent constraints: what fits in a summarizer call and what can
// be replayed with the real system prompt and the untouched suffix.
pub(crate) struct Handoff {
    input: usize,
    output: usize,
    quotes: String,
}

impl Handoff {
    pub fn new(
        window: usize,
        fixed_tokens: usize,
        users: &[String],
        protect_latest: bool,
    ) -> Result<Self> {
        // Leave 10% for estimation error, plus framing and the response. At
        // least two full-size map results must fit in the next level's input.
        let usable = (window * 9 / 10).saturating_sub(estimate_text(SUMMARY_PROMPT) + 256) * 3;
        let response = MAX_SUMMARY_CHARS.min(usable / 4);
        // Aim for <= 2/3 of the window on replay, well below COMPACT_AT.
        let room = (window * 2 / 3).saturating_sub(fixed_tokens + 8) * 3;
        let quotes = requests::block(users, room / 2, protect_latest);
        let output = response.min(room.saturating_sub(quotes.chars().count()));
        if output < 512 {
            return Err(err(
                "Недостаточно места для сводки, последнего запроса и свежей истории",
            ));
        }
        Ok(Self {
            input: usable - response,
            output,
            quotes,
        })
    }

    pub async fn summarize<F, Fut>(
        self,
        entries: &[String],
        previous: &str,
        mut call: F,
    ) -> Result<String>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<String>>,
    {
        let chunks = chunk_entries(entries, CHUNK_CHARS.min(self.input));
        if chunks.is_empty() {
            return Err(err("Нет данных для сжатия контекста"));
        }
        let mut ask = |body: String| {
            let future = call(format!("Лимит ответа: {} символов.\n\n{body}", self.output));
            async move {
                let response = future.await?;
                if response.trim().is_empty() {
                    return Err(err("Модель вернула пустую сводку"));
                }
                Ok(response)
            }
        };
        let mut prior = if previous.is_empty() {
            String::new()
        } else {
            format!("Предыдущая сводка:\n\n{previous}\n\n")
        };
        let body = if chunks.len() == 1
            && chunks[0].chars().count() + prior.chars().count() <= self.input
        {
            format!("{prior}Фрагмент истории:\n\n{}", chunks[0])
        } else {
            let mut extracts = Vec::with_capacity(chunks.len());
            for (i, chunk) in chunks.into_iter().enumerate() {
                if chunk.chars().count() > self.input {
                    return Err(err("Один шаг с инструментами превышает окно модели"));
                }
                let prompt = format!("Независимая выжимка фрагмента №{}:\n\n{chunk}", i + 1);
                extracts.push(ask(prompt).await?);
            }
            // Only a switch to a much smaller window should require reducing
            // the prior on its own. Feed every character; never clip its tail.
            if prior.chars().count() + self.output > self.input
                && prior.chars().count() + size(&extracts) > self.input
            {
                let mut parts = Vec::new();
                let mut rest = previous;
                while !rest.is_empty() {
                    let end = rest
                        .char_indices()
                        .nth(self.input)
                        .map_or(rest.len(), |(i, _)| i);
                    let (piece, remaining) = rest.split_at(end);
                    parts.push(ask(format!("Часть предыдущей сводки:\n\n{piece}")).await?);
                    rest = remaining;
                }
                let condensed = reduce(parts, self.input, self.input / 2, &mut ask).await?;
                prior = format!("Предыдущая сводка:\n\n{condensed}\n\n");
            }
            let available = self.input.saturating_sub(prior.chars().count());
            let merged = reduce(extracts, self.input, available, &mut ask).await?;
            format!("{prior}Объедини выжимки в итоговую сводку по порядку:\n\n{merged}")
        };
        let summary = ask(body).await?;
        Ok(clip_summary(&summary, self.output) + &self.quotes)
    }
}

fn size(parts: &[String]) -> usize {
    parts
        .iter()
        .map(|s| s.chars().count() + 2)
        .sum::<usize>()
        .saturating_sub(2)
}

// Reduce adjacent batches only when necessary. A lone remainder advances to
// the next level unchanged. The previous summary is reserved for the final call.
async fn reduce<Fut: Future<Output = Result<String>>>(
    mut extracts: Vec<String>,
    capacity: usize,
    available: usize,
    ask: &mut impl FnMut(String) -> Fut,
) -> Result<String> {
    while size(&extracts) > available {
        let mut next = Vec::new();
        for group in batches(&extracts, capacity) {
            if let [single] = group {
                next.push(single.clone());
            } else {
                let prompt = format!("Объедини выжимки по порядку:\n\n{}", group.join("\n\n"));
                next.push(ask(prompt).await?);
            }
        }
        // A provider can ignore the output budget. Never loop indefinitely
        // or silently truncate an intermediate result to force a merge.
        if next.len() >= extracts.len() {
            return Err(err("Выжимки не помещаются в окно модели"));
        }
        extracts = next;
    }
    Ok(extracts.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use std::future::ready;

    fn plan() -> Handoff {
        Handoff::new(128_000, 32_000, &["1. Не менять API".into()], true).unwrap()
    }

    #[tokio::test]
    async fn direct_call_includes_old_summary_unclipped_and_appends_quotes() {
        let old = format!("{}\nсохранить конец", "я".repeat(19_000));
        let mut calls = 0;
        let result = plan()
            .summarize(&["текущий фрагмент".into()], &old, |prompt| {
                assert!(prompt.contains(&format!("Предыдущая сводка:\n\n{old}")));
                assert!(prompt.ends_with("текущий фрагмент"));
                calls += 1;
                ready(Ok("итог".into()))
            })
            .await
            .unwrap();
        assert_eq!(calls, 1);
        assert!(result.starts_with("итог"));
        assert!(result.contains("## Запросы пользователя (дословно)"));
        assert!(result.ends_with("1. Не менять API"));
    }

    #[tokio::test]
    async fn maps_are_independent_then_one_ordered_merge_with_prior() {
        let mut seen = Vec::new();
        let entries = [
            "a".repeat(CHUNK_CHARS),
            "b".repeat(CHUNK_CHARS),
            "конец".into(),
        ];
        let result = plan()
            .summarize(&entries, "старый план", |prompt| {
                seen.push(prompt);
                ready(Ok(format!("ответ{}", seen.len())))
            })
            .await
            .unwrap();
        assert_eq!(seen.len(), 4);
        for (prompt, part) in seen.iter().zip(entries) {
            assert!(prompt.ends_with(&part));
            assert!(!prompt.contains("старый план") && !prompt.contains("ответ1"));
        }
        assert!(seen[3].contains("Предыдущая сводка:\n\nстарый план"));
        assert!(seen[3].ends_with("ответ1\n\nответ2\n\nответ3"));
        assert!(result.starts_with("ответ4"));
    }

    #[tokio::test]
    async fn bounded_merge_levels_preserve_every_middle_extract_and_skip_singletons() {
        let mut small = plan();
        small.input = 100;
        small.output = 30;
        let entries = (0..10)
            .map(|i| format!("#{i}{}", "x".repeat(90)))
            .collect::<Vec<_>>();
        let mut requests = Vec::new();
        let summary = small
            .summarize(&entries, "старое", |prompt| {
                let tags: String = prompt
                    .split('#')
                    .skip(1)
                    .map(|s| format!("#{}", &s[..1]))
                    .collect();
                requests.push(prompt);
                ready(Ok(format!("{tags:0<30}")))
            })
            .await
            .unwrap();
        // 10 -> 3 batches of 3 + 1 untouched -> 1 batch of 3 + 1 -> final.
        assert_eq!(requests.len(), 10 + 3 + 1 + 1);
        assert!(requests[..14].iter().all(|s| !s.contains("старое")));
        assert!(requests.last().unwrap().contains("старое"));
        assert!(summary.starts_with("#0#1#2#3#4#5#6#7#8#9"));
    }

    #[tokio::test]
    async fn small_window_shrinks_both_budgets_and_never_sacrifices_the_active_prompt() {
        let users = ["старое".repeat(20_000), "продолжай".into()];
        let small = Handoff::new(8_000, 3_000, &users, true).unwrap();
        let summary = small
            .summarize(&["запрос".into()], "", |_| {
                ready(Ok("я".repeat(32_001)))
            })
            .await
            .unwrap();
        assert!(summary.ends_with("продолжай"));
        assert!(!super::super::should_compact(
            3_000 + estimate_text(&summary),
            8_000
        ));
        assert!(Handoff::new(8_000, 3_000, &users[..1], true).is_err());
        assert!(Handoff::new(8_000, 3_000, &users[..1], false).is_ok());
    }

    #[tokio::test]
    async fn empty_or_cancelled_map_stops_before_merge() {
        let empty = plan()
            .summarize(&["x".into()], "", |_| ready(Ok("  ".into())))
            .await;
        assert!(empty.unwrap_err().to_string().contains("пустую сводку"));
        assert!(
            plan()
                .summarize(&[], "", |_| ready(Ok(String::new())))
                .await
                .is_err()
        );
        let mut n = 0;
        let outcome = plan()
            .summarize(&vec!["x".repeat(CHUNK_CHARS); 3], "", |_| {
                n += 1;
                ready(if n == 1 {
                    Ok("частично".into())
                } else {
                    Err(Error::Cancelled)
                })
            })
            .await;
        assert!(matches!(outcome, Err(Error::Cancelled)));
        assert_eq!(n, 2);
    }
}
