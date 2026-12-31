use serde_json::{Value, json};

pub const MODELS: &[&str] = &[
    "gpt-6.3-astra",
    "gpt-6.2-sol",
    "gpt-6.2-astra",
    "gpt-6-astra",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6-sol",
    "gpt-6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
    "gpt-5.5",
];

pub fn name(id: &str) -> String {
    let mut words = id.split('-');
    let mut label = words.next().unwrap_or_default().to_uppercase();
    for word in words {
        if let Some(first) = word.chars().next() {
            label.push(if first.is_ascii_digit() { '-' } else { ' ' });
            label.push(first.to_ascii_uppercase());
            label.push_str(&word[first.len_utf8()..]);
        }
    }
    label
}

pub fn message(role: &str, text: &str) -> Value {
    json!({"type":"message","role":role,"content":[{"type":"input_text","text":text}]})
}

// Builds a user message from stored parts. Text and image parts map to
// Responses API content items; new content kinds are added here once.
pub fn user_input(parts: &[Value]) -> Value {
    let mut content: Vec<Value> = parts
        .iter()
        .filter_map(|p| match p["type"].as_str() {
            Some("text") => {
                Some(json!({"type":"input_text","text":p["text"].as_str().unwrap_or_default()}))
            }
            _ => None,
        })
        .collect();
    if content.is_empty() {
        content.push(json!({"type":"input_text","text":""}));
    }
    json!({"type":"message","role":"user","content":content})
}

pub fn request(
    session: &str,
    model: &str,
    effort: &str,
    input: &[Value],
    tools: &[Value],
) -> Value {
    json!({"model":model,"stream":true,"input":input,"tools":tools,"tool_choice":"auto","parallel_tool_calls":false,
        "reasoning":{"effort":effort,"summary":"auto"},"store":false,"include":["reasoning.encrypted_content"],"prompt_cache_key":session})
}

#[derive(Default)]
pub struct Step {
    pub text: String,
    pub reasoning: String,
    pub output: Vec<Value>,
    pub usage: Value,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Unauthorized,
    Limit(i64),
    Network,
    Other(String),
}
impl Failure {
    pub fn description(&self) -> String {
        match self {
            Self::Unauthorized => "Необходим повторный вход в ChatGPT".into(),
            Self::Limit(_) => "Достигнут лимит ChatGPT".into(),
            Self::Network => {
                "Не удалось подключиться к ChatGPT. Проверьте сеть и повторите попытку.".into()
            }
            Self::Other(s) => s.clone(),
        }
    }
}
