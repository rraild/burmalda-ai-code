use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Message(String),
    #[error("Ошибка базы данных: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("Ошибка файловой системы: {0}")]
    Io(#[from] std::io::Error),
    #[error("Некорректные данные: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Операция отменена")]
    Cancelled,
}
impl Serialize for Error {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}
pub fn err(s: impl Into<String>) -> Error {
    Error::Message(s.into())
}
pub type Result<T> = std::result::Result<T, Error>;
