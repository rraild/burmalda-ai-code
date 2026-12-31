use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tokio::sync::Mutex;

pub const MAX_QUESTIONS: usize = 5;
pub const MAX_OPTIONS: usize = 8;
const MAX_LABEL: usize = 200;
const MAX_ANSWER: usize = 1000;

// A question tool call waits on this sender. Some(output) is a formatted answer
// for the model, None means the user cancelled the dialog or stopped the run.
pub struct Pending {
    pub questions: Vec<Value>,
    pub tx: tokio::sync::oneshot::Sender<Option<String>>,
}

// Normalizes the model's arguments before they reach the UI event or wait loop.
pub fn parse(args: &Value) -> Result<Vec<Value>> {
    let items = args
        .get("questions")
        .and_then(Value::as_array)
        .context("Укажите questions — список вопросов")?;
    ensure!(!items.is_empty(), "Задайте хотя бы один вопрос");
    ensure!(
        items.len() <= MAX_QUESTIONS,
        "За один раз можно задать не больше {MAX_QUESTIONS} вопросов"
    );
    let mut questions = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let number = index + 1;
        let question = item
            .get("question")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        ensure!(
            !question.is_empty(),
            "Вопрос {number}: укажите текст вопроса"
        );
        ensure!(
            question.chars().count() <= 2000,
            "Вопрос {number}: текст длиннее 2000 символов"
        );
        let header = item
            .get("header")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|header| !header.is_empty())
            .unwrap_or("Вопрос");
        ensure!(
            header.chars().count() <= 80,
            "Вопрос {number}: заголовок длиннее 80 символов"
        );
        let options = item
            .get("options")
            .and_then(Value::as_array)
            .with_context(|| format!("Вопрос {number}: укажите варианты ответа"))?;
        ensure!(
            (2..=MAX_OPTIONS).contains(&options.len()),
            "Вопрос {number}: нужно от 2 до {MAX_OPTIONS} вариантов ответа"
        );
        let mut normalized = Vec::with_capacity(options.len());
        let mut labels = HashSet::new();
        for (option_index, option) in options.iter().enumerate() {
            let option_number = option_index + 1;
            let (label, description) = match option {
                Value::String(label) => (label.trim().to_owned(), String::new()),
                Value::Object(map) => {
                    let label = map
                        .get("label")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned();
                    let description = map
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_owned();
                    (label, description)
                }
                _ => bail!("Вопрос {number}, вариант {option_number}: укажите label"),
            };
            ensure!(
                !label.is_empty(),
                "Вопрос {number}, вариант {option_number}: пустой label"
            );
            ensure!(
                label.chars().count() <= MAX_LABEL,
                "Вопрос {number}, вариант {option_number}: label длиннее {MAX_LABEL} символов"
            );
            ensure!(
                description.chars().count() <= 500,
                "Вопрос {number}, вариант {option_number}: описание длиннее 500 символов"
            );
            ensure!(
                labels.insert(label.to_lowercase()),
                "Вопрос {number}: варианты ответа не должны повторяться"
            );
            normalized.push(json!({"label": label, "description": description}));
        }
        let multiple = item
            .get("multiple")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        questions.push(json!({
            "header": header,
            "question": question,
            "options": normalized,
            "multiple": multiple,
        }));
    }
    Ok(questions)
}

// Builds the tool result shown to the model. Answers are aligned with the
// normalized questions; an empty answer list means the user skipped the choice.
pub fn format(questions: &[Value], answers: &Value) -> Result<String> {
    let list = answers.as_array().context("Ответы должны быть массивом")?;
    ensure!(
        list.len() == questions.len(),
        "Число ответов не совпадает с числом вопросов"
    );
    let mut out = String::from("Ответы пользователя:");
    for (index, (question, answer)) in questions.iter().zip(list).enumerate() {
        let values = answer
            .get("answers")
            .and_then(Value::as_array)
            .context("У каждого вопроса должен быть список answers")?;
        ensure!(
            values.len() <= MAX_OPTIONS + 1,
            "Слишком много выбранных ответов"
        );
        let mut texts = Vec::with_capacity(values.len());
        for value in values {
            let text = value.as_str().context("Ответ должен быть строкой")?.trim();
            ensure!(!text.is_empty(), "Пустой ответ");
            ensure!(
                text.chars().count() <= MAX_ANSWER,
                "Ответ длиннее {MAX_ANSWER} символов"
            );
            texts.push(text.to_owned());
        }
        let question = question["question"].as_str().unwrap_or_default();
        out.push_str(&format!(
            "\n{}. {}\n   {}",
            index + 1,
            question,
            if texts.is_empty() {
                "Без ответа".to_owned()
            } else {
                texts.join("; ")
            }
        ));
    }
    Ok(out)
}

