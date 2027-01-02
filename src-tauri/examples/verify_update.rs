//! Check the signed Mac archive alone, or merge/verify both packages in latest.json.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use serde_json::{Value, json};
use std::{env, fs, path::Path};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const WINDOWS: [&str; 2] = ["windows-x86_64", "windows-x86_64-nsis"];
const DARWIN: &str = "darwin-aarch64";

fn decode(text: &str) -> Result<String> {
    Ok(String::from_utf8(STANDARD.decode(text.trim())?)?)
}

fn package(key: &PublicKey, path: &Path, filename: &str) -> Result<Value> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid package name")?;
    ensure!(
        name.replace(' ', ".") == filename,
        "unexpected package: {name}"
    );
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".sig");
    let sig = fs::read_to_string(sidecar)?;
    let signature = Signature::decode(&decode(&sig)?)?;
    key.verify(&fs::read(path)?, &signature, true)?;
    let mut versions = signature
        .trusted_comment()
        .split('\t')
        .filter_map(|s| s.strip_prefix("version:"));
    ensure!(
        versions.next() == Some(VERSION) && versions.next().is_none(),
        "wrong signed version for {name}"
    );
    Ok(json!({
        "url": format!("https://github.com/rraild/burmalda-ai-code/releases/download/v{VERSION}/{filename}"),
        "signature": sig.trim()
    }))
}

fn verify(manifest: &Value, windows: &Value, mac: &Value) -> Result<()> {
    ensure!(manifest["version"] == VERSION, "manifest version mismatch");
    let platforms = manifest["platforms"]
        .as_object()
        .context("missing platforms")?;
    ensure!(platforms.len() == 3, "expected exactly three platforms");
    for (target, expected) in [(WINDOWS[0], windows), (WINDOWS[1], windows), (DARWIN, mac)] {
        ensure!(
            platforms.get(target) == Some(expected),
            "mismatched {target} entry"
        );
    }
    Ok(())
}

fn merge(mut manifest: Value, windows: &Value, mac: &Value) -> Result<Value> {
    // tauri-action can preserve the previous Mac entry when retrying a draft.
    manifest["platforms"]
        .as_object_mut()
        .context("missing platforms")?
        .insert(DARWIN.into(), mac.clone());
    verify(&manifest, windows, mac)?;
    Ok(manifest)
}

fn main() -> Result<()> {
    let config: Value = serde_json::from_str(include_str!("../tauri.conf.json"))?;
    ensure!(config["version"] == VERSION, "config version mismatch");
    let updater = &config["plugins"]["updater"];
    ensure!(
        updater["requireSignedVersion"] == true,
        "signed versions required"
    );
    let key = PublicKey::decode(&decode(updater["pubkey"].as_str().context("missing key")?)?)?;
    let mac = |path: &str| {
        package(
            &key,
            Path::new(path),
            &format!("Burmalda-AI-Code_{VERSION}_macOS-arm64-unsigned.app.tar.gz"),
        )
    };
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, archive] if cmd == "macos" => {
            mac(archive)?;
        }
        [cmd, exe, archive, file] if cmd == "merge" || cmd == "verify" => {
            let windows = package(
                &key,
                Path::new(exe),
                &format!("Burmalda.AI.Code_{VERSION}_x64-setup.exe"),
            )?;
            let mac = mac(archive)?;
            let manifest = serde_json::from_slice(&fs::read(file)?)?;
            if cmd == "merge" {
                let combined = merge(manifest, &windows, &mac)?;
                fs::write(file, serde_json::to_vec_pretty(&combined)?)?;
            } else {
                verify(&manifest, &windows, &mac)?;
            }
        }
        _ => bail!("expected macos ARCHIVE or (merge|verify) INSTALLER ARCHIVE MANIFEST"),
    }
    println!("Verified updater artifacts for {VERSION}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> (Value, Value, Value) {
        let windows = json!({"signature": "nsis", "url": "https://example.org/setup.exe"});
        let mac = json!({"signature": "mac", "url": "https://example.org/app.tar.gz"});
        let manifest = json!({
            "version": VERSION, "pub_date": "2026-12-01T00:00:00Z", "notes": "Notes",
            "platforms": {"windows-x86_64": windows, "windows-x86_64-nsis": windows}
        });
        (manifest, windows, mac)
    }

    #[test]
    fn merges_and_refreshes_only_the_mac_entry() {
        let (draft, win, mac) = draft();
        assert!(verify(&draft, &win, &mac).is_err());
        let mut combined = merge(draft.clone(), &win, &mac).unwrap();
        assert_eq!(combined["platforms"][DARWIN], mac);
        combined["platforms"][DARWIN]["signature"] = json!("old");
        let mut refreshed = merge(combined, &win, &mac).unwrap();
        assert_eq!(
            refreshed["platforms"]
                .as_object_mut()
                .unwrap()
                .remove(DARWIN),
            Some(mac)
        );
        assert_eq!(refreshed, draft);
    }

    #[test]
    fn rejects_incomplete_or_unexpected_platforms_and_wrong_version() {
        let (draft, win, mac) = draft();
        for target in WINDOWS {
            let mut bad = draft.clone();
            bad["platforms"].as_object_mut().unwrap().remove(target);
            assert!(merge(bad, &win, &mac).is_err());
        }
        let mut extra = draft.clone();
        extra["platforms"]["darwin-x86_64"] = mac.clone();
        assert!(merge(extra, &win, &mac).is_err());
        let mut bad = draft;
        bad["version"] = json!("wrong");
        assert!(merge(bad, &win, &mac).is_err());
    }

    #[test]
    fn rejects_wrong_url_or_signature_on_each_platform() {
        let (draft, win, mac) = draft();
        let combined = merge(draft, &win, &mac).unwrap();
        for target in WINDOWS.into_iter().chain([DARWIN]) {
            for field in ["url", "signature"] {
                let mut bad = combined.clone();
                bad["platforms"][target][field] = json!("wrong");
                assert!(verify(&bad, &win, &mac).is_err());
            }
        }
    }
}
