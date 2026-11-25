#!/usr/bin/env bash
# Ermine install script.
#
# Installs the Ermine browser for the current user, no sudo:
#
#   macOS   /Applications/Ermine.app  (the app bundle with the Chromium framework and
#           helpers inside) plus an `ermine` launcher in ~/.local/bin
#   Linux   ~/.local/lib/ermine/      (the binary, libcef.so and Chromium resources) plus an
#           `ermine` symlink in ~/.local/bin and a desktop entry
#
# Two install modes:
#
#   default   Full install: build (or reuse) the release bundle, install it, create
#             ~/.ermine/ and print the next steps. Safe to re-run.
#
#   --upgrade Bundle only: install the bundle and stop. Ermine's folder is not touched.
#
#   --migrate (3.5.0, klugutils docs/plans/klug-migrate.md; `klug migrate` runs it)
#             Moves Ermine's folder from ~/.ermine to ~/.klugutils/data/ermine
#             ($KLUG_HOME/data/ermine) while upgrading:
#               1. builds, stages and signs the new bundle and proves it reads the store
#                  key (nothing touched yet);
#               2. refuses when ERMINE_DIR is set, or when the store's Keychain account is
#                  not the plain db-key (a hashed account is filed under the folder's
#                  path, so a moved store would not open);
#               3. quits a running Ermine as an upgrade does (windows saved to `_upgrade`);
#               4. renames ~/.ermine to data/ermine (one rename, same disk);
#               5. installs the bundle as --upgrade does;
#               6. checks from the new folder: the store opens with its key and holds what
#                  it held, the cookie key reads as before;
#               7. restarts Ermine on its windows when it was running, and checks its store.
#             On any failure after the rename it quits the new Ermine, puts the previous
#             bundle back, renames the folder back, restarts the old Ermine when it was
#             running, and exits 1. Run again after a success, or with only data/ermine
#             there, it is --upgrade. Test hook: KLUG_MIGRATE_FAIL_AFTER=rename|install
#             fails on purpose.
#
# Ermine's folder (config, Chromium profile, store, logs): $ERMINE_DIR when set, else
# ~/.klugutils/data/ermine once it exists, else ~/.ermine; the rule the browser and its
# clients apply themselves (crates/ermine-rpc `ermine_dir`). The script exports ERMINE_DIR
# only when you set it: a folder named through ERMINE_DIR is a scratch one to the Keychain
# rule (its key is filed under db-key-<hash>, never the real db-key).
#
# The new bundle is staged next to the installed one (`.Ermine.app.new`, Linux
# `.ermine.new`) and signed there, and it must read the store's key before anything else
# happens: `ermine store unlock` runs in the foreground (macOS shows its Keychain dialogs
# now, not at Ermine's start), makes the key on a first install, tries the migration of a
# 1.x history on an encrypted copy and prints what it will move. A build that cannot read
# the key replaces nothing, and a running Ermine keeps running.
#
# A running Ermine is then swapped, in both modes: when the Ermine installed here runs on
# this ERMINE_DIR, the script asks it over RPC (its bundled ermine-cli) to save every
# window to the session `_upgrade` and quit, waits for it to exit (15 s at most), moves the
# old bundle aside (`.Ermine.app.prev`), moves the new one in and starts it detached from
# this terminal with `:session-load _upgrade`: the same windows, where they were, with their
# tabs, panes, layouts and current tabs. Private tabs are never saved, so they close. It
# then asks the new Ermine whether its store opened; if it did not (or the new Ermine does
# not answer), it quits it, puts the old bundle back, starts the old Ermine on the same
# windows and stops with an error. The old bundle is deleted once the check passed. If the
# running Ermine does not answer or does not exit in time, nothing is replaced (it is never
# killed) and the script stops as before, with ERMINE_FORCE=1 as the way past it.
#
# Once the old bundle is aside, Chromium helper processes (`--type=`) still running from it
# whose browser is gone (their parent is init or no process of the bundle) are stopped:
# SIGTERM, SIGKILL after 3 s, and one line says how many. A browser process is never one of
# them, nor a helper whose browser runs (another ERMINE_DIR's).
#
# Sources for the bundle (checked in order):
#
#   1. $ERMINE_BUNDLE            directory holding Ermine.app (macOS) or ermine/ (Linux);
#                                release tarballs set this to "."
#   2. bundle/                   output of `cargo xtask bundle --release`
#   3. cargo xtask bundle --release   fresh build (skipped if SKIP_BUILD=1)
#
# Overrides:
#   PREFIX=/usr/local            ./scripts/install.sh   # launcher in /usr/local/bin
#   APP_DIR=~/Applications       ./scripts/install.sh   # macOS: where Ermine.app goes: default
#                                                       # /Applications when writable, else
#                                                       # ~/Applications (ERMINE_APP_DIR, the
#                                                       # old name, still works)
#   ERMINE_DIR=~/somewhere       ./scripts/install.sh   # a scratch config/profile dir
#   SIGN_IDENTITY=name           ./scripts/install.sh   # macOS: the signing identity (default
#                                                       # klugutils-codesign when it exists,
#                                                       # else ermine-codesign;
#                                                       # ERMINE_CODESIGN_CERT wins)
#   KLUG_SCRATCH=1               ./scripts/install.sh   # a scratch-HOME install (tests): ad-hoc
#                                                       # signing, no certificate made, never
#                                                       # /Applications or Launch Services;
#                                                       # HOME, PREFIX and APP_DIR from the
#                                                       # environment
#   ERMINE_SKIP_CODESIGN=1       ./scripts/install.sh   # macOS: leave the bundle unsigned
#   ERMINE_CODESIGN_CERT=name    ./scripts/install.sh   # macOS: sign with this identity
#   ERMINE_CODESIGN_KEYCHAIN=f   ./scripts/install.sh   # macOS, tests: keep the identity in this
#                                                       # keychain file, not the login keychain
#   ERMINE_FORCE=1               ./scripts/install.sh   # replace the bundle while Ermine runs
#   ERMINE_NO_RESTART=1          ./scripts/install.sh   # no swap: stop if Ermine runs (as before 1.4)
#   SKIP_BUILD=1                 ./scripts/install.sh   # reuse bundle/ as it is
#   ERMINE_TEST_SWAP_ENV='N=V'   ./scripts/install.sh   # tests: environment of the swapped-in
#                                                       # Ermine only (a store made to fail)
#
# macOS signs the bundle with a stable self-signed identity (`klugutils-codesign` when
# `klug identity create` has made it, else `ermine-codesign`, created in your login keychain
# on first run; one password prompt) so that macOS privacy grants such as
# Downloads, camera and microphone, and the Keychain item holding the store's key (2.0), keep
# trusting Ermine across upgrades. Unsigned builds get a fresh identity on every install and
# are asked again each time. The identity's private key is usable by codesign only (imported
# with `-T /usr/bin/codesign`; codesign asks once, "Always Allow"): a program that could sign
# with it could read the store key without a prompt. Even signed, every new build is a new
# program to the Keychain (no Apple team ID, so items are tied to each build's code hash):
# `ermine store unlock` reads the store key and Chromium's cookie key once each, so macOS
# shows up to two dialogs per upgrade, here; choose Always Allow and Ermine's start never asks.
# Under `klug update` (klug 0.4) the signed bundle goes to klug's grant hook
# (`$KLUG_GRANT`), which adds it to those items with the password klug asked once for
# the whole run, so no dialog appears; outside klug the hook does nothing.
#
# Inside a release tarball:
#   tar xzf ermine-0.1.0-aarch64-apple-darwin.tar.gz
#   cd ermine-0.1.0-aarch64-apple-darwin
#   ERMINE_BUNDLE=. ./scripts/install.sh            # full install for a new user
#   ERMINE_BUNDLE=. ./scripts/install.sh --upgrade  # bundle-only for an existing user

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --migrate) MODE="migrate" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

