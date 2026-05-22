#!/usr/bin/env bash
# pyre install script.
#
# Installs three binaries: pyre (GUI), pyred (daemon), pyre-ai (sidecar).
#
# Two install modes:
#
#   default   Full install — build (or reuse) release binaries, install
#             them, and ensure ~/.pyre/ exists. Safe to re-run.
#
#   --upgrade Binary-only — install the binaries and stop. No config
#             touched. Use this when ~/.pyre/ is already set up and
#             you just want fresher binaries on $PATH.
#
# Sources for the binaries (checked in order):
#
#   1. $PYRE_BIN              # directory containing pyre/pyred/pyre-ai;
#                             # release tarballs set this to "." so the
#                             # extracted bundle's binaries get used.
#   2. target/release/*       # output of `cargo build --release`
#   3. cargo build --release  # fresh build (skipped if SKIP_BUILD=1)
#
# Override targets:
#   PREFIX=/usr/local        ./scripts/install.sh   # install to /usr/local/bin
#   PYRE_CONFIG_DIR=...      ./scripts/install.sh   # use a different config dir
#   SKIP_BUILD=1             ./scripts/install.sh   # reuse existing target/release/*
#   PYRE_BIN=./bundle        ./scripts/install.sh --upgrade   # release-tarball flow
#
# Inside a release tarball:
#   tar xzf pyre-0.1.0-aarch64-apple-darwin.tar.gz
#   cd pyre-0.1.0-aarch64-apple-darwin
#   PYRE_BIN=. ./scripts/install.sh           # full install for a new user
#   PYRE_BIN=. ./scripts/install.sh --upgrade # binary-only for an existing user

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,40p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
CONFIG_DIR="${PYRE_CONFIG_DIR:-$HOME/.pyre}"

BINS=(pyre pyred pyre-ai)

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Locate or build the binaries. Priority: PYRE_BIN → existing
# target/release/* → fresh cargo build (unless SKIP_BUILD=1).
SOURCE_DIR=""
if [[ -n "${PYRE_BIN:-}" ]]; then
    # PYRE_BIN can be a directory containing the binaries (release-
    # tarball flow) or a path to the GUI binary itself. Accept both.
    if [[ -d "$PYRE_BIN" ]]; then
        SOURCE_DIR="$PYRE_BIN"
    elif [[ -x "$PYRE_BIN" ]]; then
        SOURCE_DIR="$(dirname "$PYRE_BIN")"
    else
        warn "PYRE_BIN=$PYRE_BIN — not a dir or executable file"
        exit 1
    fi
    for b in "${BINS[@]}"; do
        if [[ ! -x "$SOURCE_DIR/$b" ]]; then
            warn "PYRE_BIN dir is missing $b — was the tarball extracted intact?"
            exit 1
        fi
    done
    info "using prebuilt binaries from $SOURCE_DIR"
elif [[ "${SKIP_BUILD:-0}" == "1" ]]; then
    for b in "${BINS[@]}"; do
        if [[ ! -x "target/release/$b" ]]; then
            warn "SKIP_BUILD=1 but target/release/$b missing"
            exit 1
        fi
    done
    SOURCE_DIR="target/release"
    info "SKIP_BUILD=1 — reusing target/release/{pyre,pyred,pyre-ai}"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass PYRE_BIN=<dir-with-binaries> to skip the build step"
        exit 1
    fi
    info "building release binaries (this can take a couple of minutes)…"
    cargo build --release --workspace
    SOURCE_DIR="target/release"
    ok "built target/release/{pyre,pyred,pyre-ai}"
fi
for b in "${BINS[@]}"; do
    if [[ ! -x "$SOURCE_DIR/$b" ]]; then
        warn "binary not found at $SOURCE_DIR/$b"
        exit 1
    fi
done

# 2. Install binaries.
mkdir -p "$BIN_DIR"
for b in "${BINS[@]}"; do
    install -m 755 "$SOURCE_DIR/$b" "$BIN_DIR/$b"
    ok "installed $BIN_DIR/$b"
done

# 2a. Smoke-test the freshly-installed pyre. `--version` is cheap.
if version_out="$("$BIN_DIR/pyre" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/pyre --version\` did not run cleanly"
fi

