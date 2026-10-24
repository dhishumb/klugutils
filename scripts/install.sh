#!/usr/bin/env bash
# Hoarder install script.
#
# Hoarder is a private repo: clone it, run this, done. There are no
# release tarballs or CI builds — every machine builds its own binary.
#
# Two install modes:
#
#   default   Full install — build (or reuse) the release binary, install
#             it to ~/.local/bin, build /Applications/Hoarder.app (macOS),
#             make sure ~/.hoarder/ exists, print the first-run notes.
#             Safe to re-run.
#
#   --upgrade Binary + .app only, no first-run notes. If Hoarder is
#             running it is relaunched on the new build
#             (HOARDER_NO_RELAUNCH=1 to leave it alone). Use this after
#             a `git pull`.
#
# Sources for the binary (checked in order):
#
#   1. $HOARDER_BIN               # a prebuilt binary (or a dir containing one)
#   2. target/release/hoarder     # when SKIP_BUILD=1
#   3. cargo build --release      # the default
#
# Knobs:
#   PREFIX=/usr/local       ./scripts/install.sh   # binary into /usr/local/bin
#   SKIP_BUILD=1            ./scripts/install.sh   # reuse target/release/hoarder
#   HOARDER_SKIP_MACAPP=1   ./scripts/install.sh   # binary only, no Hoarder.app
#   HOARDER_SKIP_CODESIGN=1 ./scripts/install.sh   # don't create/use the local
#                                                  # signing cert (see codesign-lib.sh)
#   HOARDER_NO_RELAUNCH=1   ./scripts/install.sh --upgrade   # keep the old one running
#
# On macOS the binary and the .app are signed with a local self-signed
# certificate ("hoarder-codesign", created on first run with one password
# prompt) so the Accessibility grant and saved Secrets survive upgrades.

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,37p' "$0" | sed 's/^# \{0,1\}//'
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
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DATA_DIR="$HOME/.hoarder"
APP="/Applications/Hoarder.app"
IS_MAC=0; [[ "$(uname -s)" == "Darwin" ]] && IS_MAC=1

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 0. Is Hoarder running right now? Remember so we can relaunch it at the end.
WAS_RUNNING=0
if pgrep -x hoarder >/dev/null 2>&1; then WAS_RUNNING=1; fi

# 1. Locate or build the binary.
SOURCE_BIN=""
if [[ -n "${HOARDER_BIN:-}" ]]; then
    if [[ -d "$HOARDER_BIN" && -x "$HOARDER_BIN/hoarder" ]]; then
        SOURCE_BIN="$HOARDER_BIN/hoarder"
    elif [[ -x "$HOARDER_BIN" ]]; then
        SOURCE_BIN="$HOARDER_BIN"
    else
        warn "HOARDER_BIN=$HOARDER_BIN — not an executable or a directory containing hoarder"
        exit 1
    fi
    info "using prebuilt binary $SOURCE_BIN"
elif [[ "${SKIP_BUILD:-0}" == "1" ]]; then
    SOURCE_BIN="target/release/hoarder"
    if [[ ! -x "$SOURCE_BIN" ]]; then
        warn "SKIP_BUILD=1 but $SOURCE_BIN is missing"
        exit 1
    fi
    info "SKIP_BUILD=1 — reusing $SOURCE_BIN"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass HOARDER_BIN=<path-to-hoarder> to skip the build step"
        exit 1
    fi
    info "building release binary (the first build takes a few minutes)…"
    cargo build --release --locked
    SOURCE_BIN="target/release/hoarder"
    ok "built $SOURCE_BIN"
fi
if [[ ! -x "$SOURCE_BIN" ]]; then
    warn "binary not found at $SOURCE_BIN"
    exit 1
fi

# 2. Install the binary.
mkdir -p "$BIN_DIR"
install -m 755 "$SOURCE_BIN" "$BIN_DIR/hoarder"
ok "installed $BIN_DIR/hoarder"

# 2a. Retire the 1.0.x install location. The old install.sh used
# `cargo install`, which drops the binary in ~/.cargo/bin — usually
# earlier on PATH than ~/.local/bin, so the stale copy would win.
if [[ -x "$HOME/.cargo/bin/hoarder" ]]; then
    if cargo uninstall hoarder >/dev/null 2>&1 || rm -f "$HOME/.cargo/bin/hoarder"; then
        info "removed the 1.0.x ~/.cargo/bin/hoarder (now $BIN_DIR/hoarder)"
    fi
fi

# 2b. macOS: sign the loose binary with the stable identity too, so
# `hoarder &` from a terminal gets the same grants as the .app.
if [[ "$IS_MAC" == "1" ]]; then
    sign_for_tcc "$BIN_DIR/hoarder" || true
fi

# 3. Smoke test — `--version` returns before any UI / clipboard / ~/.hoarder work.
if version_out="$("$BIN_DIR/hoarder" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/hoarder --version\` did not run cleanly"
fi