OS="$(uname -s)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
LIB_DIR="$PREFIX/lib"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# KLUG_SCRATCH=1: a scratch-HOME install (klugutils docs/plans/klug-migrate.md). The HOME
# must be a scratch one: never the home the password database gives this user.
SCRATCH=0; [[ "${KLUG_SCRATCH:-}" == "1" ]] && SCRATCH=1
if [[ "$SCRATCH" == "1" ]]; then
    REAL_HOME="$(/usr/bin/perl -e 'print((getpwuid($<))[7])' 2>/dev/null || true)"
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

# Ermine's folder, by the rule the browser and ermine-cli apply themselves (see the header):
# DATA_DIR is where it is now. ERMINE_DIR is passed on only when it was given: exported for
# the default folder it would make that folder a scratch one to the Keychain rule, and the
# real store would not open (3.5.0).
OLD_DIR="$HOME/.ermine"
if [[ -n "${KLUG_HOME:-}" ]]; then KLUG_ROOT="${KLUG_HOME%/}"; else KLUG_ROOT="$HOME/.klugutils"; fi
NEW_DIR="$KLUG_ROOT/data/ermine"
DIR_SET=0
if [[ -n "${ERMINE_DIR:-}" ]]; then
    DIR_SET=1
    DATA_DIR="$ERMINE_DIR"
    export ERMINE_DIR
else
    unset ERMINE_DIR
    if [[ -d "$NEW_DIR" ]]; then DATA_DIR="$NEW_DIR"; else DATA_DIR="$OLD_DIR"; fi
fi

case "$OS" in
    Darwin|Linux) ;;
    *) warn "unsupported platform: $OS (macOS and Linux only)"; exit 1 ;;
esac

# 1. Locate or build the bundle. Priority: ERMINE_BUNDLE -> existing bundle/ -> fresh build.
#    On macOS the bundle is the directory holding Ermine.app; on Linux it is the directory
#    holding the `ermine` executable next to libcef.so (a tarball puts that in ermine/).
SRC=""
locate_bundle() {
    local dir="$1"
    if [[ "$OS" == "Darwin" ]]; then
        [[ -d "$dir/Ermine.app" ]] && SRC="$dir"
    else
        if [[ -d "$dir/ermine" && -x "$dir/ermine/ermine" ]]; then
            SRC="$dir/ermine"
        elif [[ -x "$dir/ermine" && -f "$dir/libcef.so" ]]; then
            SRC="$dir"
        fi
    fi
}
if [[ -n "${ERMINE_BUNDLE:-}" ]]; then
    locate_bundle "$(cd "$ERMINE_BUNDLE" && pwd)"
    if [[ -z "$SRC" ]]; then
        warn "ERMINE_BUNDLE=$ERMINE_BUNDLE holds no Ermine.app (macOS) / ermine + libcef.so (Linux)"
        exit 1
    fi
    info "using bundle from ERMINE_BUNDLE=$ERMINE_BUNDLE"
else
    if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
        if ! command -v cargo >/dev/null 2>&1; then
            warn "cargo not found on PATH; install Rust via https://rustup.rs, or point"
            warn "ERMINE_BUNDLE at an extracted release tarball"
            exit 1
        fi
        info "building the release bundle (cargo xtask bundle --release; the first build"
        info "downloads CEF, ~200 MB, and compiles its C++ wrapper)…"
        cargo xtask bundle --release
    fi
    locate_bundle "$REPO_ROOT/bundle"
    if [[ -z "$SRC" ]]; then
        warn "no bundle under $REPO_ROOT/bundle; run \`cargo xtask bundle --release\`"
        exit 1
    fi
fi

# 2. Refuse to replace the bundle under a running Ermine: Chromium spawns helper processes
#    from the bundle on demand (new tabs, GPU restarts) and would launch mismatched ones.
#    Only an Ermine started from the copy being replaced counts; a build running from a
#    source tree or another prefix does not use these files.
refuse_if_running() {
    local exe="$1"
    # A browser (`main_pids`), not a helper: on Linux the helpers are the same executable
    # with `--type=`, and one an earlier Ermine left behind is no running Ermine; it is
    # stopped once the bundle is replaced (`sweep_orphans`).
    if [[ -n "$(main_pids "$exe")" ]] && [[ "${ERMINE_FORCE:-0}" != "1" ]]; then
        warn "Ermine is running from $exe. Quit it (:quit) and re-run, or set ERMINE_FORCE=1"
        warn "to replace it anyway (the running instance keeps working until it opens a new process)."
        exit 1
    fi
}

# 2b. ...unless it can be swapped (see the header): save, quit, replace, relaunch, restore.
#     `swap_out` runs before the bundle is replaced and sets SWAPPED=1 when the running
#     Ermine saved its windows and exited; `swap_in` starts the new one afterwards.
SWAPPED=0
SWAP_CLI=""
SWAP_FROM=""
SWAP_WINDOWS=0
SWAP_TABS=0
SWAP_PRIVATE=0

# Run "$@" (an executable, not a function) for at most $1 seconds. Only the command
# itself is stopped on a timeout: it is ermine-cli, never the browser.
with_timeout() {
    local secs="$1"; shift
    "$@" &
    local pid=$! ticks=0
    while kill -0 "$pid" 2>/dev/null; do
        if (( ticks >= secs * 10 )); then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
            return 124
        fi
        sleep 0.1
        ticks=$((ticks + 1))
    done
    wait "$pid"
}

# Ask the running Ermine through ermine-cli (it finds the folder, and so the socket, by
# the browser's rule).
ask_ermine() { with_timeout "${ASK_SECS:-10}" "$SWAP_CLI" "$@"; }

