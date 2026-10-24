#!/usr/bin/env bash
# Pluck install script.
#
# Pluck is a private repo: clone it, run this, done. There are no
# release tarballs or CI builds — every machine builds its own binary.
#
# Two install modes:
#
#   default   Full install — build (or reuse) the release binary, build
#             and sign /Applications/Pluck.app, link ~/.local/bin/pluck to
#             the binary inside it, retire a pre-3.0 Hoarder install,
#             install and start the LaunchAgent (pluck daemon install),
#             check that the daemon answers, print the first-run notes.
#             Safe to re-run.
#
#   --upgrade The same without the first-run notes; a daemon already
#             supervised by launchd is restarted on the new build
#             (pluck daemon restart; PLUCK_NO_RELAUNCH=1 leaves it on the
#             old build until you restart it). Use this after a `git pull`.
#
# Sources for the binary (checked in order):
#
#   1. $PLUCK_BIN                 # a prebuilt binary (or a dir containing one)
#   2. target/release/pluck       # when SKIP_BUILD=1
#   3. cargo build --release      # the default
#
# Knobs:
#   PREFIX=/usr/local       ./scripts/install.sh   # link into /usr/local/bin
#   SKIP_BUILD=1            ./scripts/install.sh   # reuse target/release/pluck
#   PLUCK_SKIP_MACAPP=1     ./scripts/install.sh   # no Pluck.app: copy the bare
#                                                  # binary to $PREFIX/bin, no agent
#   PLUCK_SKIP_CODESIGN=1   ./scripts/install.sh   # don't create/use the local
#                                                  # signing cert (see codesign-lib.sh)
#   PLUCK_NO_RELAUNCH=1     ./scripts/install.sh --upgrade   # keep the old one running
#
# On macOS the .app is signed with a local self-signed certificate
# ("hoarder-codesign", the pre-3.0 one; created on first run with one
# password prompt) so the Accessibility grant and saved Secrets survive
# upgrades. ~/.local/bin/pluck is a symlink to the bundle's binary: one
# binary, one code identity, and the CLI and the daemon can never be on
# different versions.

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,42p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

# The names (src/brand.rs has the same ones).
APP_NAME="Pluck"
CLI="pluck"
AGENT_LABEL="com.dhishumb.pluck"
DATA_DIR="$HOME/.pluck"
# The pre-3.0 install, retired below (its data dir is left for the daemon
# to migrate from, and kept).
OLD_NAME="Hoarder"
OLD_CLI="hoarder"
OLD_LABEL="Hoarder"
OLD_DATA_DIR="$HOME/.hoarder"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP="/Applications/${APP_NAME}.app"
APP_BIN="$APP/Contents/MacOS/$CLI"
IS_MAC=0; [[ "$(uname -s)" == "Darwin" ]] && IS_MAC=1
USE_APP=0; [[ "$IS_MAC" == "1" && "${PLUCK_SKIP_MACAPP:-0}" != "1" ]] && USE_APP=1
UID_NUM="$(id -u)"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Locate or build the binary.
SOURCE_BIN=""
if [[ -n "${PLUCK_BIN:-}" ]]; then
    if [[ -d "$PLUCK_BIN" && -x "$PLUCK_BIN/$CLI" ]]; then
        SOURCE_BIN="$PLUCK_BIN/$CLI"
    elif [[ -x "$PLUCK_BIN" ]]; then
        SOURCE_BIN="$PLUCK_BIN"
    else
        warn "PLUCK_BIN=$PLUCK_BIN — not an executable or a directory containing $CLI"
        exit 1
    fi
    info "using prebuilt binary $SOURCE_BIN"
elif [[ "${SKIP_BUILD:-0}" == "1" ]]; then
    SOURCE_BIN="target/release/$CLI"
    if [[ ! -x "$SOURCE_BIN" ]]; then
        warn "SKIP_BUILD=1 but $SOURCE_BIN is missing"
        exit 1
    fi
    info "SKIP_BUILD=1 — reusing $SOURCE_BIN"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass PLUCK_BIN=<path-to-$CLI> to skip the build step"
        exit 1
    fi
    info "building release binary (the first build takes a few minutes)…"
    cargo build --release --locked
    SOURCE_BIN="target/release/$CLI"
    ok "built $SOURCE_BIN"