# 3a. The one we installed has to be the one `hoarder` resolves to.
if resolved="$(command -v hoarder 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/hoarder" ]]; then
    echo
    warn "\`hoarder\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/hoarder"
    warn "Put $BIN_DIR earlier in PATH, or remove the other copy."
fi

# 4. macOS: Hoarder.app in /Applications (no Dock-icon flash, Spotlight,
#    Login Items). The bundle carries its own copy of the binary — unlike
#    a shim, that keeps a single code identity for Keychain/TCC purposes.
install_macapp() {
    if [[ "$IS_MAC" != "1" ]]; then return; fi
    if [[ "${HOARDER_SKIP_MACAPP:-0}" == "1" ]]; then
        info "HOARDER_SKIP_MACAPP=1 — skipping Hoarder.app"
        return
    fi
    info "building ${APP}…"
    if HOARDER_BIN="$BIN_DIR/hoarder" "$REPO_ROOT/scripts/bundle-app.sh" --install >/dev/null; then
        ok "installed $APP"
    else
        warn "Hoarder.app build failed — \`hoarder &\` still works from a terminal"
        warn "(run ./scripts/bundle-app.sh directly to see the error)"
    fi
}
install_macapp

# 5. Relaunch a running instance on the new build. The old process would
#    otherwise keep running old code — and hold the single-instance lock,
#    so a `hoarder` typed later would just exit.
relaunch_running_app() {
    if [[ "$WAS_RUNNING" != "1" ]]; then return; fi
    if [[ -n "${HOARDER_NO_RELAUNCH:-}" ]]; then
        info "HOARDER_NO_RELAUNCH=1 — the running Hoarder keeps the old build until you run: hoarder daemon restart"
        return
    fi
    echo
    bold "Relaunching Hoarder on the new build…"
    pkill -TERM -x hoarder 2>/dev/null || true
    for _ in $(seq 1 40); do
        pgrep -x hoarder >/dev/null 2>&1 || break
        sleep 0.25
    done
    if pgrep -x hoarder >/dev/null 2>&1; then
        pkill -KILL -x hoarder 2>/dev/null || true
        sleep 0.5
    fi
    # 2.9.0+: opening the bare .app opens the Settings window, so name the
    # daemon role explicitly.
    if [[ "$IS_MAC" == "1" && -d "$APP" && "${HOARDER_SKIP_MACAPP:-0}" != "1" ]]; then
        open -a "$APP" --args daemon && ok "relaunched $APP (daemon)"
    else
        nohup "$BIN_DIR/hoarder" daemon >/dev/null 2>&1 &
        disown 2>/dev/null || true
        ok "relaunched $BIN_DIR/hoarder in the background"
    fi
}

path_hint() {
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
}

# 6. Upgrade mode stops here.
if [[ "$MODE" == "upgrade" ]]; then
    path_hint
    echo
    bold "Hoarder upgraded."
    relaunch_running_app
    exit 0
fi

# 7. Full install: ensure the data dir exists (the app creates its files on
#    first run — config.json, encrypted history, the .key — so nothing to seed).
mkdir -p "$DATA_DIR"
ok "ensured $DATA_DIR exists"

echo
bold "Hoarder installed."
path_hint

if [[ "$IS_MAC" == "1" ]]; then
    LAUNCH="hoarder daemon install   (starts it now, at login, and after a crash)"
else
    LAUNCH="hoarder daemon &"
fi

cat <<EOF

Next steps:

  - Start it:               $LAUNCH
  - First paste:            the first ⏎ on a row makes macOS ask for
                            Accessibility permission (System Settings →
                            Privacy & Security → Accessibility). Grant it
                            once; it persists across upgrades.
  - Open the panel:         ⌃⇧v  (or: hoarder show)
  - Settings:               Spotlight → Hoarder, hoarder settings, or ⌃, in the panel
  - Launch at login:        Settings → General → "Launch at login" (= hoarder daemon install)
  - Stop:                   hoarder daemon stop, or Settings → Daemon → Quit daemon

Keybinds (full reference: docs/USER_GUIDE.md):
  ⌃⇧v        toggle panel          ⌃⇧1..9   paste slot N directly
  ↑↓ / ⏎     select / paste        Tab      all → pinned → secrets
  ⌃p         pin / unpin           ⌃e       save selected as a Secret
  ⌃⌫         delete selected secret

Layout under $DATA_DIR (created on first run):
  config.json      settings (plaintext)
  history.json     recent clipboard items      (encrypted)
  permanent.json   pinned items                (encrypted)
  secrets.json     labels of keychain Secrets  (encrypted; values are in the macOS Keychain)
  .key             the encryption key, mode 0600
  hoarder.lock     single-instance lock

Upgrade:   git pull && ./scripts/install.sh --upgrade
Uninstall: ./scripts/uninstall.sh
EOF
relaunch_running_app
