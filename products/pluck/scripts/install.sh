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
#             the binary inside it, install and start the LaunchAgent
#             (pluck daemon install), check that the daemon answers, print
#             the first-run notes. Safe to re-run.
#
#   --upgrade The same without the first-run notes; a daemon already
#             supervised by launchd is restarted on the new build
#             (pluck daemon restart; PLUCK_NO_RELAUNCH=1 leaves it on the
#             old build until you restart it). Use this after a `git pull`.
#
# An upgrade never leaves the running Pluck worse off (3.17.1; the
# safe-upgrade rule of docs/plans/security-baseline.md). Every rebuild is
# a new binary to the Keychain, so, in order:
#
#   1. the new build is staged (dist/Pluck.app) and signed;
#   2. `<staged> pluck store unlock` runs in the foreground: macOS asks
#      once whether the new build may use Pluck's store key (choose Always
#      Allow; it asks for your login password). On Deny or any failure the
#      install stops here: the running daemon and the installed app are
#      untouched, and it says why;
#   3. `<staged> pluck store backup pre-<version>`: an encrypted copy of
#      the data files in ~/.pluck/backup/pre-<version>/ (0700/0600; the
#      newest two kept);
#   4. the installed app is kept as /Applications/Pluck.app.prev (the
#      bare binary as pluck.prev);
#   5. the new one goes in and the daemon restarts on it;
#   6. `pluck doctor --json` checks the daemon runs the new version with
#      its store open and the same counts as before (pinned items,
#      Secrets, notes; history may only grow);
#   7. if not, Pluck.app.prev goes back, the daemon restarts on it, and
#      the install says why (exit 1).
#
# Both modes remove a pre-3.0 Hoarder install completely (scripts/
# hoarder-lib.sh lists what 1.0 … 2.9 left behind): it is stopped and its
# LaunchAgent, login item and CLI go before the daemon starts; once the
# Pluck daemon has copied ~/.hoarder into ~/.pluck and `pluck migrate` has
# moved the Secret values to the "Pluck" keychain service, Hoarder.app,
# ~/.hoarder, the old Keychain entries, the "hoarder-codesign" certificate
# and macOS's caches for the old bundle id are deleted. Nothing of the
# data goes until the migration marker says it all moved.
#
# Sources for the binary (checked in order):
#
#   1. $PLUCK_BIN                 # a prebuilt binary (or a dir containing one)
#   2. target/release/pluck       # when SKIP_BUILD=1
#   3. cargo build --release      # the default
#
# Build it, install it, keep nothing else: after a successful install
# from target/ (2 or 3) the build is deleted (cargo clean; ~22 GB) and so
# is dist/Pluck.app, the bundle's staging copy. ~/.local/bin/pluck links
# into /Applications/Pluck.app, so neither is needed. A prebuilt
# $PLUCK_BIN leaves target/ alone.
#
# Knobs:
#   PREFIX=/usr/local       ./scripts/install.sh   # link into /usr/local/bin
#   SKIP_BUILD=1            ./scripts/install.sh   # reuse target/release/pluck
#   KEEP_BUILD=1            ./scripts/install.sh   # keep target/ and dist/ (iterating)
#   PLUCK_SKIP_MACAPP=1     ./scripts/install.sh   # no Pluck.app: copy the bare
#                                                  # binary to $PREFIX/bin, no agent
#   PLUCK_SKIP_CODESIGN=1   ./scripts/install.sh   # don't create/use the local
#                                                  # signing cert (see codesign-lib.sh)
#   PLUCK_NO_RELAUNCH=1     ./scripts/install.sh --upgrade   # keep the old one running
#   PLUCK_KEEP_HOARDER=1    ./scripts/install.sh   # stop Hoarder but delete none of
#                                                  # its files, data, keychain items
#   PLUCK_APP_DIR=<dir>     ./scripts/install.sh   # where Pluck.app goes (default
#                                                  # /Applications; scratch tests)
#
# On macOS the .app is signed with a local self-signed certificate
# ("pluck-codesign"; created on first run with one password prompt) so
# the Accessibility grant and saved Secrets survive upgrades. ~/.local/bin/pluck is a symlink to the bundle's binary: one
# binary, one code identity, and the CLI and the daemon can never be on
# different versions.

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,83p' "$0" | sed 's/^# \{0,1\}//'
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
DATA_DIR="${PLUCK_HOME:-$HOME/.pluck}"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
# shellcheck source=scripts/codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
APP="${PLUCK_APP_DIR:-/Applications}/${APP_NAME}.app"
APP_PREV="${APP}.prev"
APP_BIN="$APP/Contents/MacOS/$CLI"
IS_MAC=0; [[ "$(uname -s)" == "Darwin" ]] && IS_MAC=1
USE_APP=0; [[ "$IS_MAC" == "1" && "${PLUCK_SKIP_MACAPP:-0}" != "1" ]] && USE_APP=1
UID_NUM="$(id -u)"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# The pre-3.0 install (OLD_* names, hoarder_* functions).
# shellcheck source=scripts/hoarder-lib.sh
source "$REPO_ROOT/scripts/hoarder-lib.sh"

