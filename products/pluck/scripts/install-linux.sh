#!/usr/bin/env bash
# Pluck install script for Linux (3.38.0, plan docs/plans/linux-wave-1.md,
# Design 6). scripts/install.sh hands over to it on Linux; the options and
# knobs are the same ones where they apply.
#
#   default   Build (or reuse) the release binary, put it in ~/.local/bin,
#             write, enable and start the systemd user unit (pluck daemon
#             install: ~/.config/systemd/user/pluck.service), check that
#             the daemon answers, print the first-run notes.
#   --upgrade The same without the notes; a running daemon is restarted on
#             the new build (PLUCK_NO_RELAUNCH=1 leaves the old one running).
#   --migrate Moves ~/.pluck to ~/.klugutils/data/pluck ($KLUG_HOME/data/pluck)
#             while upgrading, as on macOS: stop, one rename, install,
#             start, check; any failure after the stop puts the folder and
#             the previous binary back and starts it again (exit 1). Test
#             hook: KLUG_MIGRATE_FAIL_AFTER=rename|install.
#
# The safe-upgrade order (docs/plans/security-baseline.md), as on macOS:
#   1. the new build is staged ($BIN_DIR/.pluck.new) and must run;
#   2. `<staged> store unlock` proves it reads the store key from the
#      Secret Service (no dialog here: gnome-keyring is unlocked at login).
#      No Secret Service: the install stops, nothing changed, and it says
#      "no Secret Service (start gnome-keyring)". Pluck never makes a key
#      it cannot keep, and never writes one to a file;
#   3. `<staged> store backup pre-<version>` when there is a store;
#   4. the installed binary is kept as pluck.prev;
#   5. the new one goes in and the daemon restarts on it;
#   6. `pluck doctor --json`: the store open, and on --upgrade the daemon
#      on the new version with the counts it had;
#   7. if not, pluck.prev goes back and is started again (exit 1).
# The macOS-only steps (the .app, codesign, the Keychain grant, Hoarder's
# clean-up) are skipped, each said in one line.
#
# Knobs: PREFIX (default ~/.local), PLUCK_BIN, SKIP_BUILD=1, KEEP_BUILD=1,
# PLUCK_NO_RELAUNCH=1, KLUG_SCRATCH=1 (a scratch-HOME install: HOME must not
# be your real one; the unit is written but no systemctl runs, the daemon is
# started detached).

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --migrate) MODE="migrate" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

APP_NAME="Pluck"
CLI="pluck"
KLUG_ROOT="${KLUG_HOME:-$HOME/.klugutils}"
OLD_DIR="$HOME/.pluck"
NEW_DIR="$KLUG_ROOT/data/pluck"
pluck_data_dir() {
    if [[ -n "${PLUCK_HOME:-}" ]]; then
        printf '%s\n' "$PLUCK_HOME"
    elif [[ -d "$NEW_DIR" ]]; then
        printf '%s\n' "$NEW_DIR"
    else
        printf '%s\n' "$OLD_DIR"
    fi
}

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }
# A key of `pluck doctor --json` (a.b for nested ones); empty when absent.
json_at() {
    printf '%s' "$1" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
    for k in sys.argv[1].split("."):
        v = v[k]
except Exception:
    sys.exit(0)
if v is None:
    sys.exit(0)
print("true" if v is True else "false" if v is False else v)
' "$2" 2>/dev/null || true
}
command -v python3 >/dev/null 2>&1 || { warn "python3 is needed to read pluck doctor --json"; exit 1; }

SCRATCH=0; [[ "${KLUG_SCRATCH:-}" == "1" ]] && SCRATCH=1
if [[ "$SCRATCH" == "1" ]]; then
    REAL_HOME="$(getent passwd "$(id -u)" | cut -d: -f6)"
    if [[ -z "${HOME:-}" || ! -d "$HOME" ]]; then
        warn "KLUG_SCRATCH=1 needs HOME set to a scratch folder that exists"
        exit 1
    fi
    if [[ -z "$REAL_HOME" || "$HOME" -ef "$REAL_HOME" ]]; then
        warn "KLUG_SCRATCH=1 with HOME=$HOME: that is your real home (or it cannot be told apart); refused"
        exit 1
    fi
    export KLUG_SCRATCH=1
