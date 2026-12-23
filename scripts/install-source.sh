#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || { echo "Install Rust from https://rustup.rs first." >&2; exit 1; }
bin_dir=${ULTRON_BIN_DIR:-"$HOME/.local/bin"}
printf '\n  U L T R O N    /    Source installer\n\n  1/2  Build      Optimized Rust binary\n'
cargo build --locked --release --package ultron
printf '  2/2  Install    %s/ultron\n' "$bin_dir"
mkdir -p "$bin_dir"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/ultron" "$bin_dir/ultron"
release=$("$bin_dir/ultron" --version)
printf '\n  Ready  %s\n  Run ultron config to set up models and accounts.\n\n' "$release"
case ":${PATH:-}:" in
  *":$bin_dir:"*) ;;
  *) printf 'Add %s to PATH to run ultron from any project.\n' "$bin_dir" ;;
esac