# Whether process $1 runs the executable $2.
pid_runs() {
    local pid="$1" exe="$2"
    [[ "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null || return 1
    if [[ -e "/proc/$pid/exe" ]]; then
        [[ "/proc/$pid/exe" -ef "$exe" ]]
        return
    fi
    local args
    args="$(ps -o args= -p "$pid" 2>/dev/null)" || return 1
    [[ "$args" == "$exe" || "$args" == "$exe "* ]]
}

# Main processes of executable $1 (Linux helpers are the same file with --type=).
main_pids() {
    local exe="$1" pid
    for pid in $(pgrep -f "^${exe}( |\$)" 2>/dev/null); do
        [[ "$(ps -o args= -p "$pid" 2>/dev/null)" == *" --type="* ]] || echo "$pid"
    done
}

# The browser process that holds the Chromium profile in DATA_DIR: its SingletonLock is a
# symlink to "host-pid".
profile_pid() {
    local lock target
    for lock in "$DATA_DIR/cache/cef/default/SingletonLock" "$DATA_DIR/cache/cef/SingletonLock"; do
        if target="$(readlink "$lock" 2>/dev/null)"; then
            echo "${target##*-}"
            return
        fi
    done
}

# The windows and tabs a session keeps, and what it does not keep, from `window.list`
# (compact JSON, one flat object per window), into SWAP_WINDOWS/SWAP_TABS/SWAP_PRIVATE.
# Since 2.2 privacy belongs to tabs: `private_tabs` counts a window's, and a window is
# `private` when it has no other tab. Before 2.2 a private window says only `private`.
count_windows() {
    local json="$1" w tabs priv
    SWAP_WINDOWS=0 SWAP_TABS=0 SWAP_PRIVATE=0
    while IFS= read -r w; do
        [[ -n "$w" ]] || continue
        tabs="$(printf '%s' "$w" | sed -n 's/.*"tabs":\([0-9]*\).*/\1/p')"
        priv="$(printf '%s' "$w" | sed -n 's/.*"private_tabs":\([0-9]*\).*/\1/p')"
        if [[ "$w" == *'"private":true'* ]]; then
            SWAP_PRIVATE=$((SWAP_PRIVATE + ${priv:-${tabs:-1}}))
            continue
        fi
        SWAP_PRIVATE=$((SWAP_PRIVATE + ${priv:-0}))
        SWAP_WINDOWS=$((SWAP_WINDOWS + 1))
        SWAP_TABS=$((SWAP_TABS + ${tabs:-0} - ${priv:-0}))
    done < <(printf '%s' "$json" | grep -o '{[^{}]*}')
}

plural() { if [[ "$1" == 1 ]]; then echo "$1 $2"; else echo "$1 ${2}s"; fi; }

# Whether process $1 (command line $2) runs from one of the directories $3...: its command
# line starts there (macOS shows the path it was started by), or on Linux its executable
# lies there (`/proc/PID/exe` follows a moved bundle).
runs_from() {
    local pid="$1" args="$2" exe="" d
    shift 2
    [[ -L "/proc/$pid/exe" ]] && exe="$(readlink "/proc/$pid/exe" 2>/dev/null || true)"
    for d in "$@"; do
        [[ "$args" == "$d/"* || "$exe" == "$d/"* ]] && return 0
    done
    return 1
}

# Chromium helpers (`--type=`) running from the bundle at $@ (its paths before and after
# the move) whose browser is gone: their parent is init (ppid 1) or a process of no such
# bundle (a subreaper such as Linux's `systemd --user`). A live helper's parent is its
# browser or, on Linux, the zygote, both from the bundle, so the helpers of an Ermine that
# runs (another ERMINE_DIR) never match, and no browser does (it has no `--type=`).
orphan_helpers() {
    local pid ppid args pargs
    ps -A -ww -o pid=,ppid=,args= 2>/dev/null | while read -r pid ppid args; do
        [[ "$args" == *" --type="* ]] || continue
        runs_from "$pid" "$args" "$@" || continue
        if [[ "$ppid" != 1 ]]; then
            pargs="$(ps -ww -o args= -p "$ppid" 2>/dev/null)" || pargs=""
            [[ -n "$pargs" ]] && runs_from "$ppid" "$pargs" "$@" && continue
        fi
        echo "$pid"
    done
}

# Stop the helpers an earlier Ermine of the replaced bundle ($@) left behind (see the
# header). Helpers of a browser that has just quit get a moment to go by themselves.
sweep_orphans() {
    local pids left p ticks=0 n
    pids="$(orphan_helpers "$@")"
    while [[ -n "$pids" ]] && (( ticks < 20 )); do
        sleep 0.1
        ticks=$((ticks + 1))
        pids="$(orphan_helpers "$@")"
    done
    [[ -n "$pids" ]] || return 0
    n="$(printf '%s\n' "$pids" | grep -c .)"
    # shellcheck disable=SC2086 # one pid per word
    kill -TERM $pids 2>/dev/null || true
    ticks=0
    while (( ticks < 30 )); do
        left=""
        for p in $pids; do
            kill -0 "$p" 2>/dev/null && left="$left $p"
        done
        [[ -n "$left" ]] || break
        sleep 0.1
        ticks=$((ticks + 1))
    done
    if [[ -n "$left" ]]; then
        # Only what is still an orphan of the bundle (a pid is not reused meanwhile).
        for p in $(orphan_helpers "$@"); do
            [[ " $left " == *" $p "* ]] && kill -KILL "$p" 2>/dev/null || true
        done
    fi
    local what="helper processes"
    [[ "$n" == 1 ]] && what="helper process"
    ok "stopped $n $what an earlier Ermine left running after its browser exited"
}

# $1 the installed executable, then candidate ermine-cli paths (the installed copy's, the
# new bundle's: RPC protocol 1 since 1.0, so either can talk to either).
swap_out() {
    local exe="$1"; shift
    if [[ "${ERMINE_NO_RESTART:-0}" == "1" ]]; then
        refuse_if_running "$exe"
        return
    fi
    local pid mains
    mains="$(main_pids "$exe")"
    pid="$(profile_pid)"
    if ! pid_runs "$pid" "$exe"; then
        # The profile is not held by this copy: Ermine runs from elsewhere (a source tree,
        # another prefix) or on another ERMINE_DIR. As before: refuse only for this copy.
        pid=""
        [[ "$(printf '%s\n' "$mains" | grep -c .)" == 1 ]] && pid="$mains"
        if [[ -z "$pid" ]]; then
            refuse_if_running "$exe"
            return
        fi
    fi
    if [[ "$(printf '%s\n' "$mains" | grep -c .)" -gt 1 ]]; then
        warn "several Ermines run from $exe (other ERMINE_DIRs): not restarting them."
        refuse_if_running "$exe"
        return
    fi
    local c
    for c in "$@"; do
        if [[ -x "$c" ]]; then SWAP_CLI="$c"; break; fi
    done
    local sock version list
    if [[ -z "$SWAP_CLI" ]] \
        || ! sock="$("$SWAP_CLI" socket 2>/dev/null)" \
        || ! version="$(ASK_SECS=5 ask_ermine --json call version 2>/dev/null)"; then
        warn "Ermine (pid $pid) is running but does not answer on its RPC socket; it is left alone."
        refuse_if_running "$exe"
        return
    fi
    SWAP_FROM="$(printf '%s' "$version" | sed -n 's/.*"ermine":"\([^"]*\)".*/\1/p')"
    list="$(ask_ermine --json call window.list 2>/dev/null || true)"
    count_windows "$list"
    info "Ermine ${SWAP_FROM:-?} is running (pid $pid, socket $sock): saving its windows to restart it after the upgrade"
    if [[ "$SWAP_PRIVATE" -gt 0 ]]; then
        warn "$(plural "$SWAP_PRIVATE" "private tab") will close: private tabs are never saved."
    fi
    # Before 2.0 the session is a file; since 2.0 it is in the encrypted store, and the
    # command's own answer (an error exits non-zero) is what tells.
    if ! ask_ermine ':session-save --force --quiet _upgrade' >/dev/null \
        || [[ ! -f "$DATA_DIR/sessions/_upgrade.toml" && ! -f "$DATA_DIR/store.db" ]]; then
        warn "Ermine could not save its windows (session _upgrade); it is left running."
        refuse_if_running "$exe"
        return
    fi
    # `quit` closes the socket at once, so its answer may never come; the pid tells.
    ASK_SECS=5 ask_ermine call quit >/dev/null 2>&1 || true
    local ticks=0
    while kill -0 "$pid" 2>/dev/null; do
        if (( ticks >= 150 )); then
            warn "Ermine (pid $pid) did not exit within 15 s; nothing was replaced and it was not killed."
            warn "Its windows are saved: once it is gone, re-run this script, or restore them with"
            warn "    ermine ':session-load --force --delete _upgrade'"
            exit 1
        fi
        sleep 0.1
        ticks=$((ticks + 1))
    done
    # Chromium's helpers go with the browser; give them a moment before their files do, and
    # before the next browser opens the profile. All of the bundle's processes: until 2.0.2
    # this looked in Contents/MacOS only, never at the helpers in Contents/Frameworks, so a
    # network service the teardown watchdog had stranded still had the profile open when
    # the new browser started on it. What is left after 12 s is stopped (`sweep_orphans`).
    local root="${exe%/Contents/MacOS/*}"
    [[ "$root" == "$exe" ]] && root="${exe%/*}"
    ticks=0
    while pgrep -f "^${root}/" >/dev/null 2>&1 && (( ticks < 120 )); do
        sleep 0.1
        ticks=$((ticks + 1))
    done
    SWAPPED=1
    ok "Ermine ${SWAP_FROM:-?} saved $(plural "$SWAP_WINDOWS" window), $(plural "$SWAP_TABS" tab) and quit"
}

# Start Ermine ($1) detached from this terminal, as `:restart` does: by path (Launch Services
# might pick another copy), its own process group, no inherited bundle id, the log in
# DATA_DIR. It loads `_upgrade` instead of the start page and deletes it. Further
# arguments are NAME=VALUE pairs for its environment.
start_ermine() {
    local exe="$1" log="$DATA_DIR/ermine.log"; shift
    (
        set -m
        # Appended to (Ermine keeps its last hour), and created 0600 if it is new.
        umask 077
        env -u __CFBundleIdentifier ERMINE_NEW_INSTANCE=1 ERMINE_FOREGROUND=1 "$@" \
            "$exe" ':session-load --force --temp --delete _upgrade' \
            </dev/null >>"$log" 2>&1 &
    ) 2>/dev/null
}

# Wait (at most $1 seconds) for the Ermine behind SWAP_CLI to answer.
wait_answer() {
    local secs="$1" ticks=0
    until ASK_SECS=2 ask_ermine --json call version >/dev/null 2>&1; do
        (( ticks >= secs )) && return 1
        sleep 1
        ticks=$((ticks + 1))
    done
}

# The store as the running Ermine reports it (`version`'s `store`, 2.0 on): STORE_STATE
# open, closed or opening, STORE_ERROR why it is closed.
store_state() {
    local v obj
    STORE_STATE="" STORE_ERROR=""
    v="$(ASK_SECS=5 ask_ermine --json call version 2>/dev/null)" || return 1
    obj="$(printf '%s' "$v" | grep -o '"store":{[^}]*}' | head -n 1)"
    STORE_STATE="$(printf '%s' "$obj" | sed -n 's/.*"state":"\([a-z]*\)".*/\1/p')"
    STORE_ERROR="$(printf '%s' "$obj" | sed -nE 's/.*"error":"(([^"\\]|\\.)*)".*/\1/p')"
}

# Wait for the Ermine started from $1 (main process) to exit, at most $2 seconds.
wait_exit() {
    local pid="$1" secs="$2" ticks=0
    while kill -0 "$pid" 2>/dev/null; do
        (( ticks >= secs * 10 )) && return 1
        sleep 0.1
        ticks=$((ticks + 1))
    done
}

# Start the new Ermine ($1, its ermine-cli $2) on the saved windows and check it: it
# answers, and its store opened. On a failure SWAP_FAIL says why and it returns 1; the
# caller puts the old bundle back (`roll_back`). ERMINE_TEST_SWAP_ENV (tests only):
# NAME=VALUE words for the new Ermine's environment, to make its store fail on purpose.
swap_in() {
    [[ "$SWAPPED" == 1 ]] || return 0
    local exe="$1" cli="$2" log="$DATA_DIR/ermine.log" extra=()
    if [[ -n "${ERMINE_TEST_SWAP_ENV:-}" ]]; then
        read -r -a extra <<<"$ERMINE_TEST_SWAP_ENV"
    fi
    start_ermine "$exe" ${extra[@]+"${extra[@]}"}
    SWAP_CLI="$cli"
    if ! wait_answer 30; then
        SWAP_FAIL="it did not answer within 30 s (log: $log)"
        return 1
    fi
    # The store opens on a thread of its own (a 1.x history is moved in first).
    local ticks=0
    while store_state && [[ "$STORE_STATE" == opening ]] && (( ticks < 600 )); do
        sleep 0.1
        ticks=$((ticks + 1))
    done
    if [[ "$STORE_STATE" != open ]]; then
        SWAP_FAIL="its store did not open: ${STORE_ERROR:-${STORE_STATE:-no answer}}"
        return 1
    fi
    # The session is loaded (and deleted) once the first tab exists; further windows open
    # right after. A 1.x session file is moved into the store at start, so the tab count
    # tells, not the file.
    local before_w="$SWAP_WINDOWS" before_t="$SWAP_TABS" to
    ticks=0
    while (( ticks < 100 )); do
        count_windows "$(ask_ermine --json call window.list 2>/dev/null || true)"
        (( SWAP_TABS >= before_t )) && break
        sleep 0.1
        ticks=$((ticks + 1))
    done
    sleep 1
    count_windows "$(ask_ermine --json call window.list 2>/dev/null || true)"
    to="$("$exe" --version 2>/dev/null | sed 's/^ermine //')"
    ok "restarted Ermine ${SWAP_FROM:-?} → ${to:-?} with $(plural "$SWAP_WINDOWS" window), $(plural "$SWAP_TABS" tab); its store is open"
    if [[ "$SWAP_WINDOWS" != "$before_w" || "$SWAP_TABS" != "$before_t" ]]; then
        warn "before the upgrade it had $(plural "$before_w" window), $(plural "$before_t" tab) (log: $log)"
    fi
}

# Register the bundle at $1 with Launch Services (macOS), so `open -a Ermine` and Spotlight
# resolve to it rather than to a bundle/Ermine.app left in a source tree (same bundle id).
# Never in a scratch install: Launch Services is the user's.
register_app() {
    [[ "$OS" == "Darwin" && "$SCRATCH" != "1" && -x "${LSREGISTER:-}" ]] || return 0
    "$LSREGISTER" -f "$1" >/dev/null 2>&1 || true
}

# The new Ermine failed its check after the swap: stop it, put the old bundle ($PREV) back
# where it was ($1), start the old Ermine on the saved windows, and stop with an error. The
# new one never read the saved windows (its store did not open), so the old one finds them.
roll_back() {
    local dest="$1" exe_rel="$2" cli_rel="$3" before_w="$SWAP_WINDOWS" before_t="$SWAP_TABS" pid
    warn "the new Ermine failed its check: $SWAP_FAIL"
    warn "putting Ermine ${SWAP_FROM:-?} back"
    pid="$(profile_pid)"
    ASK_SECS=5 ask_ermine call quit >/dev/null 2>&1 || true
    if [[ "$pid" =~ ^[0-9]+$ ]] && ! wait_exit "$pid" 15; then
        warn "the new Ermine (pid $pid) did not quit within 15 s and was not killed. Quit it, then:"
        warn "    rm -rf '$dest' && mv '$PREV' '$dest'"
        exit 1
    fi
    local ticks=0
    while pgrep -f "^${dest}/" >/dev/null 2>&1 && (( ticks < 50 )); do
        sleep 0.1
        ticks=$((ticks + 1))
    done
    rm -rf "$dest"
    mv "$PREV" "$dest"
    register_app "$dest"
    start_ermine "$dest/$exe_rel"
    SWAP_CLI="$dest/$cli_rel"
    if wait_answer 30; then
        sleep 2
        count_windows "$(ask_ermine --json call window.list 2>/dev/null || true)"
        warn "Ermine ${SWAP_FROM:-?} is back with $(plural "$SWAP_WINDOWS" window), $(plural "$SWAP_TABS" tab) (it had $(plural "$before_w" window), $(plural "$before_t" tab)); nothing was upgraded."
    else
        warn "Ermine ${SWAP_FROM:-?} is back in place but did not answer within 30 s; start it, and restore"
        warn "its windows with: ermine ':session-load --force --delete _upgrade'"
    fi
    exit 1
}

# macOS: sign the bundle with a stable self-signed identity so privacy (TCC) grants and
#    the store key's Keychain ACL survive upgrades. The cert is created once in the login
#    keychain (ERMINE_CODESIGN_KEYCHAIN: a test keychain file instead).
codesign_keychain() {
    printf '%s' "${ERMINE_CODESIGN_KEYCHAIN:-$HOME/Library/Keychains/login.keychain-db}"
}

# Whether identity $1 is in the signing keychain: valid (trusted) in the login keychain; in a
# test keychain present at all, since its trust step is skipped (see create_codesign_cert).
has_codesign_identity() {
    local cert="$1" kc
    kc="$(codesign_keychain)"
    if [[ -n "${ERMINE_CODESIGN_KEYCHAIN:-}" ]]; then
        security find-identity -p codesigning "$kc" 2>/dev/null | grep -q "\"$cert\""
    else
        security find-identity -p codesigning -v "$kc" 2>/dev/null | grep -q "\"$cert\""
    fi
}

create_codesign_cert() {
    local cert="$1"
    info "creating '$cert' self-signed code-signing certificate (one-time)…"
    info "macOS may ask for your password to mark it as trusted."
    local ossl="openssl"
    [[ -x /usr/bin/openssl ]] && ossl="/usr/bin/openssl"
    local tmpdir
    tmpdir="$(mktemp -d)"
    cat > "$tmpdir/openssl.cnf" <<CNF
[req]
distinguished_name = req_dn
prompt = no
x509_extensions = v3_codesign

[req_dn]
CN = $cert

[v3_codesign]
basicConstraints = CA:FALSE
keyUsage = digitalSignature
extendedKeyUsage = codeSigning
subjectKeyIdentifier = hash
CNF
    if ! "$ossl" req -x509 -newkey rsa:2048 -nodes -days 3650 \
            -keyout "$tmpdir/key.pem" -out "$tmpdir/cert.pem" \
            -config "$tmpdir/openssl.cnf" >/dev/null 2>&1; then
        warn "openssl req failed; certificate not created"; rm -rf "$tmpdir"; return 1
    fi
    # An empty PKCS#12 password trips `security import` ("MAC verification failed"); the
    # bundle is deleted right after import, so this password never leaves the function.
    local p12_pass="ermine-codesign-installer"
    if ! "$ossl" pkcs12 -export -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" -password "pass:$p12_pass" -name "$cert" >/dev/null 2>&1; then
        warn "openssl pkcs12 failed; certificate not created"; rm -rf "$tmpdir"; return 1
    fi
    local kc
    kc="$(codesign_keychain)"
    # The private key trusts codesign only: never -A (every app) and never
    # -T /usr/bin/security (which can export it), since the store key's Keychain item
    # trusts whatever this identity signs.
    if ! security import "$tmpdir/bundle.p12" -k "$kc" -P "$p12_pass" \
            -T /usr/bin/codesign >/dev/null 2>&1; then
        warn "security import failed; certificate not created"; rm -rf "$tmpdir"; return 1
    fi
    # Trust is a user setting outside any keychain file (and asks for the password): a
    # test keychain skips it, so a test never changes the user's trust settings.
    if [[ -z "${ERMINE_CODESIGN_KEYCHAIN:-}" ]]; then
        security add-trusted-cert -r trustRoot -p codeSign -k "$kc" "$tmpdir/cert.pem" \
            >/dev/null 2>&1 || warn "trust setup did not complete (re-run install.sh to retry)"
    fi
    rm -rf "$tmpdir"
    if has_codesign_identity "$cert"; then
        ok "created '$cert' in $kc"
    else
        warn "certificate imported but not usable for code signing"; return 1
    fi
}

sign_bundle() {
    local app="$1"
    [[ "$OS" == "Darwin" ]] || return 0
    if [[ "${ERMINE_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "ERMINE_SKIP_CODESIGN=1: leaving the bundle unsigned"
        return 0
    fi
    if [[ "$SCRATCH" == "1" ]]; then
        # No identity is used or made: the login keychain is the user's.
        if codesign --force --deep --sign - "$app" 2>/dev/null; then
            ok "signed ad hoc (KLUG_SCRATCH=1)"
        else
            warn "ad-hoc codesign failed; the scratch bundle is unsigned"
        fi
        return 0
    fi
    # ERMINE_CODESIGN_CERT, else SIGN_IDENTITY (klug passes it), else the one certificate
    # of all the klugutils products when this Mac has it, else Ermine's own (a Mac that
    # has not migrated installs as before).
    local cert="${ERMINE_CODESIGN_CERT:-${SIGN_IDENTITY:-}}" kc
    if [[ -z "$cert" ]]; then
        if has_codesign_identity "klugutils-codesign"; then
            cert="klugutils-codesign"
        else
            cert="ermine-codesign"
        fi
    fi
    kc="$(codesign_keychain)"
    if ! has_codesign_identity "$cert"; then
        if [[ "$cert" == "ermine-codesign" ]]; then
            create_codesign_cert "$cert" || return 0
        else
            warn "no '$cert' code-signing identity in $kc; the bundle is installed unsigned"
            return 0
        fi
    fi
    info "signing the new bundle with '$cert'…"
    # --deep signs the Chromium framework, its libraries and the five helper apps too.
    if codesign --force --deep --keychain "$kc" --sign "$cert" "$app" 2>/dev/null; then
        ok "signed with '$cert' (privacy grants persist across upgrades)"
        # klug's grant hook (klugutils docs/plans/klug-one-password.md, Design 8): in a
        # `klug update` that has your login password, the new build is added to Ermine's
        # Keychain items (db-key, cookies, the ErMn logins), so `store unlock` below and
        # Ermine's start show no dialog. For a bundle klug takes the main executable's
        # cdhash, which is the one reader: ermine-cli has no Keychain code, and Chromium's
        # browser process reads the cookie key and hands it to its helpers. Outside klug, `:`.
        "${KLUG_GRANT:-:}" "$app" || true
    else
        warn "codesign failed; the bundle is installed unsigned"
    fi
}
# Whether DATA_DIR holds something the store must not lose: a store, a 1.x history or
# session files.
has_data() {
    [[ -s "$DATA_DIR/store.db" || -e "$DATA_DIR/history.sqlite" ]] && return 0
    compgen -G "$DATA_DIR/sessions/*.toml" >/dev/null 2>&1
}

# The new build ($1) reads (or, on a first install, makes) the store key, in the
# foreground, before anything that runs is touched; `ermine store unlock` also tries the
# migration of a 1.x history on an encrypted copy and says what it will move, and on macOS
# reads Chromium's cookie key once. A build that cannot read the key replaces nothing: a
# running Ermine keeps running and the script stops.
prove_key() {
    local exe="$1" out status=0
    if [[ "$OS" == "Darwin" ]]; then
        info "the new build reads the store key now. Every new build is a new program to the"
        info "Keychain, so macOS may show one or two dialogs, \"ermine wants to use your confidential"
        info "information stored in dev.dhishumb.ermine\": one for the store key (db-key), one for"
        info "the cookie key (cookies). Choose Always Allow (it asks for your login password) so"
        info "that Ermine's own start never asks…"
        if [[ -n "${KLUG_GRANT:-}" ]]; then
            info "(klug: when you gave it your login password, it has just added this build to"
            info "those items, and no dialog appears.)"
        fi
    else
        info "the new build reads the store key now (the Secret Service may ask to unlock)…"
    fi
    out="$("$exe" store unlock 2>&1)" || status=$?
    [[ -n "$out" ]] && printf '%s\n' "$out" | sed 's/^/    /'
    if [[ "$status" == 0 ]]; then
        ok "the new build reads the store key"
        return 0
    fi
    if has_data || [[ -n "$(profile_pid)" ]]; then
        warn "the new build cannot read the store key, so nothing was replaced and a running"
        warn "Ermine keeps running. Re-run this script and choose Always Allow (macOS), or see"
        warn "\`ermine store status\` and docs/SECURITY.md (\"Data at rest\")."
        exit 1
    fi
    warn "the new build could not make the store key; Ermine starts with its store closed"
    warn "(no history, no sessions) until \`ermine store unlock\` succeeds."
}

# M. --migrate: ~/.ermine → data/ermine (see the header).
MIGRATING=0   # 1 from the rename until the last check passed
MOVED=0       # the folder was renamed into data/ermine
REPLACED=0    # the new bundle is at DEST (the old one, if any, at PREV)
BEFORE_STATUS=""
BEFORE_COOKIES=""

# The string or number field $2 of the flat JSON object $1 (`ermine store … --json`).
json_field() {
    printf '%s' "$1" | sed -nE 's/.*"'"$2"'":("(([^"\\]|\\.)*)"|([0-9a-z]+)).*/\2\4/p' | head -n 1
}

# The device a path is on (its nearest existing ancestor's).
device_of() {
    local p="$1"
    while [[ ! -e "$p" && "$p" != "/" ]]; do p="$(dirname "$p")"; done
    if [[ "$OS" == "Darwin" ]]; then stat -f %d "$p"; else stat -c %d "$p"; fi
}

migrate_hook() {
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "$1" ]]; then
        migrate_fail "KLUG_MIGRATE_FAIL_AFTER=$1 (a test's injected failure)"
    fi
}

# Undo a failed --migrate: quit a new Ermine that runs on the moved folder, put the
# previous bundle back, rename the folder back, restart the old Ermine when swap_out had
# stopped one, exit 1. Nothing is ever killed: a new Ermine that will not quit keeps the
# folder where it is, and the message says what to do by hand.
migrate_fail() {
    trap - EXIT
    MIGRATING=0
    set +e
    rm -rf "$STAGE"
    warn "migrate failed: $1"
    warn "putting Ermine back as it was…"
    local pid
    pid="$(profile_pid)"
    if [[ "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null; then
        SWAP_CLI="$DEST/$CLI_REL"
        ASK_SECS=5 ask_ermine call quit >/dev/null 2>&1
        if ! wait_exit "$pid" 15; then
            warn "the new Ermine (pid $pid) did not quit within 15 s and was not killed. Quit it, then:"
            [[ "$REPLACED" == "1" && -d "$PREV" ]] && warn "    rm -rf '$DEST' && mv '$PREV' '$DEST'"
            [[ "$MOVED" == "1" ]] && warn "    mv '$NEW_DIR' '$OLD_DIR'"
            exit 1
        fi
        local ticks=0
        while pgrep -f "^${DEST}/" >/dev/null 2>&1 && (( ticks < 50 )); do
            sleep 0.1
            ticks=$((ticks + 1))
        done
    fi
    if [[ "$REPLACED" == "1" && -d "$PREV" ]]; then
        rm -rf "$DEST"
        if mv "$PREV" "$DEST"; then
            ok "put the previous bundle back ($DEST)"
            register_app "$DEST"
        else
            warn "could not put $PREV back at $DEST: do it by hand"
        fi
    fi
    if [[ "$MOVED" == "1" ]]; then
        if [[ -e "$OLD_DIR" ]]; then
            warn "$OLD_DIR exists again, so $NEW_DIR was left where it is: move it back by hand"
            warn "Ermine was not restarted"
            exit 1
        fi
        if mv "$NEW_DIR" "$OLD_DIR"; then
            ok "renamed $NEW_DIR back to $OLD_DIR"
            DATA_DIR="$OLD_DIR"
        else
            warn "could not rename $NEW_DIR back to $OLD_DIR: do it by hand"
            exit 1
        fi
    fi
    if [[ "$SWAPPED" == "1" && -x "$DEST/$EXE_REL" ]]; then
        start_ermine "$DEST/$EXE_REL"
        SWAP_CLI="$DEST/$CLI_REL"
        if wait_answer 30; then
            sleep 2
            count_windows "$(ask_ermine --json call window.list 2>/dev/null || true)"
            ok "Ermine ${SWAP_FROM:-?} runs on $DATA_DIR again with $(plural "$SWAP_WINDOWS" window), $(plural "$SWAP_TABS" tab)"
        else
            warn "the previous Ermine did not answer within 30 s; start it, and restore its windows"
            warn "with: ermine ':session-load --force --delete _upgrade'"
        fi
    fi
    warn "nothing was migrated: $1"
    exit 1
}
migrate_exit() {
    local rc=$?
    if [[ "$MIGRATING" == "1" ]]; then migrate_fail "the install stopped (exit $rc)"; fi
    rm -rf "$STAGE"
}

# The checks that change nothing, before the build is staged; without an old folder
# --migrate is --upgrade.
if [[ "$MODE" == "migrate" ]]; then
    if [[ "$DIR_SET" == "1" ]]; then
        warn "--migrate moves $OLD_DIR, but ERMINE_DIR is set ($ERMINE_DIR): unset it"
        exit 1
    fi
    if [[ -L "$OLD_DIR" ]]; then
        warn "$OLD_DIR is a symlink; --migrate moves only a real folder"
        exit 1
    fi
    if [[ -d "$OLD_DIR" && -e "$NEW_DIR" ]]; then
        if rmdir "$OLD_DIR" 2>/dev/null; then
            info "removed the empty $OLD_DIR ($NEW_DIR is in use)"
        else
            warn "both $OLD_DIR and $NEW_DIR exist; Ermine uses $NEW_DIR. Move or remove one by hand."
            exit 1
        fi
    fi
    if [[ ! -d "$OLD_DIR" ]]; then
        if [[ -d "$NEW_DIR" ]]; then
            ok "already in $NEW_DIR: nothing to move, upgrading"
        else
            info "no $OLD_DIR: nothing to move, upgrading"
        fi
        MODE="upgrade"
    elif [[ "$(device_of "$OLD_DIR")" != "$(device_of "$NEW_DIR")" ]]; then
        warn "$OLD_DIR and $NEW_DIR are on different disks; --migrate only renames. Nothing was changed."
        exit 1
    fi
fi
# A first install starts in the new layout: with neither folder there, data/ermine is made
# now, so the store key's first use (`store unlock` below) already finds it.
if [[ "$MODE" == "full" && "$DIR_SET" == "0" && ! -e "$OLD_DIR" && ! -e "$NEW_DIR" ]]; then
    ( umask 077; mkdir -p "$NEW_DIR" )
    DATA_DIR="$NEW_DIR"
fi

# The move itself, once the new bundle is staged and has read the store key, and a
# running Ermine has saved its windows and quit (swap_out): $1 the staged executable.
migrate_move() {
    local exe="$1" seen account pid
    BEFORE_STATUS="$("$exe" store status --json 2>/dev/null || true)"
    seen="$(json_field "$BEFORE_STATUS" store)"
    account="$(json_field "$BEFORE_STATUS" account)"
    if [[ -z "$seen" || ! "$(dirname "$seen")" -ef "$OLD_DIR" ]]; then
        warn "the new build finds its store at ${seen:-nothing}, not in $OLD_DIR. Nothing was changed."
        exit 1
    fi
    if [[ "$account" != "db-key" ]]; then
        if [[ "$SCRATCH" == "1" && -n "${ERMINE_TEST_KEY:-}" ]]; then
            info "scratch: account $account, the key from ERMINE_TEST_KEY: the move keeps it"
        else
            warn "the store's Keychain account is ${account:-unknown}, not db-key: a hashed account is"
            warn "filed under the folder's path, so the moved store would not open. Nothing was changed."
            exit 1
        fi
    fi
    case "$(json_field "$BEFORE_STATUS" key)" in
        ok|none) ;;
        *)
            warn "the store in $OLD_DIR does not open now ($(json_field "$BEFORE_STATUS" key)): see \`ermine store status\`. Nothing was changed."
            exit 1
            ;;
    esac
    pid="$(profile_pid)"
    if [[ "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null; then
        warn "an Ermine (pid $pid) still runs on $OLD_DIR: quit it (:quit) and run --migrate again."
        warn "Nothing was changed."
        exit 1
    fi
    BEFORE_COOKIES="$(json_field "$("$exe" store unlock --json 2>/dev/null || true)" cookies)"
    MIGRATING=1
    trap migrate_exit EXIT
    ( umask 077; mkdir -p "$(dirname "$NEW_DIR")" )
    if ! mv "$OLD_DIR" "$NEW_DIR"; then
        migrate_fail "could not rename $OLD_DIR to $NEW_DIR"
    fi
    MOVED=1
    DATA_DIR="$NEW_DIR"
    ok "moved $OLD_DIR → $NEW_DIR"
    migrate_hook rename
}

# After the bundle is installed and before Ermine restarts: the installed build ($1) opens
# the store from the new folder with its key, it holds what it held, and the cookie key
# reads as it did.
migrate_check() {
    local exe="$1" now seen field unlock cookies
    now="$("$exe" store status --json 2>/dev/null || true)"
    seen="$(json_field "$now" store)"
    if [[ -z "$seen" || ! "$(dirname "$seen")" -ef "$NEW_DIR" ]]; then
        migrate_fail "the installed build finds its store at ${seen:-nothing}, not in $NEW_DIR"
    fi
    for field in key history_visits history_pages sessions; do
        if [[ "$(json_field "$now" "$field")" != "$(json_field "$BEFORE_STATUS" "$field")" ]]; then
            migrate_fail "the store in $NEW_DIR: $field is $(json_field "$now" "$field"), was $(json_field "$BEFORE_STATUS" "$field") ($(json_field "$now" error))"
        fi
    done
    if ! unlock="$("$exe" store unlock --json 2>&1)"; then
        migrate_fail "the installed build cannot read the store key from $NEW_DIR: $unlock"
    fi
    cookies="$(json_field "$unlock" cookies)"
    if [[ "$cookies" == "error" || "$cookies" != "$BEFORE_COOKIES" ]]; then
        migrate_fail "the cookie key: ${cookies:-no answer} (was ${BEFORE_COOKIES:-unknown}) $(json_field "$unlock" cookies_error)"
    fi
    ok "the store opens from $NEW_DIR (key $(json_field "$now" key), $(json_field "$now" sessions) sessions, $(json_field "$now" history_visits) visits; cookie key $cookies)"
    # What the folder's own files say about the old path is the user's to change.
    local f hits
    for f in config.toml autoconfig.toml extras.toml; do
        [[ -f "$NEW_DIR/$f" ]] || continue
        hits="$(grep -n -F -e '.ermine/' -e "$OLD_DIR" "$NEW_DIR/$f" 2>/dev/null | grep -v '^[0-9]*:[[:space:]]*#' || true)"
        if [[ -n "$hits" ]]; then
            warn "$NEW_DIR/$f still names the old folder; change these lines if they are paths into it:"
            printf '%s\n' "$hits" | sed 's/^/      /' >&2
        fi
    done
}

# 3. Stage the new bundle next to the installed one, sign it there and prove it reads the
#    store key; only then swap a running Ermine, keep the old bundle aside, move the new one
#    in, and check the restarted Ermine's store. The old bundle goes once that check passed;
#    a failed check puts it back (`roll_back`).
mkdir -p "$BIN_DIR"
if [[ "$OS" == "Darwin" ]]; then
    # APP_DIR (ERMINE_APP_DIR is its old name), else /Applications; when that is not
    # writable (an account that may only install into its own home), ~/Applications.
    # A scratch install: $HOME/Applications, and never /Applications.
    APP_DIR="${APP_DIR:-${ERMINE_APP_DIR:-}}"
    if [[ -z "$APP_DIR" ]]; then
        if [[ "$SCRATCH" == "1" ]]; then APP_DIR="$HOME/Applications"; else APP_DIR="/Applications"; fi
    fi
    APP_DIR="${APP_DIR%/}"
    if [[ "$SCRATCH" == "1" ]]; then
        case "$APP_DIR" in
            /Applications|/Applications/*|"")
                warn "KLUG_SCRATCH=1 with APP_DIR=${APP_DIR:-/}: a scratch install never uses /Applications"
                exit 1
                ;;
        esac
        mkdir -p "$APP_DIR"
    fi
    if [[ ! -w "$APP_DIR" ]]; then
        info "$APP_DIR is not writable; installing to ~/Applications instead"
        APP_DIR="$HOME/Applications"
    fi
    mkdir -p "$APP_DIR"
    DEST="$APP_DIR/Ermine.app"
    STAGE="$APP_DIR/.Ermine.app.new"
    PREV="$APP_DIR/.Ermine.app.prev"
    EXE_REL=Contents/MacOS/ermine
    CLI_REL=Contents/MacOS/ermine-cli
    LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister
else
    mkdir -p "$LIB_DIR"
    DEST="$LIB_DIR/ermine"
    STAGE="$LIB_DIR/.ermine.new"
    PREV="$LIB_DIR/.ermine.prev"
    EXE_REL=ermine
    CLI_REL=ermine-cli
fi
trap 'rm -rf "$STAGE"' EXIT
rm -rf "$STAGE"
if [[ "$OS" == "Darwin" ]]; then
    # ditto keeps the framework's symlinks and resource layout intact; cp -R is fine too
    # but ditto is what Apple's own tooling uses for bundles.
    ditto "$SRC/Ermine.app" "$STAGE"
else
    cp -a "$SRC" "$STAGE"
fi
sign_bundle "$STAGE"
prove_key "$STAGE/$EXE_REL"

swap_out "$DEST/$EXE_REL" "$DEST/$CLI_REL" "$STAGE/$CLI_REL"
[[ "$MODE" == "migrate" ]] && migrate_move "$STAGE/$EXE_REL"
rm -rf "$PREV"
[[ -e "$DEST" ]] && mv "$DEST" "$PREV"
mv "$STAGE" "$DEST"
REPLACED=1
ok "installed $DEST ($(du -sh "$DEST" | cut -f1))"
# Nothing runs from the new bundle yet: what runs from either path is the old one's.
sweep_orphans "$DEST" "$PREV"

if [[ "$OS" == "Darwin" ]]; then
    APP="$DEST"
    register_app "$APP"

    # The launcher execs the bundled executable so `ermine URL` from a terminal and the Dock
    # icon run the same code; ~/.local/bin stays the canonical PATH entry.
    cat > "$BIN_DIR/ermine" <<LAUNCHER
#!/bin/sh
exec "$APP/Contents/MacOS/ermine" "\$@"
LAUNCHER
    chmod 755 "$BIN_DIR/ermine"
    ok "installed launcher $BIN_DIR/ermine"
    cat > "$BIN_DIR/ermine-cli" <<LAUNCHER
#!/bin/sh
exec "$APP/Contents/MacOS/ermine-cli" "\$@"
LAUNCHER
    chmod 755 "$BIN_DIR/ermine-cli"
    ok "installed launcher $BIN_DIR/ermine-cli"
else
    # The binary carries an $ORIGIN rpath and the loader resolves it through the symlink, so
    # libcef.so and the resources are found next to the real file.
    ln -sfn "$DEST/ermine" "$BIN_DIR/ermine"
    ok "linked $BIN_DIR/ermine -> $DEST/ermine"
    if [[ -x "$DEST/ermine-cli" ]]; then
        ln -sfn "$DEST/ermine-cli" "$BIN_DIR/ermine-cli"
        ok "linked $BIN_DIR/ermine-cli -> $DEST/ermine-cli"
    fi

    DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$DESKTOP_DIR"
    cat > "$DESKTOP_DIR/ermine.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Ermine
Comment=Keyboard-driven web browser
Exec=$BIN_DIR/ermine %u
Icon=$DEST/ermine.png
Terminal=false
Categories=Network;WebBrowser;
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
StartupWMClass=ermine
DESKTOP
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
    ok "installed desktop entry $DESKTOP_DIR/ermine.desktop"
fi

# 4. Smoke test and PATH checks.
if version_out="$("$BIN_DIR/ermine" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed: \`$BIN_DIR/ermine --version\` did not run cleanly"
fi
if resolved="$(command -v ermine 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/ermine" ]]; then
    warn "\`ermine\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/ermine"
fi
case ":${PATH}:" in
    *":$BIN_DIR:"*) ;;
    *)
        warn "$BIN_DIR is not on your PATH. Add it:"
        echo "    export PATH=\"$BIN_DIR:\$PATH\""
        ;;
esac

# 5. The Ermine that swap_out stopped comes back, new version, same windows, its store
#    open; or the old one comes back. The old bundle goes once that is settled.
if [[ "$MIGRATING" == "1" ]]; then
    migrate_hook install
    migrate_check "$DEST/$EXE_REL"
fi
if ! swap_in "$DEST/$EXE_REL" "$DEST/$CLI_REL"; then
    [[ "$MIGRATING" == "1" ]] && migrate_fail "the new Ermine failed its check: $SWAP_FAIL"
    if [[ -d "$PREV" ]]; then
        roll_back "$DEST" "$EXE_REL" "$CLI_REL"
    fi
    warn "the new Ermine failed its check ($SWAP_FAIL) and there is no old bundle to put back"
    exit 1
fi
MIGRATING=0
rm -rf "$PREV"

if [[ "$MODE" == "migrate" ]]; then
    ok "migrated: Ermine's folder is $NEW_DIR"
    exit 0
fi
if [[ "$MODE" == "upgrade" ]]; then
    ok "upgrade done"
    exit 0
fi

# 6. Full install: the home directory. Config, the Chromium profile (cache/), sessions and
#    logs all live here; nothing is seeded until config.toml lands. It is yours alone
#    (0700; Ermine makes everything in it 0600/0700 at every start).
mkdir -p "$DATA_DIR"
chmod 700 "$DATA_DIR"
ok "home directory $DATA_DIR (0700)"

echo
bold "Ermine is installed."
echo
cat <<EOT
  Launch:      ermine [URL]$( [[ "$OS" == "Darwin" ]] && printf '   (or: open -a Ermine)' )
  Home dir:    $DATA_DIR
  Keys:        qutebrowser's: o / : open the command line, j k scroll, yy yank,
               / search, i insert mode, Esc back to normal, :quit
  Upgrade:     ERMINE_BUNDLE=. ./scripts/install.sh --upgrade   (from a release tarball;
               a running Ermine restarts on the new version with its windows)
  Extras:      :jump (<Space>o), :pr (<Space>p), :term (<Space>T) are built in;
               extras.enabled = false in config.toml turns them off
  Plugins:     :tab-search, :pass, :reader and more ship in the bundle, off; their
               startup lines are in config.toml (or config.example.toml)
EOT