// `answers: null` means the user cancelled the dialog. The question is only
// removed after the shape is validated, so a bad payload cannot lose it.
pub async fn answer(
    pending: &Mutex<HashMap<String, Pending>>,
    request_id: &str,
    answers: Option<Value>,
) -> crate::error::Result<()> {
    let mut questions = pending.lock().await;
    let Some(current) = questions.get(request_id) else {
        return Ok(());
    };
    let output = match answers {
        Some(value) => Some(
            format(&current.questions, &value)
                .map_err(|error| crate::error::err(format!("{error:#}")))?,
        ),
        None => None,
    };
    let pending = questions.remove(request_id).expect("pending question");
    let _ = pending.tx.send(output);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn answer_resolves_pending_and_keeps_it_on_bad_payload() {
        let questions = parse(&json!({
            "questions": [{"question": "Что запустить?", "options": ["Все", "Быстрые"]}]
        }))
        .unwrap();
        let mut map = HashMap::new();
        let (tx, rx) = tokio::sync::oneshot::channel();
        map.insert(
            "req".into(),
            Pending {
                questions: questions.clone(),
                tx,
            },
        );
        let pending = Mutex::new(map);
        let bad = json!([{"answers": "нет"}, {"answers": []}]);
        assert!(answer(&pending, "req", Some(bad)).await.is_err());
        assert!(pending.lock().await.contains_key("req"));
        answer(
            &pending,
            "req",
            Some(json!([{"question": "Что запустить?", "answers": ["Все"]}])),
        )
        .await
        .unwrap();
        let output = rx.await.unwrap().unwrap();
        assert!(output.contains("1. Что запустить?\n   Все"), "{output}");
        assert!(pending.lock().await.is_empty());
        answer(&pending, "missing", None).await.unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        pending.lock().await.insert(
            "req2".into(),
            Pending {
                questions: questions.clone(),
                tx,
            },
        );
        answer(&pending, "req2", None).await.unwrap();
        assert!(rx.await.unwrap().is_none());
        assert!(pending.lock().await.is_empty());
    }

    #[test]
    fn parses_questions_and_normalizes_options() {
        let questions = parse(&json!({
            "questions": [
                {
                    "header": "  Тесты  ",
                    "question": "Какой набор запустить?",
                    "options": [{"label": "Все", "description": "Дольше"}, "Быстрые"],
                    "multiple": true
                },
                {"question": "Продолжить?", "options": ["Да", "Нет"]}
            ]
        }))
        .unwrap();
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0]["header"], "Тесты");
        assert_eq!(questions[0]["question"], "Какой набор запустить?");
        assert_eq!(questions[0]["multiple"], true);
        assert_eq!(questions[0]["options"][0]["label"], "Все");
        assert_eq!(questions[0]["options"][0]["description"], "Дольше");
        assert_eq!(questions[0]["options"][1]["label"], "Быстрые");
        assert_eq!(questions[0]["options"][1]["description"], "");
        assert_eq!(questions[1]["header"], "Вопрос");
        assert_eq!(questions[1]["multiple"], false);
    }

    #[test]
    fn rejects_ambiguous_or_malformed_questions() {
        for bad in [
            json!({}),
            json!({"questions": []}),
            json!({"questions": [{"question": " ", "options": ["a", "b"]}]}),
            json!({"questions": [{"question": "q", "options": ["only"]}]}),
            json!({"questions": [{"question": "q", "options": ["a", "a"]}]}),
            json!({"questions": [{"question": "q", "options": ["a", ""]}]}),
            json!({"questions": [{"question": "q", "options": [{"description": "x"}, "b"]}]}),
            json!({"questions": [{"question": "q", "options": (0..=MAX_OPTIONS).map(|i| format!("o{i}")).collect::<Vec<_>>()}]}),
            json!({"questions": [{"question": "q", "options": ["a", "b"], "header": "x".repeat(81)}]}),
            json!({"questions": (0..=MAX_QUESTIONS).map(|i| json!({"question": format!("q{i}"), "options": ["a", "b"]})).collect::<Vec<_>>()}),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn formats_answers_and_validates_shape() {
        let questions = parse(&json!({
            "questions": [
                {"question": "Что запустить?", "options": ["Все", "Быстрые"], "multiple": true},
                {"question": "Продолжить?", "options": ["Да", "Нет"]}
            ]
        }))
        .unwrap();
        let text = format(
            &questions,
            &json!([
                {"question": "Что запустить?", "answers": ["Все", "Только unit"]},
                {"question": "Продолжить?", "answers": []}
            ]),
        )
        .unwrap();
        assert!(
            text.contains("1. Что запустить?\n   Все; Только unit"),
            "{text}"
        );
        assert!(text.contains("2. Продолжить?\n   Без ответа"), "{text}");
        for bad in [
            json!("nope"),
            json!([]),
            json!([{"answers": ["a"]}]),
            json!([{"answers": ["a"]}, {"answers": "b"}]),
            json!([{"answers": []}, {"answers": []}, {"answers": []}]),
            json!([{"answers": ["  "]}, {"answers": []}]),
            json!([{"answers": [1]}, {"answers": []}]),
        ] {
            assert!(format(&questions, &bad).is_err(), "{bad}");
        }
    }
}