# 2b. macOS-only: build & install Pyre.app so the Dock / Launchpad /
# Cmd-Tab show the real pyre icon. The .app is a thin shim around
# the binary we just installed, so updates flow through automatically.
maybe_install_macapp() {
    if [[ "${PYRE_SKIP_MACAPP:-0}" == "1" ]]; then
        info "PYRE_SKIP_MACAPP=1 — skipping Pyre.app build"
        return
    fi
    if [[ "$(uname -s)" != "Darwin" ]]; then return; fi
    if [[ ! -x "$REPO_ROOT/scripts/macapp.sh" ]]; then return; fi
    if [[ ! -f "$REPO_ROOT/assets/pyre.icns" ]]; then
        info "no assets/pyre.icns in tree — skipping Pyre.app build"
        info "(rebuild it with \`iconutil -c icns assets/pyre.iconset -o assets/pyre.icns\`)"
        return
    fi
    info "building Pyre.app for the Dock + Launchpad…"
    if "$REPO_ROOT/scripts/macapp.sh" --install >/dev/null 2>&1; then
        ok "installed /Applications/Pyre.app (drag onto Dock to pin)"
    else
        warn "Pyre.app build/install failed — pyre still works from CLI"
        warn "(run \`./scripts/macapp.sh\` directly for the error)"
    fi
}

# 3. Upgrade mode stops here — leave config alone (but still refresh
# the Mac .app so its shim points at the new binary).
if [[ "$MODE" == "upgrade" ]]; then
    maybe_install_macapp
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
    echo
    bold "pyre upgraded."
    exit 0
fi

# 4. Seed config dir (empty by default — pyre falls back to baked-in
# defaults when config.toml is missing, so we just create the dir
# and leave a stub the user can edit).
mkdir -p "$CONFIG_DIR" "$CONFIG_DIR/ai_history"
ok "ensured $CONFIG_DIR exists"

CONFIG_FILE="$CONFIG_DIR/config.toml"
if [[ -f "$CONFIG_FILE" ]]; then
    info "$CONFIG_FILE already exists — leaving it alone"
else
    cat > "$CONFIG_FILE" <<EOF
# pyre configuration. Every section is optional — missing fields
# fall back to baked-in defaults. See docs/USER_GUIDE.md for the
# full reference.

[font]
size        = 14.0
line_height = 18.0

[theme]
preset      = "dracula"
bg_opacity  = 0.92

[window]
decorations = true
maximized   = false

[cursor]
blink_ms = 500

[ai]
default = "ollama"

[ai.providers.ollama]
kind  = "ollama"
url   = "http://localhost:11434"
# model = "llama3.2"   # omit to auto-detect from \`ollama list\`

# Uncomment to wire up paid providers:
#
# [ai.providers.claude]
# kind        = "anthropic"
# api_key_env = "ANTHROPIC_API_KEY"
# model       = "claude-sonnet-4-6"
#
# [ai.providers.gpt]
# kind        = "openai"
# api_key_env = "OPENAI_API_KEY"
# model       = "gpt-4o"
EOF
    ok "wrote default config to $CONFIG_FILE"
fi

# 4b. Build & install Pyre.app (macOS only — silently no-ops elsewhere).
maybe_install_macapp

# 5. Tell the user what to do next.
echo
bold "pyre installed."
echo

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        warn "$BIN_DIR is not on your PATH. Add it:"
        echo "    export PATH=\"$BIN_DIR:\$PATH\""
        echo
        ;;
esac

cat <<EOF
Next steps:

  - Try it:                 pyre
  - Edit your config:       \$EDITOR $CONFIG_FILE
  - Optional helpers (auto-detected):
      fd · rg               — \`⌘p\` / \`⌘f\` finder backends
      ollama                — local AI sidecar (\`⌘i\` inside pyre)
      chafa · ffmpeg        — non-image previews in TUI file managers
                              like yazi
      delta · gtrash        — copy-mode \`d\` / \`t\` actions

Layout under $CONFIG_DIR:
  config.toml          live config (loaded on every launch)
  state.redb           session layouts + replay ring buffers
  ai_history/          per-session JSONL chat logs (created on use)
  last_session         name of the most-recently-attached session

Uninstall: rm $BIN_DIR/{pyre,pyred,pyre-ai}   (and $CONFIG_DIR for a clean slate)
EOF
