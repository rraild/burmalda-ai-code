//! Verify an NSIS package and its sidecar against the manifest before publishing a draft.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use serde_json::Value;
use std::{env, fs, path::PathBuf};

fn decode(text: &str) -> Result<String> {
    Ok(String::from_utf8(STANDARD.decode(text.trim())?)?)
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let exe = PathBuf::from(args.next().context("expected installer path")?);
    let manifest: Value = serde_json::from_slice(&fs::read(
        args.next().context("expected latest.json path")?,
    )?)?;
    let config: Value = serde_json::from_str(include_str!("../tauri.conf.json"))?;
    let version = env!("CARGO_PKG_VERSION");
    ensure!(
        manifest["version"] == version && config["version"] == version,
        "version mismatch"
    );
    let filename = exe.file_name().unwrap().to_string_lossy().replace(' ', ".");
    let url = format!(
        "https://github.com/rraild/burmalda-ai-code/releases/download/v{version}/{filename}"
    );
    let sig = fs::read_to_string(exe.with_extension("exe.sig"))?;
    for target in ["windows-x86_64", "windows-x86_64-nsis"] {
        let platform = &manifest["platforms"][target];
        ensure!(
            platform["url"] == url && platform["signature"] == sig,
            "mismatched {target} entry"
        );
    }
    let key = config["plugins"]["updater"]["pubkey"]
        .as_str()
        .context("missing key")?;
    let signature = Signature::decode(&decode(&sig)?)?;
    PublicKey::decode(&decode(key)?)?.verify(&fs::read(exe)?, &signature, true)?;
    ensure!(
        signature
            .trusted_comment()
            .ends_with(&format!("\tversion:{version}")),
        "wrong signed version"
    );
    println!("Verified NSIS signature and updater manifest for {version}");
    Ok(())
}
