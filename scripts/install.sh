#!/bin/sh
# Run locally or pipe the whole installer through sh.
set -eu

install_ultron() (
    case "$(uname -s)" in
        Linux) os=linux ;;
        Darwin) os=darwin ;;
        *) echo 'Unsupported OS. On Windows use scripts/install.ps1.' >&2; exit 1 ;;
    esac
    case "$(uname -m)" in
        x86_64|amd64) cpu=amd64 ;;
        aarch64|arm64) cpu=arm64 ;;
        *) echo 'Ultron requires x86_64 or arm64.' >&2; exit 1 ;;
    esac
    base=https://github.com/Nightmare99/ultron/releases
    version=${ULTRON_VERSION:-latest}
    if [ "$version" = latest ]; then
        base="$base/latest/download"
    elif printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
        base="$base/download/$version"
    else
        echo 'Set ULTRON_VERSION to latest or a tag such as v0.2.0.' >&2
        exit 1
    fi
    name="ultron-$os-$cpu.tar.gz"
    bin=${ULTRON_BIN_DIR:-"$HOME/.local/bin"}
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    for file in SHA256SUMS "$name"; do
        if command -v curl >/dev/null 2>&1; then
            curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 "$base/$file" -o "$tmp/$file"
        else
            wget -q -O "$tmp/$file" "$base/$file"
        fi
    done
    expected=$(awk -v name="$name" '$2==name {print $1}' "$tmp/SHA256SUMS")
    if command -v sha256sum >/dev/null 2>&1; then
        hash=$(sha256sum "$tmp/$name")
    else
        hash=$(shasum -a 256 "$tmp/$name")
    fi
    if [ -z "$expected" ] || [ "${hash%% *}" != "$expected" ]; then
        echo "Missing or incorrect SHA-256 for $name" >&2
        exit 1
    fi
    tar -xzf "$tmp/$name" -C "$tmp" ultron
    "$tmp/ultron" --version
    mkdir -p "$bin"
    install -m 755 "$tmp/ultron" "$bin/ultron"
    echo "Installed $bin/ultron"
    case ":${PATH:-}:" in
        *":$bin:"*) ;;
        *) printf 'Add %s to PATH to run ultron from any project.\n' "$bin" ;;
    esac
)
install_ultron