fi
if [[ ! -x "$SOURCE_BIN" ]]; then
    warn "binary not found at $SOURCE_BIN"
    exit 1
fi

# 2. macOS: assemble and sign /Applications/Pluck.app, link the CLI to the
#    binary inside it. Elsewhere (or with PLUCK_SKIP_MACAPP=1): copy the
#    bare binary.
mkdir -p "$BIN_DIR"
if [[ "$USE_APP" == "1" ]]; then
    info "building ${APP}…"
    if ! PLUCK_BIN="$REPO_ROOT/$SOURCE_BIN" "$REPO_ROOT/scripts/bundle-app.sh" --install >/dev/null; then
        warn "${APP_NAME}.app build failed (run ./scripts/bundle-app.sh directly to see the error)"
        exit 1
    fi
    ok "installed $APP"
    if [[ -e "$BIN_DIR/$CLI" && ! -L "$BIN_DIR/$CLI" ]]; then
        rm -f "$BIN_DIR/$CLI"
    fi
    ln -sfn "$APP_BIN" "$BIN_DIR/$CLI"
    ok "linked $BIN_DIR/$CLI → $APP_BIN"
    CLI_BIN="$APP_BIN"
else
    rm -f "$BIN_DIR/$CLI"
    install -m 755 "$SOURCE_BIN" "$BIN_DIR/$CLI"
    if [[ "$IS_MAC" == "1" ]]; then sign_for_tcc "$BIN_DIR/$CLI" || true; fi
    ok "installed $BIN_DIR/$CLI"
    CLI_BIN="$BIN_DIR/$CLI"
fi

# 3. Smoke test — `--version` returns before any UI / clipboard / data dir work.
if version_out="$("$CLI_BIN" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$CLI_BIN --version\` did not run cleanly"
    exit 1
fi

# 3a. The one we installed has to be the one `pluck` resolves to.
if resolved="$(command -v "$CLI" 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/$CLI" ]]; then
    echo
    warn "\`$CLI\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/$CLI"
    warn "Put $BIN_DIR earlier in PATH, or remove the other copy."
fi

# 4. Retire a pre-3.0 Hoarder: its LaunchAgent (KeepAlive would restart
#    it), its process, its plist and its CLI. /Applications/Hoarder.app and
#    ~/.hoarder stay: the data is migrated by the Pluck daemon on its first
#    start, and the old bundle is a fallback (scripts/uninstall.sh --purge
#    removes both).
retire_old_app() {
    if [[ "$IS_MAC" != "1" ]]; then return; fi
    local did=0
    if launchctl bootout "gui/$UID_NUM/$OLD_LABEL" >/dev/null 2>&1; then
        info "unloaded the $OLD_NAME LaunchAgent"; did=1
    fi
    if pgrep -x "$OLD_CLI" >/dev/null 2>&1; then
        info "stopping the running ${OLD_NAME}…"
        pkill -TERM -x "$OLD_CLI" 2>/dev/null || true
        for _ in $(seq 1 20); do
            pgrep -x "$OLD_CLI" >/dev/null 2>&1 || break
            sleep 0.25
        done
        pkill -KILL -x "$OLD_CLI" 2>/dev/null || true
        did=1
    fi
    local f
    for f in "$HOME/Library/LaunchAgents/${OLD_LABEL}.plist" "$BIN_DIR/$OLD_CLI"; do
        if [[ -e "$f" || -L "$f" ]]; then
            rm -f "$f" && info "removed $f"; did=1
        fi
    done
    if [[ "$did" == "1" ]]; then
        ok "retired $OLD_NAME (kept /Applications/${OLD_NAME}.app and $OLD_DATA_DIR)"
    fi
}
retire_old_app

