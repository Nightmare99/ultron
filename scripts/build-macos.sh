#!/usr/bin/env bash
# Run after building the native executable. Only metadata goes to stdout.
set -euo pipefail
case "$(rustc -vV | sed -n 's/^host: //p')" in
  aarch64-apple-darwin)
    native=arm64
    other=x86_64
    target=x86_64-apple-darwin
    platform=darwin-arm64
    cross=darwin-amd64
    ;;
  x86_64-apple-darwin)
    native=x86_64
    other=arm64
    target=aarch64-apple-darwin
    platform=darwin-amd64
    cross=darwin-arm64
    ;;
  *) echo "Expected a macOS Rust host" >&2; exit 1 ;;
esac

verify_mac() {
  lipo "$1" -verify_arch "$2"
  codesign --force --sign - "$1"
  codesign --verify "$1"
}

{
  verify_mac target/release/ultron "$native"
  rustup target add "$target"
  cargo build --release --locked --target "$target"
  verify_mac "target/$target/release/ultron" "$other"
  cp target/release/LICENSE "target/$target/release/LICENSE"
} >&2
printf 'PLATFORM=%s\nCROSS_PLATFORM=%s\nCROSS_TARGET=%s\n' "$platform" "$cross" "$target"
