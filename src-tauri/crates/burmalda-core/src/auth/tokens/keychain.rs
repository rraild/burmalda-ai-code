use super::{Result, err};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use rand::{RngCore, rngs::OsRng};

const FORMAT: &[u8] = b"BMA\x01";

#[cfg(not(test))]
fn key(create: bool) -> Result<[u8; 32]> {
    use security_framework::os::macos::keychain::SecKeychain;
    const SERVICE: &str = "com.burmalda.aicode";
    const ACCOUNT: &str = "secrets-key-v1";
    let unavailable = || {
        err(
            "Нет доступа к ключу Burmalda в Связке ключей (Keychain). Разблокируйте её и разрешите доступ приложению.",
        )
    };
    let store = SecKeychain::default().map_err(|_| unavailable())?;
    let read = || store.find_generic_password(SERVICE, ACCOUNT);
    let (password, _) = match read() {
        Ok(entry) => entry,
        // errSecItemNotFound: only create when sealing. Never replace an existing key,
        // even if the desktop app and CLI perform their first writes simultaneously.
        Err(e) if create && e.code() == -25300 => {
            let mut fresh = [0u8; 32];
            OsRng
                .try_fill_bytes(&mut fresh)
                .map_err(|_| unavailable())?;
            match store.add_generic_password(SERVICE, ACCOUNT, &fresh) {
                Ok(()) => return Ok(fresh),
                Err(e) if e.code() == -25299 => read().map_err(|_| unavailable())?,
                Err(_) => return Err(unavailable()),
            }
        }
        Err(_) => return Err(unavailable()),
    };
    password.as_ref().try_into().map_err(|_| unavailable())
}

#[cfg(test)]
fn key(_: bool) -> Result<[u8; 32]> {
    static TEST_KEY: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(rand::random);
    Ok(*TEST_KEY)
}

pub(super) fn protect(bytes: &[u8], seal: bool) -> Result<Vec<u8>> {
    let invalid = || {
        err("Не удалось защитить или прочитать секрет. Проверьте Связку ключей и повторите вход.")
    };
    if seal {
        let cipher = Aes256Gcm::new(&key(true)?.into());
        let mut nonce = [0u8; 12];
        OsRng.try_fill_bytes(&mut nonce).map_err(|_| invalid())?;
        let encrypted = cipher
            .encrypt(&Nonce::from(nonce), bytes)
            .map_err(|_| invalid())?;
        Ok([FORMAT, &nonce, &encrypted].concat())
    } else {
        let (nonce, encrypted) = bytes
            .strip_prefix(FORMAT)
            .and_then(|body| body.split_first_chunk::<12>())
            .filter(|(_, data)| data.len() >= 16)
            .ok_or_else(invalid)?;
        Aes256Gcm::new(&key(false)?.into())
            .decrypt(&Nonce::from(*nonce), encrypted)
            .map_err(|_| invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    #[test]
    fn authenticated_envelope_only() {
        let plain = "не хранить открыто";
        let enc = seal(plain).unwrap();
        assert_ne!(enc, seal(plain).unwrap());
        assert_eq!(open(&enc).unwrap(), plain);
        assert!(open(plain).is_err() && open(&B64.encode(plain)).is_err());
        let bytes = B64.decode(enc).unwrap();
        for i in 0..bytes.len() {
            let mut bad = bytes.clone();
            bad[i] ^= 1;
            assert!(open(&B64.encode(bad)).is_err());
            assert!(open(&B64.encode(&bytes[..i])).is_err());
        }
    }
}
