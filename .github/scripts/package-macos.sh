#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

bundle="src-tauri/target/$TARGET/release/bundle"
version=$(node -p 'require("./src-tauri/tauri.conf.json").version')
name="Burmalda-AI-Code_${version}_macOS-arm64-unsigned"
out="$RUNNER_TEMP/macos-release"

verify_app() {
  local apps=("$1"/*.app)
  [[ ${#apps[@]} == 1 && -d "${apps[0]}" ]] || { echo "Expected one app in $1"; exit 1; }
  local app="${apps[0]}" plist="${apps[0]}/Contents/Info.plist"
  local binary signing
  binary=$(plutil -extract CFBundleExecutable raw "$plist")
  [[ $(plutil -extract CFBundleShortVersionString raw "$plist") == "$version" ]]
  [[ $(lipo -archs "$app/Contents/MacOS/$binary") == arm64 ]]
  codesign --verify --deep --strict "$app"
  signing=$(codesign --display --verbose=4 "$app" 2>&1)
  grep -qx 'Signature=adhoc' <<< "$signing"
}

images=("$bundle"/dmg/*.dmg)
archives=("$bundle"/macos/*.app.tar.gz)
signatures=("$bundle"/macos/*.app.tar.gz.sig)
if (( ${#images[@]} != 1 || ${#archives[@]} != 1 || ${#signatures[@]} != 1 )); then
  echo "Expected one DMG, one app archive and one updater signature"
  exit 1
fi
[[ "${signatures[0]}" == "${archives[0]}.sig" ]]
for file in "${images[0]}" "${archives[0]}" "${signatures[0]}"; do
  [[ -f "$file" && -s "$file" ]] || { echo "Missing or empty file: $file"; exit 1; }
done
verify_app "$bundle/macos"
hdiutil verify "${images[0]}"
mkdir "$out"
cp "${images[0]}" "$out/$name.dmg"
cp "${archives[0]}" "$out/$name.app.tar.gz"
cp "${signatures[0]}" "$out/$name.app.tar.gz.sig"
cargo run --manifest-path src-tauri/Cargo.toml --locked --release --target "$TARGET" \
  --example verify_update -- macos "$out/$name.app.tar.gz"
extracted=$(mktemp -d "$RUNNER_TEMP/update.XXXXXXXX")
tar -xzf "$out/$name.app.tar.gz" -C "$extracted"
verify_app "$extracted"
cd "$out"
shasum -a 256 "$name.dmg" "$name.app.tar.gz" "$name.app.tar.gz.sig" > SHA256SUMS