fi

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
CLI_BIN="$BIN_DIR/$CLI"
PREV_BIN="$BIN_DIR/${CLI}.prev"
STAGED="$BIN_DIR/.${CLI}.new"

info "Linux: no .app, no codesign, no Keychain grant, no Hoarder (macOS only)"

# 1. Locate or build the binary.
SOURCE_BIN=""
OWN_BUILD=0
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
        warn "SKIP_BUILD=1 but there is no build to reuse ($SOURCE_BIN is missing); run without it"
        exit 1
    fi
    OWN_BUILD=1
    info "SKIP_BUILD=1 — reusing $SOURCE_BIN"
else
    command -v cargo >/dev/null 2>&1 || { warn "cargo not found on PATH (https://rustup.rs), or pass PLUCK_BIN"; exit 1; }
    info "building release binary (the first build takes a few minutes)…"
    cargo build --release --locked
    SOURCE_BIN="target/release/$CLI"
    OWN_BUILD=1
    ok "built $SOURCE_BIN"
fi
case "$SOURCE_BIN" in /*) ;; *) SOURCE_BIN="$REPO_ROOT/$SOURCE_BIN" ;; esac

# 2. Stage it; it must run.
mkdir -p "$BIN_DIR"
abort() {
    warn "$*"
    warn "nothing was changed: the running daemon and the installed ${CLI} are as they were"
    warn "(the new build is kept for a retry: $STAGED)"
    exit 1
}
rm -f "$STAGED"
install -m 755 "$SOURCE_BIN" "$STAGED"
NEW_VERSION="$("$STAGED" --version 2>/dev/null | awk '{print $2}')" || true
[[ -n "$NEW_VERSION" ]] || abort "the staged build does not run (\`$STAGED --version\`)"
ok "staged ${APP_NAME} $NEW_VERSION"

# M. --migrate's checks, before anything stops: the folder to move, and an
#    account that does not depend on the folder's path.
MIGRATE_MOVE=0
if [[ "$MODE" == "migrate" ]]; then
    if [[ -n "${PLUCK_HOME:-}" ]]; then
        abort "--migrate with PLUCK_HOME set: nothing to move"
    elif [[ -d "$OLD_DIR" && ! -e "$NEW_DIR" ]]; then
        MIGRATE_MOVE=1
        acct="$(json_at "$("$STAGED" doctor --json 2>/dev/null || true)" store.account)"
        if [[ "$SCRATCH" != "1" && -n "$acct" && "$acct" != "db-key" ]]; then
            abort "--migrate: the store's account is $acct, not db-key (it would not open after the move)"
        fi
        info "--migrate: $OLD_DIR → $NEW_DIR"
    else
        info "--migrate: nothing to move ($( [[ -d "$NEW_DIR" ]] && echo "$NEW_DIR is there" || echo "no $OLD_DIR")); upgrading"
    fi
    MODE="upgrade"
fi

# 3. Prove the staged build reads the store key from the Secret Service.
info "checking that the new build reads the store key (the Secret Service)…"
if ! unlock_out="$("$STAGED" store unlock 2>&1)"; then
    abort "the new build cannot read the store key: $(printf '%s' "$unlock_out" | tail -1)"
fi
ok "$(printf '%s' "$unlock_out" | tail -1)"

# 4. Before: counts, and a backup when there is a store.
BEFORE_JSON="$("$STAGED" doctor --json 2>/dev/null || true)"
if [[ "$(json_at "$BEFORE_JSON" store.open)" == "true" ]]; then
    if backup_out="$("$STAGED" store backup "pre-$NEW_VERSION" 2>&1)"; then
        ok "$backup_out"
    else
        abort "store backup failed: $backup_out"
    fi
fi

# 5. Stop for a migrate; swap the binary (the old one kept).
UNIT_INSTALLED=0
[[ -f "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/${CLI}.service" ]] && UNIT_INSTALLED=1
MOVED=0
SWAPPED=0
restore_and_exit() {
    warn "$1"
    if [[ -x "$CLI_BIN" ]]; then "$CLI_BIN" daemon stop >/dev/null 2>&1 || true; fi
    if [[ "$SWAPPED" == "1" ]]; then
        if [[ -x "$PREV_BIN" ]]; then mv -f "$PREV_BIN" "$CLI_BIN"; else rm -f "$CLI_BIN"; fi
    fi
    if [[ "$MOVED" == "1" && -d "$NEW_DIR" && ! -e "$OLD_DIR" ]]; then
        mv "$NEW_DIR" "$OLD_DIR" && warn "moved $NEW_DIR back to $OLD_DIR"
    fi
    if [[ -x "$CLI_BIN" ]]; then
        [[ "$UNIT_INSTALLED" == "1" && "$SCRATCH" != "1" ]] && "$CLI_BIN" daemon install >/dev/null 2>&1 || true
        "$CLI_BIN" daemon start >/dev/null 2>&1 || true
        warn "rolled back to $("$CLI_BIN" --version 2>/dev/null || echo 'nothing')"
    fi
    exit 1
}
hook() { [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "$1" ]] && restore_and_exit "KLUG_MIGRATE_FAIL_AFTER=$1 (a test's injected failure)"; return 0; }
if [[ "$MIGRATE_MOVE" == "1" ]]; then
    [[ -x "$CLI_BIN" ]] && "$CLI_BIN" daemon stop >/dev/null 2>&1 || true
    mkdir -p "$(dirname "$NEW_DIR")"
    mv "$OLD_DIR" "$NEW_DIR"
    MOVED=1
    ok "moved $OLD_DIR to $NEW_DIR"
    hook rename
fi
if [[ -x "$CLI_BIN" ]]; then cp -p "$CLI_BIN" "$PREV_BIN"; fi
mv -f "$STAGED" "$CLI_BIN"
SWAPPED=1
ok "installed $CLI_BIN ($NEW_VERSION)"
hook install
DATA_DIR="$(pluck_data_dir)"

# 6. The unit, and the daemon on the new build.
if [[ "$MODE" == "full" || "$UNIT_INSTALLED" == "1" || "$MIGRATE_MOVE" == "1" ]]; then
    if [[ "$SCRATCH" == "1" ]]; then
        "$CLI_BIN" daemon install >/dev/null 2>&1 || true
        info "KLUG_SCRATCH=1: the unit is written, no systemctl; a detached daemon instead"
        "$CLI_BIN" daemon restart >/dev/null 2>&1 || "$CLI_BIN" daemon start >/dev/null 2>&1 || true
    elif [[ "$MODE" == "upgrade" && -n "${PLUCK_NO_RELAUNCH:-}" ]]; then
        info "PLUCK_NO_RELAUNCH=1: the running daemon stays on its build until: $CLI daemon restart"
    else
        # A daemon the unit does not supervise would hold the instance lock
        # and the unit's copy would wait behind it.
        if [[ "$UNIT_INSTALLED" != "1" ]] && "$CLI_BIN" status >/dev/null 2>&1; then
            "$CLI_BIN" daemon stop >/dev/null 2>&1 || true
        fi
        "$CLI_BIN" daemon install || restore_and_exit "pluck daemon install failed"
    fi
elif [[ -z "${PLUCK_NO_RELAUNCH:-}" ]]; then
    "$CLI_BIN" daemon restart >/dev/null 2>&1 || "$CLI_BIN" daemon start >/dev/null 2>&1 || true
fi
DAEMON_OK=0
if [[ -z "${PLUCK_NO_RELAUNCH:-}" ]]; then
    for _ in $(seq 1 40); do
        if [[ "$("$CLI_BIN" status 2>/dev/null | head -1)" == "running" ]]; then DAEMON_OK=1; break; fi
        sleep 0.25
    done
    if [[ "$DAEMON_OK" == "1" ]]; then
        ok "daemon running"
    else
        warn "the daemon is not answering after 10 s; log: $DATA_DIR/pluck.log (and $DATA_DIR/systemd.log)"
    fi
fi

# 6a. The post-check; 7. else back to the previous build.
after="$("$CLI_BIN" doctor --json 2>/dev/null || true)"
why=""
if [[ "$(json_at "$after" store.open)" != "true" && "$(json_at "$after" store.line)" != "no store key yet"* ]]; then
    why="the new build cannot open the store: $(json_at "$after" store.line)"
elif [[ -z "${PLUCK_NO_RELAUNCH:-}" ]]; then
    v="$(json_at "$after" daemon.version)"
    if [[ "$DAEMON_OK" != "1" ]]; then
        why="the daemon did not come back on the new build"
    elif [[ "$v" != "$NEW_VERSION" ]]; then
        why="the daemon runs ${v:-nothing}, not $NEW_VERSION"
    elif [[ "$(json_at "$after" daemon.store_open)" != "true" ]]; then
        why="the daemon's store did not open: $(json_at "$after" daemon.store_line)"
    elif [[ -n "$(json_at "$BEFORE_JSON" daemon.pid)" ]]; then
        for k in pinned secrets notes; do
            b="$(json_at "$BEFORE_JSON" "daemon.$k")"; a="$(json_at "$after" "daemon.$k")"
            if [[ -n "$b" && "$a" != "$b" ]]; then why="$k: $b before, ${a:-none} after"; break; fi
        done
        b="$(json_at "$BEFORE_JSON" daemon.items)"; a="$(json_at "$after" daemon.items)"
        if [[ -z "$why" && -n "$b" ]] && (( ${a:-0} < b )); then why="history: $b items before, ${a:-0} after"; fi
    fi
fi
if [[ -z "$why" && "$MIGRATE_MOVE" == "1" ]]; then
    seen="$(json_at "$after" data_dir)"
    if [[ -z "$seen" || ! "$seen" -ef "$NEW_DIR" ]]; then
        why="the new build uses ${seen:-no folder}, not $NEW_DIR"
    elif ! "$CLI_BIN" show >/dev/null 2>&1; then
        why="\`$CLI show\` over the socket failed"
    fi
fi
[[ -z "$why" ]] || restore_and_exit "post-check failed: $why"
ok "post-check: the store is open$( [[ -n "$(json_at "$after" daemon.pid)" ]] && printf ', the daemon runs %s' "$(json_at "$after" daemon.version)")"

# Build it, install it, keep nothing else.
if [[ "$OWN_BUILD" == "1" && "${KEEP_BUILD:-0}" != "1" ]]; then
    cargo clean >/dev/null 2>&1 && ok "removed target/ (KEEP_BUILD=1 keeps it)"
fi

case ":$PATH:" in *":$BIN_DIR:"*) ;; *) warn "$BIN_DIR is not on PATH; add it to your shell's profile" ;; esac
[[ "$MODE" == "full" ]] || exit 0

cat <<EOF

$(bold "${APP_NAME} installed.")

First run (X11; the global shortcuts are on Super, off dwm's Alt and the
terminals' Ctrl+Shift+c and v):

  Super+v            the clipboard        Super+Space      the main menu
  Super+y            Passwords (Yoink)    Super+a          Browser (Ermine)
  Super+Shift+n      a new note           Super+Shift+k    Processes
  Super+c            copy                 Super+Shift+1…9  paste slot N
  A picked clip is pasted with Ctrl+Shift+v into a terminal (Ply, st,
  alacritty, kitty) and Ctrl+v elsewhere. Change any of them in Settings
  ($CLI settings) or config.json; a chord another program holds is named
  in $DATA_DIR/pluck.log.

  dwm floats the panel by itself (an X11 dialog). A rule to be sure, in
  config.h:  { "pluck", NULL, "Pluck panel", 0, 1, -1 },

  Daemon: the systemd user unit ${CLI}.service ($CLI status, $CLI daemon
  restart, $CLI daemon stop; systemctl --user status ${CLI}). It needs
  DISPLAY in the user manager (ly and most display managers import it;
  else: systemctl --user import-environment DISPLAY XAUTHORITY in ~/.xinitrc).

  The store key is in the Secret Service (gnome-keyring, unlocked at
  login): dev.dhishumb.pluck / db-key. No Secret Service: the store stays
  closed, and Pluck says so.

Upgrade:   git pull && ./scripts/install.sh --upgrade
EOF
