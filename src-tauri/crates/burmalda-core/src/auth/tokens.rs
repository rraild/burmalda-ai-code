use crate::error::{Result, err};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chrono::Utc;
use serde::Deserialize;
use serde_json::Value;

// No Debug or Serialize: secret fields never cross IPC or reach diagnostics.
pub struct Credentials {
    pub email: String,
    pub account: String,
    pub plan: String,
    pub access: String,
    pub refresh: String,
    pub expires: i64,
}

#[derive(Deserialize)]
pub struct Grant {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: Option<i64>,
}

fn payload(jwt: &str) -> Option<Value> {
    let mut parts = jwt.split('.');
    let (Some(_), Some(data), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    serde_json::from_slice(&B64.decode(data).ok()?).ok()
}

impl Grant {
    pub fn credentials(self, prev: Option<&Credentials>) -> Result<Credentials> {
        let claims = self
            .id_token
            .as_deref()
            .and_then(payload)
            .unwrap_or_default();
        let auth = &claims["https://api.openai.com/auth"];
        let field = |v: &Value, old: Option<&String>| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| old.cloned())
        };
        let account = field(&auth["chatgpt_account_id"], prev.map(|p| &p.account))
            .ok_or_else(|| err("В ответе OpenAI нет идентификатора аккаунта"))?;
        if prev.is_some_and(|p| p.account != account) || self.access_token.is_empty() {
            return Err(err("Не удалось подтвердить аккаунт ChatGPT"));
        }
        let email = field(&claims["email"], prev.map(|p| &p.email))
            .or_else(|| field(&claims["https://api.openai.com/profile"]["email"], None))
            .ok_or_else(|| err("В ответе OpenAI нет адреса почты"))?;
        let refresh = self
            .refresh_token
            .filter(|s| !s.is_empty())
            .or_else(|| prev.map(|p| p.refresh.clone()))
            .ok_or_else(|| err("Требуется повторный вход в ChatGPT"))?;
        let expires = self
            .expires_in
            .and_then(|n| Utc::now().timestamp().checked_add(n))
            .or_else(|| payload(&self.access_token)?["exp"].as_i64())
            .unwrap_or_else(|| Utc::now().timestamp() + 3600);
        Ok(Credentials {
            access: self.access_token,
            refresh,
            expires,
            account,
            email,
            plan: field(&auth["chatgpt_plan_type"], prev.map(|p| &p.plan))
                .unwrap_or_else(|| "ChatGPT".into()),
        })
    }
}

#[cfg(windows)]
fn protect(bytes: &[u8], seal: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // DPAPI allocates the result with LocalAlloc. Copy it before releasing the buffer.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(err("Ошибка защиты данных Windows. Повторите вход."));
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
#[cfg(target_os = "macos")]
mod keychain;
#[cfg(target_os = "macos")]
use keychain::protect;

#[cfg(not(any(windows, target_os = "macos")))]
fn protect(bytes: &[u8], _: bool) -> Result<Vec<u8>> {
    Ok(bytes.to_vec())
}

pub fn seal(s: &str) -> Result<String> {
    Ok(B64.encode(protect(s.as_bytes(), true)?))
}
pub fn open(s: &str) -> Result<String> {
    let invalid = || err("Данные входа повреждены. Повторите вход.");
    let bytes = B64.decode(s).map_err(|_| invalid())?;
    String::from_utf8(protect(&bytes, false)?).map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_roundtrip_and_refresh() {
        assert_eq!(open(&seal("пример").unwrap()).unwrap(), "пример");
        let jwt = format!("x.{}.x", B64.encode(br#"{"email":"a@b.c","https://api.openai.com/auth":{"chatgpt_account_id":"acct","chatgpt_plan_type":"plus"}}"#));
        let grant = |id_token, refresh_token| Grant {
            access_token: "example".into(),
            refresh_token,
            id_token,
            expires_in: Some(1000),
        };
        let c = grant(Some(jwt), Some("one".into()))
            .credentials(None)
            .unwrap();
        assert_eq!(c.plan, "plus");
        assert_eq!(
            grant(None, None).credentials(Some(&c)).unwrap().refresh,
            "one"
        );
        assert_eq!(
            grant(None, Some("two".into()))
                .credentials(Some(&c))
                .unwrap()
                .refresh,
            "two"
        );
    }
}
