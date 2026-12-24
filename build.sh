#!/usr/bin/env bash
# Builds Styr and its installer: the server first, since the installer carries it beside the window.
set -euo pipefail
cd "$(dirname "$0")"
target=$(rustc -vV | sed -n 's/^host: //p')
exe=""; case "$target" in *windows*) exe=".exe" ;; esac
npm run build --prefix app
cargo build --release --locked -p styrd --bin styrd
mkdir -p shell/bin
cp "${CARGO_TARGET_DIR:-target}/release/styrd$exe" "shell/bin/styrd-$target$exe"
cd shell && ../app/node_modules/.bin/tauri build -- --locked
