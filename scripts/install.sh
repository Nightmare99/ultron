#!/bin/sh
# Run locally or pipe this self-contained installer through sh.
set -eu

install_ultron() (
    cyan='' dim='' reset=''
    if [ -t 1 ] && [ "${TERM:-}" != dumb ] && [ -z "${NO_COLOR:-}" ]; then
        cyan=$(printf '\033[1;36m')
        dim=$(printf '\033[2m')
        reset=$(printf '\033[0m')
    fi
    step() {
        printf '  %s%s/4%s  %-10s %s\n' "$cyan" "$1" "$reset" "$2" "$3"
    }
    printf '\n%s' "$cyan"
    if [ "${COLUMNS:-80}" -ge 40 ] 2>/dev/null; then
        cat <<'LOGO'
   _   _ _   _____ ____   ___  _   _
  | | | | | |_   _|  _ \ / _ \| \ | |
  | | | | |   | | | |_) | | | |  \| |
  | |_| | |___| | |  _ <| |_| | |\  |
   \___/|_____|_| |_| \_\\___/|_| \_|
LOGO
    else
        printf '  U L T R O N\n'
    fi
    printf '%s\n' "$reset"

    case "$(uname -s)" in
        Linux) os=linux; platform=Linux ;;
        Darwin) os=darwin; platform=macOS ;;
        *) echo 'Unsupported OS. On Windows use scripts/install.ps1.' >&2; exit 1 ;;
    esac
    case "$(uname -m)" in
        x86_64|amd64) cpu=amd64; arch=x86_64 ;;
        aarch64|arm64) cpu=arm64; arch=ARM64 ;;
        *) echo 'Ultron requires x86_64 or arm64.' >&2; exit 1 ;;
    esac
    base=https://github.com/Nightmare99/ultron/releases
    version=${ULTRON_VERSION:-latest}
    if [ "$version" = latest ]; then
        base="$base/latest/download"
    elif printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$'; then
        base="$base/download/$version"
    else
        echo 'Set ULTRON_VERSION to latest or a tag such as v0.3.0.' >&2
        exit 1
    fi
    name="ultron-$os-$cpu.tar.gz"
    bin=${ULTRON_BIN_DIR:-"$HOME/.local/bin"}
    printf '  %sInstaller   /   %s %s   /   %s%s\n\n' "$dim" "$platform" "$arch" "$version" "$reset"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    step 1 Download "SHA256SUMS and $name"
    for file in SHA256SUMS "$name"; do
        if command -v curl >/dev/null 2>&1; then
            progress=-s
            if [ "$file" = "$name" ] && [ -t 2 ] && [ "${TERM:-}" != dumb ]; then
                progress=--progress-bar
            fi
            curl --proto '=https' --proto-redir '=https' -fSL "$progress" --connect-timeout 12 --speed-limit 1 --speed-time 30 --retry 3 "$base/$file" -o "$tmp/$file"
        elif command -v wget >/dev/null 2>&1; then
            wget -nv -O "$tmp/$file" "$base/$file"
        else
            echo 'Install curl or wget to download Ultron.' >&2
            exit 1
        fi
    done
    step 2 Verify 'Checking SHA-256 against the release manifest'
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
    step 3 Unpack 'Checksum matched. Testing the executable'
    tar -xzf "$tmp/$name" -C "$tmp" ultron
    release=$("$tmp/ultron" --version)
    step 4 Install "$bin/ultron"
    mkdir -p "$bin"
    install -m 755 "$tmp/ultron" "$bin/ultron"
    printf '\n  %sReady%s  %s\n  Installed %s/ultron\n' "$cyan" "$reset" "$release" "$bin"
    case ":${PATH:-}:" in
        *":$bin:"*) ;;
        *) printf '  Add %s to PATH to run ultron from any project.\n' "$bin" ;;
    esac
    printf '\n  %sultron config%s   Set up models and accounts\n  %sultron%s          Start in your project\n\n' "$cyan" "$reset" "$cyan" "$reset"
)
install_ultron
