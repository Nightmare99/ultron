#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || { echo "Install Rust from https://rustup.rs first." >&2; exit 1; }
bin_dir=${ULTRON_BIN_DIR:-"$HOME/.local/bin"}
cargo build --locked --release --package ultron
mkdir -p "$bin_dir"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/ultron" "$bin_dir/ultron"
"$bin_dir/ultron" --version
case ":${PATH:-}:" in
  *":$bin_dir:"*) ;;
  *) printf 'Add %s to PATH to run ultron from any project.\n' "$bin_dir" ;;
esac