# 1. Locate or build the binary.
SOURCE_BIN=""
OWN_BUILD=0   # 1: SOURCE_BIN is in target/, deleted after a successful install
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
        warn "SKIP_BUILD=1 but there is no build to reuse ($SOURCE_BIN is missing):"
        warn "an install deletes it afterwards unless KEEP_BUILD=1. Run without SKIP_BUILD=1."
        exit 1
    fi
    OWN_BUILD=1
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
    OWN_BUILD=1
    ok "built $SOURCE_BIN"
fi
if [[ ! -x "$SOURCE_BIN" ]]; then
    warn "binary not found at $SOURCE_BIN"
    exit 1
fi
# Absolute from here on (a PLUCK_BIN may be either).
case "$SOURCE_BIN" in /*) ;; *) SOURCE_BIN="$REPO_ROOT/$SOURCE_BIN" ;; esac

# 2. Stage and sign the new build, prove it can read the store key (the
#    one Keychain prompt), back the data up, keep the installed build as
#    .prev, then swap. Nothing installed or running changes until the key
#    is proved (see the top of this file).
mkdir -p "$BIN_DIR"
abort() {
    warn "$*"
    warn "nothing was changed: the running daemon and the installed ${APP_NAME} are as they were"
    warn "(the new build is kept for a retry: dist/${APP_NAME}.app or $BIN_DIR/.${CLI}.new)"
    exit 1
}
if [[ "$USE_APP" == "1" ]]; then
    info "building and signing the new ${APP_NAME}.app (staged in dist/)…"
    # No --install: the staged bundle goes in only after the key check.
    if ! KEEP_BUILD=1 PLUCK_BIN="$SOURCE_BIN" "$REPO_ROOT/scripts/bundle-app.sh" >/dev/null; then
        warn "${APP_NAME}.app build failed (run ./scripts/bundle-app.sh directly to see the error)"
        exit 1
    fi
    STAGED="$REPO_ROOT/dist/${APP_NAME}.app"
    STAGED_BIN="$STAGED/Contents/MacOS/$CLI"
else
    STAGED="$BIN_DIR/.${CLI}.new"
    rm -f "$STAGED"
    install -m 755 "$SOURCE_BIN" "$STAGED"
    if [[ "$IS_MAC" == "1" ]]; then sign_for_tcc "$STAGED" || true; fi
    STAGED_BIN="$STAGED"
fi
if ! NEW_VERSION="$("$STAGED_BIN" --version 2>/dev/null | awk '{print $2}')" || [[ -z "$NEW_VERSION" ]]; then
    abort "the staged build does not run (\`$STAGED_BIN --version\`)"
fi
ok "staged ${APP_NAME} $NEW_VERSION"

# 2a. The one prompt, in the foreground, before anything is swapped.
echo
bold "macOS will ask once whether ${APP_NAME} $NEW_VERSION may use its store key:"
bold "choose Always Allow (it asks for your login password). Deny stops the install."
if ! "$STAGED_BIN" store unlock; then
    abort "the new build could not read the store key, so it was not installed"
fi

# 2b. What the running daemon has now, to check against after the swap.
BEFORE_JSON="$("$STAGED_BIN" doctor --json 2>/dev/null || true)"
json_at() { printf '%s' "$1" | /usr/bin/plutil -extract "$2" raw -o - - 2>/dev/null; }

# 2c. An encrypted copy of the data files (the newest two kept).
if [[ -d "$DATA_DIR" || -n "${PLUCK_HOME:-}" ]]; then
    if ! backup_out="$("$STAGED_BIN" store backup "pre-$NEW_VERSION" 2>&1)"; then
        abort "the backup failed: $backup_out"
    fi
    ok "$backup_out"
fi

# 2d. Keep the installed build, put the new one in.
if [[ "$USE_APP" == "1" ]]; then
    if [[ -d "$APP" ]]; then
        rm -rf "$APP_PREV"
        mv "$APP" "$APP_PREV"
        ok "kept the previous build as $APP_PREV"
    fi
    mkdir -p "$(dirname "$APP")"
    # ditto keeps the bundle byte for byte, so its cdhash is the one the
    # Keychain was just told about.
    ditto "$STAGED" "$APP"
    ok "installed $APP"
    if [[ -e "$BIN_DIR/$CLI" && ! -L "$BIN_DIR/$CLI" ]]; then
        rm -f "$BIN_DIR/$CLI"
    fi
    ln -sfn "$APP_BIN" "$BIN_DIR/$CLI"
    ok "linked $BIN_DIR/$CLI → $APP_BIN"
    CLI_BIN="$APP_BIN"
    PREV_BIN="$APP_PREV/Contents/MacOS/$CLI"
else
    if [[ -e "$BIN_DIR/$CLI" && ! -L "$BIN_DIR/$CLI" ]]; then
        mv -f "$BIN_DIR/$CLI" "$BIN_DIR/$CLI.prev"
        ok "kept the previous build as $BIN_DIR/$CLI.prev"
    else
        rm -f "$BIN_DIR/$CLI"
    fi
    mv "$STAGED" "$BIN_DIR/$CLI"
    ok "installed $BIN_DIR/$CLI"
    CLI_BIN="$BIN_DIR/$CLI"
    PREV_BIN="$BIN_DIR/$CLI.prev"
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

# 4. Retire a pre-3.0 Hoarder before the daemon starts: unload its
#    LaunchAgents (KeepAlive would restart it), stop it, remove the plists,
#    the 1.x login item and every copy of its CLI. A 1.0-era data folder
#    is copied to ~/.hoarder so the daemon's migration sees it. The rest
#    (app, data, keychain, certificate) goes in step 7, after the
#    migration has run.
if hoarder_present; then
    info "retiring the ${OLD_NAME} install…"
    hoarder_stop
    hoarder_remove_cli
    hoarder_seed_data_dir
fi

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

# 6a. The post-check: the store open, and (upgrade) the daemon on the new
#     version with the counts it had before. 7. Else the previous build
#     goes back. `pluck doctor --json` prints counts and state, never data.
post_check() {
    local after why=""
    after="$("$CLI_BIN" doctor --json 2>/dev/null || true)"
    # A first install with no daemon yet has no store key: nothing to open.
    if [[ "$(json_at "$after" store.open)" != "true" && "$(json_at "$after" store.line)" != "no store key yet"* ]]; then
        why="the new build cannot open the store: $(json_at "$after" store.line)"
    elif [[ "$USE_APP" == "1" && "$MODE" == "upgrade" && -z "${PLUCK_NO_RELAUNCH:-}" ]]; then
        local v; v="$(json_at "$after" daemon.version)"
        if [[ "$DAEMON_OK" != "1" ]]; then
            why="the daemon did not come back on the new build"
        elif [[ "$v" != "$NEW_VERSION" ]]; then
            why="the daemon runs ${v:-nothing}, not $NEW_VERSION"
        elif [[ "$(json_at "$after" daemon.store_open)" != "true" ]]; then
            why="the daemon's store did not open: $(json_at "$after" daemon.store_line)"
        elif [[ -n "$(json_at "$BEFORE_JSON" daemon.pid)" ]]; then
            local k b a
            for k in pinned secrets notes; do
                b="$(json_at "$BEFORE_JSON" "daemon.$k")"; a="$(json_at "$after" "daemon.$k")"
                if [[ -n "$b" && "$a" != "$b" ]]; then why="$k: $b before, ${a:-none} after"; break; fi
            done
            b="$(json_at "$BEFORE_JSON" daemon.items)"; a="$(json_at "$after" daemon.items)"
            if [[ -z "$why" && -n "$b" ]] && (( ${a:-0} < b )); then
                why="history: $b items before, ${a:-0} after"
            fi
        fi
    fi
    if [[ -z "$why" ]]; then
        ok "post-check: the store is open$( [[ -n "$(json_at "$after" daemon.pid)" ]] && printf ', the daemon runs %s, counts as before' "$(json_at "$after" daemon.version)")"
        return 0
    fi
    warn "post-check failed: $why"
    roll_back "$why"
}
roll_back() {
    if [[ ! -e "$PREV_BIN" ]]; then
        warn "there is no previous build to put back; the backup is in $DATA_DIR/backup/pre-$NEW_VERSION"
        exit 1
    fi
    if [[ "$USE_APP" == "1" ]]; then
        rm -rf "$APP"
        mv "$APP_PREV" "$APP"
    else
        mv -f "$PREV_BIN" "$BIN_DIR/$CLI"
    fi
    warn "put the previous build back ($("$CLI_BIN" --version 2>/dev/null || echo '?'))"
    if [[ "$USE_APP" == "1" ]]; then
        "$CLI_BIN" daemon restart >/dev/null 2>&1 || "$CLI_BIN" daemon start >/dev/null 2>&1 || true
        check_daemon || true
    fi
    warn "${APP_NAME} $NEW_VERSION was not kept: $1"
    warn "the data backup is in $DATA_DIR/backup/pre-$NEW_VERSION"
    exit 1
}
post_check

# 7. Delete what is left of Hoarder, now that the daemon has had its first
#    start (the ~/.hoarder → ~/.pluck copy runs then). Secret values are
#    moved to the "Pluck" keychain service first (`pluck migrate`; macOS
#    may ask once per Secret whether Pluck may read the old entry). The
#    data dir goes only when the marker says nothing was skipped, the old
#    keychain entries only when no Secret still points at them.
HOARDER_LEFT=""
retire_old_leftovers() {
    if [[ "$IS_MAC" != "1" ]] || ! hoarder_present; then return 0; fi
    if [[ -n "${PLUCK_KEEP_HOARDER:-}" ]]; then
        info "PLUCK_KEEP_HOARDER=1 — ${OLD_NAME}'s files, data and keychain entries kept"
        return 0
    fi
    if [[ "$DAEMON_OK" != "1" ]]; then
        HOARDER_LEFT="the daemon did not start, so nothing of ${OLD_NAME} was deleted yet"
        return 0
    fi
    local remaining=0 out
    if out="$("$CLI_BIN" migrate 2>&1)"; then
        remaining="$(printf '%s\n' "$out" | awk '/^remaining/ {print $2}')"
        local moved; moved="$(printf '%s\n' "$out" | awk '/^moved/ {print $2}')"
        if [[ "${moved:-0}" -gt 0 ]]; then ok "moved $moved Secret value(s) to the \"${APP_NAME}\" keychain service"; fi
    else
        warn "$CLI migrate failed: $out"
        remaining=unknown
    fi
    hoarder_remove_app
    if hoarder_migration_complete; then
        hoarder_remove_data
    else
        HOARDER_LEFT="$OLD_DATA_DIR kept: the migration has not run or skipped a file (see $OLD_MARKER)"
    fi
    if [[ "$remaining" == "0" ]]; then
        hoarder_purge_keychain
    else
        HOARDER_LEFT="${HOARDER_LEFT:+$HOARDER_LEFT; }$remaining Secret value(s) still under the \"$OLD_KEYCHAIN_SERVICE\" keychain service (run: $CLI migrate)"
    fi
    hoarder_remove_cert
    if [[ -z "$HOARDER_LEFT" ]] && ! hoarder_present; then
        ok "${OLD_NAME} is gone"
    elif [[ -n "$HOARDER_LEFT" ]]; then
        warn "${OLD_NAME}: $HOARDER_LEFT"
        warn "re-run ./scripts/install.sh --upgrade afterwards to finish removing it"
    fi
}
retire_old_leftovers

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

# 8. Build it, install it, keep nothing else: the app is in /Applications
#    and the CLI links into it, so the bundle's staging copy and (for a
#    build made here) target/ go, once the install worked.
clean_build() {
    if [[ "${KEEP_BUILD:-0}" == "1" ]]; then
        info "KEEP_BUILD=1 — keeping target/ and dist/"
        return 0
    fi
    if [[ "$DAEMON_OK" != "1" && "$USE_APP" == "1" ]]; then
        info "the daemon is not running, so the build is kept for a retry"
        return 0
    fi
    if [[ -d "$REPO_ROOT/dist/${APP_NAME}.app" ]]; then
        rm -rf "$REPO_ROOT/dist/${APP_NAME}.app"
        rmdir "$REPO_ROOT/dist" 2>/dev/null || true
        ok "removed dist/${APP_NAME}.app"
    fi
    if [[ "$OWN_BUILD" == "1" && -d "$REPO_ROOT/target" ]]; then
        info "removing the build (cargo clean; KEEP_BUILD=1 keeps it)…"
        cargo clean
    fi
}
clean_build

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
if [[ -n "$HOARDER_LEFT" ]]; then
    MIGRATED="
From ${OLD_NAME}: $HOARDER_LEFT.
"
elif grep -q "^migrate:" "$DATA_DIR/pluck.log" 2>/dev/null; then
    MIGRATED="
From ${OLD_NAME}: history, pins, secrets and settings were carried over
into $DATA_DIR and the ${OLD_NAME} install was removed.
"
fi

cat <<EOF
${MIGRATED}
First run:

  - Open the panel:         Ctrl+Shift+v  (or: $CLI show)
  - Launcher:               Ctrl+Shift+Space  (Clipboard, Notes, Processes, Tatami, Containers;
                            or: $CLI menu)
  - Processes:              Ctrl+Shift+p  (search, Enter sends TERM)
  - Notes:                  Ctrl+Shift+n  (label, Enter, type; Esc saves; or: $CLI note)
  - Tatami windows:         in the launcher when tatami is installed; Settings → Hotkeys
                            → Show Tatami windows sets a hotkey (off by default)
                            Scripts:  ls | $CLI menu   prints the line you pick
  - Containers:             in the launcher when Podman or Docker is installed: Enter opens
                            a shell inside one, Ctrl+l its logs, Ctrl+s stops, Ctrl+a shows all
  - Command line:           $CLI --help   (copy / paste / ls / rm / pin / clear / status)
  - Accessibility:          ${APP_NAME} has a new bundle id, so macOS asks again:
                            the prompt appears when the daemon starts or on the
                            first paste (System Settings → Privacy & Security →
                            Accessibility → ${APP_NAME}). Until then a picked item
                            goes to the clipboard and you press Cmd+v.
  - Settings:               Spotlight → ${APP_NAME}, or: $CLI settings  (Ctrl+, in the panel)
  - Daemon:                 $CLI status · $CLI daemon restart · $CLI daemon stop
                            (launchd starts it at login and after a crash)

Keybinds (full reference: docs/USER_GUIDE.md):
  Ctrl+Shift+v       toggle panel           Ctrl+Shift+1..9   paste slot N directly
  Ctrl+Shift+Space   launcher               Ctrl+Shift+p      processes
  Ctrl+Shift+n       new note               Ctrl+Enter        save note / paste a note
  Up/Down, Enter     select / paste         Tab               text > media > pinned > secrets
  Ctrl+p             pin / unpin            Ctrl+s            save selected as a Secret
  Ctrl+n             name an item           Ctrl+Backspace    delete selected
  Enter / Right      open a source          Left / Esc        back / close

Data under $DATA_DIR:
  config.json      settings (plaintext)
  items.json       history and pinned items    (encrypted)
  blobs/           image items                 (encrypted)
  secrets.json     labels of keychain Secrets  (encrypted; values are in the macOS Keychain)
  notes.json       your notes                  (encrypted)
  db-key.age       the data key sealed to your recovery key (pluck recovery create)
  (the data key itself is in the macOS Keychain: dev.dhishumb.pluck / db-key)
  pluck.log        the daemon's log;  pluck.sock  the CLI socket

Upgrade:   git pull && ./scripts/install.sh --upgrade
Uninstall: ./scripts/uninstall.sh   (--purge also deletes the data)
EOF
[[ "$DAEMON_OK" == "1" || "$USE_APP" != "1" ]] || exit 1
