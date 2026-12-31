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

pub fn message(role: &str, text: &str) -> Value {
    json!({"type":"message","role":role,"content":[{"type":"input_text","text":text}]})
}

pub fn request(session: &str, model: &str, input: &[Value], tools: &[Value]) -> Value {
    json!({"model":model,"stream":true,"input":input,"tools":tools,"tool_choice":"auto","parallel_tool_calls":false,
        "reasoning":{"effort":"medium","summary":"auto"},"store":false,"include":["reasoning.encrypted_content"],"prompt_cache_key":session})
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
