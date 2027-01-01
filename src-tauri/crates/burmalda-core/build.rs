use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/voice/microphone.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    // Use the system SDK for the Objective-C block ABI, not a Rust binding or
    // a hand-written objc_msgSend cast. The archive also links into the CLI.
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let arch = if arch == "aarch64" { "arm64" } else { &arch };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("microphone.o");
    assert!(
        Command::new("xcrun")
            .args(["--sdk", "macosx", "clang", "-arch", arch, "-fblocks", "-c"])
            .arg("src/voice/microphone.m")
            .arg("-o")
            .arg(&object)
            .status()
            .expect("Xcode Command Line Tools required")
            .success()
    );
    assert!(
        Command::new("xcrun")
            .args(["libtool", "-static", "-o"])
            .arg(out.join("libmicrophone.a"))
            .arg(object)
            .status()
            .expect("Xcode Command Line Tools required")
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=microphone");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=objc");
}
