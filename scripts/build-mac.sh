#!/usr/bin/env bash
# Builds Crewroom for macOS (Apple Silicon and Intel in one app) and prints where the .dmg is.
# Run it on a Mac. Needs: Xcode command line tools (xcode-select --install), Rust (https://rustup.rs), Node.js 20+.
set -euo pipefail
cd "$(dirname "$0")/.."

command -v cargo >/dev/null || { echo "Rust is missing: https://rustup.rs"; exit 1; }
command -v npm >/dev/null || { echo "Node.js is missing: https://nodejs.org"; exit 1; }
command -v cargo-tauri >/dev/null || cargo install tauri-cli --version "^2" --locked

rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm --prefix ui ci || npm --prefix ui install

# The read-only helper that lets chats read each other, for both kinds of Mac, as one file.
for arch in aarch64 x86_64; do
  cargo build --release -p crewroom-mcp --target "$arch-apple-darwin"
done
mkdir -p target/mac-helper
lipo -create -output target/mac-helper/crewroom-mcp \
  target/aarch64-apple-darwin/release/crewroom-mcp target/x86_64-apple-darwin/release/crewroom-mcp
chmod +x target/mac-helper/crewroom-mcp

# The app icon in Apple's format, made from the PNG.
if [ ! -f src-tauri/icons/icon.icns ]; then
  set=$(mktemp -d)/icon.iconset
  mkdir -p "$set"
  for s in 16 32 128 256; do
    sips -z $s $s src-tauri/icons/icon.png --out "$set/icon_${s}x${s}.png" >/dev/null
    sips -z $((s*2)) $((s*2)) src-tauri/icons/icon.png --out "$set/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$set" -o src-tauri/icons/icon.icns
fi

cargo tauri build --target universal-apple-darwin \
  --config src-tauri/tauri.bundle.mac.conf.json --bundles app,dmg

out=target/universal-apple-darwin/release/bundle
echo
echo "Done:"
ls "$out"/dmg/*.dmg
echo "$out/macos/Crewroom.app"