# 5. The daemon: install the LaunchAgent (writes
#    ~/Library/LaunchAgents/com.dhishumb.pluck.plist and loads it; KeepAlive
#    restarts it after a crash) or, on --upgrade, restart the supervised one.
PLIST="$HOME/Library/LaunchAgents/${AGENT_LABEL}.plist"
start_daemon() {
    if [[ "$USE_APP" != "1" ]]; then
        info "no ${APP_NAME}.app: start the daemon yourself ($CLI daemon &)"
        return 1
    fi
    if [[ "$MODE" == "upgrade" && -f "$PLIST" ]]; then
        if [[ -n "${PLUCK_NO_RELAUNCH:-}" ]]; then
            info "PLUCK_NO_RELAUNCH=1 — the daemon keeps the old build until: $CLI daemon restart"
            return 0
        fi
        "$CLI_BIN" daemon restart || warn "$CLI daemon restart failed"
    else
        "$CLI_BIN" daemon install || { warn "$CLI daemon install failed"; return 1; }
        # bootstrap + RunAtLoad starts it; kickstart is a no-op if it runs.
        "$CLI_BIN" daemon start >/dev/null || true
    fi
}

# 6. Smoke test the daemon: up to 10 s for `pluck status` to say running.
check_daemon() {
    local out=""
    for _ in $(seq 1 40); do
        out="$("$CLI_BIN" status 2>&1 || true)"
        if [[ "$(printf '%s\n' "$out" | head -1)" == "running" ]]; then
            ok "daemon running:"
            printf '%s\n' "$out" | sed 's/^/    /'
            return 0
        fi
        sleep 0.25
    done
    warn "the daemon is not answering after 10 s. \`$CLI status\` says:"
    printf '%s\n' "$out" | sed 's/^/    /' >&2
    warn "log: $DATA_DIR/pluck.log (and $DATA_DIR/launchd.log)"
    return 1
}

DAEMON_OK=0
if start_daemon && check_daemon; then DAEMON_OK=1; fi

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

if [[ "$MODE" == "upgrade" ]]; then
    path_hint
    echo
    bold "${APP_NAME} upgraded."
    [[ "$DAEMON_OK" == "1" || "$USE_APP" != "1" ]] || exit 1
    exit 0
fi

echo
bold "${APP_NAME} installed."
path_hint

MIGRATED=""
if [[ -f "$OLD_DATA_DIR/MIGRATED-TO-PLUCK" ]]; then
    MIGRATED="
From ${OLD_NAME}: history, pins, secrets and settings were copied from
$OLD_DATA_DIR into $DATA_DIR (see $OLD_DATA_DIR/MIGRATED-TO-PLUCK). Each
secret's value moves to the \"${APP_NAME}\" keychain service the first time
you paste it; macOS may ask once whether ${APP_NAME} may read the old entry.
"
fi

cat <<EOF
${MIGRATED}
First run:

  - Open the panel:         ⌃⇧v  (or: $CLI show)
  - Command line:           $CLI --help   (copy / paste / ls / rm / pin / clear / status)
  - Accessibility:          ${APP_NAME} has a new bundle id, so macOS asks again:
                            the prompt appears when the daemon starts or on the
                            first paste (System Settings → Privacy & Security →
                            Accessibility → ${APP_NAME}). Until then a picked item
                            goes to the clipboard and you press ⌘v.
  - Settings:               Spotlight → ${APP_NAME}, or: $CLI settings  (⌃, in the panel)
  - Daemon:                 $CLI status · $CLI daemon restart · $CLI daemon stop
                            (launchd starts it at login and after a crash)

Keybinds (full reference: docs/USER_GUIDE.md):
  ⌃⇧v        toggle panel          ⌃⇧1..9   paste slot N directly
  ↑↓ / ⏎     select / paste        Tab      all → pinned → secrets
  ⌃p         pin / unpin           ⌃e       save selected as a Secret
  ⌃l         name an item          ⌃⌫       delete selected

Data under $DATA_DIR:
  config.json      settings (plaintext)
  items.json       history and pinned items    (encrypted)
  blobs/           image items                 (encrypted)
  secrets.json     labels of keychain Secrets  (encrypted; values are in the macOS Keychain)
  .key             the encryption key, mode 0600
  pluck.log        the daemon's log;  pluck.sock  the CLI socket

Upgrade:   git pull && ./scripts/install.sh --upgrade
Uninstall: ./scripts/uninstall.sh   (--purge also deletes the data)
EOF
[[ "$DAEMON_OK" == "1" || "$USE_APP" != "1" ]] || exit 1
