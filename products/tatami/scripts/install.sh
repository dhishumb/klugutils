#!/usr/bin/env bash
# tatami install script.
#
# Installs two binaries: tatamid (the window manager daemon) and tatami
# (the CLI). Same shape as plyterm's and kludge's installers.
#
# On Linux tatamid is the X11 window manager itself (in dwm's place), and
# the X session starts it (`exec tatamid` in ~/.xinitrc), never this
# script: no launchd, no signing. A running tatamid there is the session:
# stopping it closes every window, so it is never stopped or killed from
# here. It is swapped in place (`tatami hot-swap`, an exec that keeps
# every window) when it can be; otherwise the binaries are installed, the
# way to switch is printed, and the script exits 75, which klug reads as
# "waiting" (see "Linux" below).
#
# Three install modes:
#
#   default   Full install — build (or reuse) release binaries, install
#             and sign them, seed the config if missing, install the
#             launchd agent so tatamid starts at login, start (or
#             restart) the daemon, print the next steps. Safe to re-run.
#
#   --upgrade Binary-only — install and sign the binaries, move a running
#             daemon onto the new build, and stop. No launchd changes; the
#             config is touched only to move a template-default line along
#             with a changed built-in default (migrate_config).
#
#   --rollback (macOS) Back to what the last install replaced, kept beside
#             it: the previous Tatami.app ($APP_DIR/.Tatami.app.prev), or,
#             after the first install of the app, the bare binaries of 1.7
#             and before ($BIN_DIR/.tatamid.prev, .tatami.prev). The agent
#             is pointed at it and tatamid restarted through launchd.
#
#   --migrate Once per Mac (klug migrate runs it): build, stop tatamid,
#             move the three old folders into ~/.klugutils/data/tatami
#             (~/.config/tatami → config/, ~/.local/state/tatami → state/,
#             ~/.tatami → run/, an only config.toml in ~/.tatami joining
#             config/), point the paths config.toml names in the old
#             folders at the new ones (the original kept beside it as
#             config.toml.pre-1.6.1), install, point the launchd agent's log at the new
#             state folder, start tatamid and check that it answers on the
#             new socket and loaded state.json. Any failure moves
#             everything back, restores the binaries and the agent, starts
#             the old daemon and exits non-zero. Run again after success,
#             it is --upgrade.
#
# macOS, 1.8.0: tatamid is the executable of Tatami.app (bundle id
# com.vgupta.tatami, LSUIElement: no Dock icon), with the CLI beside it
# in Contents/MacOS, and $BIN_DIR/tatamid and $BIN_DIR/tatami are links
# into it. Why: macOS keeps a bare binary's Accessibility row by its path,
# and `tccutil reset` cannot drop that row when it goes stale, so the only
# repair was remove-and-re-add by hand in System Settings (klugutils
# docs/plans/grant-once.md, design 7); an app's row is kept by its bundle
# id, which `klug privacy fix` resets. The app goes into APP_DIR (klug
# sets it to the app folder it recorded), else /Applications when it is
# writable, else ~/Applications, as Pluck's installer does; a scratch
# install uses $HOME/Applications, never /Applications. Each install is
# staged and signed as $APP_DIR/.Tatami.app.new and renamed into place;
# the one it replaces is kept as .Tatami.app.prev (--rollback). The first
# install of the app keeps the bare binaries as $BIN_DIR/.tatamid.prev and
# .tatami.prev, points the launchd agent at the app's tatamid and reloads
# it: one cold restart, and one Accessibility grant, since to macOS the
# app is new (`klug privacy fix` walks it through). An install whose two
# binaries are unchanged leaves the app (and the .prev) alone.
# TATAMI_NO_APP=1 installs the two bare binaries as before 1.8.0.
#
# A running tatamid is touched only when its binary changed, and then it
# is hot-swapped: `tatami hot-swap` makes the daemon hand the layout to
# the new build (no window moves; the installer waits for the new
# daemon's `ok` in swap-status next to the socket, and the old one exits
# on that). On macOS the new daemon is always launchd's (`launchctl
# kickstart -k`): macOS charges a process's Accessibility to whoever
# started it, so a tatamid started from this script, a terminal, or a
# daemon a terminal started lacks tatamid's own grant. So nothing here
# starts tatamid by hand there (only TATAMI_NO_SERVICE=1 does), a daemon
# from before 1.6.1 (which spawned its successor itself) gets the cold
# restart through launchd, and a tatamid running outside launchd while
# the agent is loaded (`launchctl print` says "not running") is moved
# under launchd even when its binary is unchanged. The cold restart:
# `tatami quit` saves the layout and un-parks every window, then launchd
# starts the new build, which puts every window back from state.json.
# TATAMI_NO_RELAUNCH=1 leaves a running daemon alone.
#
# Sources for the binaries (checked in order):
#
#   1. $TATAMI_BIN            # directory containing tatamid and tatami
#   2. target/release/*       # output of `cargo build --release`
#   3. cargo build --release  # fresh build (skipped if SKIP_BUILD=1)
#
# Override targets:
#   PREFIX=/usr/local          ./scripts/install.sh   # install to /usr/local/bin
#   BIN_DIR=/some/bin          ./scripts/install.sh   # install exactly there
#   SKIP_BUILD=1               ./scripts/install.sh   # reuse target/release/*
#   TATAMI_BIN=./bundle        ./scripts/install.sh --upgrade
#   TATAMI_SKIP_CODESIGN=1     ./scripts/install.sh   # don't sign (Accessibility re-prompts per build)
#   TATAMI_CODESIGN_CERT=name  ./scripts/install.sh   # sign with this identity, whatever else is set
#   SIGN_IDENTITY=name         ./scripts/install.sh   # klugutils' knob; default below
#   TATAMI_NO_SERVICE=1        ./scripts/install.sh   # don't install the launchd agent
#   TATAMI_NO_RELAUNCH=1       ./scripts/install.sh   # don't touch a running daemon
#   APP_DIR=<dir>              ./scripts/install.sh   # macOS: where Tatami.app goes (see above)
#   TATAMI_NO_APP=1            ./scripts/install.sh   # macOS: bare binaries, no Tatami.app (before 1.8.0)
#   KLUG_SCRATCH=1             ./scripts/install.sh   # scratch HOME: see below
#   KLUG_SCRATCH_LAUNCHD=1     # with KLUG_SCRATCH=1: launchctl, pgrep and pkill are a test's fakes on PATH
#   KLUG_SCRATCH_SYSTEM_APPS=<dir>  # with KLUG_SCRATCH=1: stands in for /Applications (tests)
#   KLUG_MIGRATE_FAIL_AFTER=rewrite|rename|install    # --migrate fails there on purpose (tests)
#
# Why sign: macOS ties the Accessibility grant to the code signature. An
# unsigned (ad-hoc) build has a new identity every time, so the checkbox
# would need re-ticking after every install. The identity is
# TATAMI_CODESIGN_CERT, else SIGN_IDENTITY, else `klugutils-codesign` when
# that identity exists (`klug identity create`), else `tatami-codesign`
# (created here once, in your login keychain). Moving to a new identity
# makes macOS forget the grant once; the installer says so.
#
# KLUG_SCRATCH=1 is for tests in a scratch HOME: ad-hoc signing, no
# certificate, no launchctl, no pgrep/pkill, and tatamid is never started
# (it would manage the real desktop beside yours). HOME and the bin dir
# come from the environment.
#
# Linux. A running tatamid counts only when it was started from
# $BIN_DIR/tatamid (the kernel's /proc/<pid>/exe; a debug or nested one is
# not the window manager), and the CLI reaches it through the socket
# settings in its own environment, so an install from ssh finds it too.
#   - not running (the session runs dwm, or nothing): install; nothing else
#   - 1.6.0 or later, and the binary changed: `tatami hot-swap`, and
#     `ok <version>` in swap-status; same pid, every window where it was
#   - older (it cannot find a replaced binary), or a swap that fails: the
#     binaries are installed, the running one is untouched, the way to
#     switch is printed, exit 75
#   - --migrate while it runs: the folders cannot move under a running
#     window manager, so nothing moves or is installed; exit 75 with the
#     steps (one login on another window manager)

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --migrate) MODE="migrate" ;;
        --rollback) MODE="rollback" ;;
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

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

SCRATCH="${KLUG_SCRATCH:-0}"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="${BIN_DIR:-$PREFIX/bin}"
LABEL="com.vgupta.tatami"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
# klug-paths' root: $KLUG_HOME, else ~/.klugutils. Without a trailing
# slash, so it compares equal to the paths the binary prints.
KLUG_ROOT="${KLUG_HOME:-${HOME%/}/.klugutils}"
KLUG_ROOT="${KLUG_ROOT%/}"
NEW_DIR="$KLUG_ROOT/data/tatami"

BINS=(tatamid tatami)

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# macOS: the tiling daemon under launchd. Linux: the X11 window manager,
# which the X session starts (~/.xinitrc), never this script.
case "$(uname -s)" in
    Darwin) LINUX=0 ;;
    Linux)  LINUX=1 ;;
    *)
        warn "tatami runs on macOS and on Linux (X11); nothing to install on $(uname -s)"
        exit 1
        ;;
esac
# Installed, but the running window manager is the user's to switch:
# klug treats EX_TEMPFAIL as "waiting".
EX_WAITING=75

# sha256 of a file, in hex: shasum where there is one (macOS, most Linux),
# else coreutils' sha256sum (Arch has no shasum on the default PATH, and
# without this the migrate's before/after check compared two empty lists).
sha256_of() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" 2>/dev/null | awk '{print $1}'
    elif command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" 2>/dev/null | awk '{print $1}'
    fi
}
# In-place sed: BSD's -i takes a suffix argument, GNU's must not get one.
sed_inplace() {
    if [[ "$LINUX" == "1" ]]; then sed -i "$@"; else sed -i '' "$@"; fi
}
if [[ "$SCRATCH" == "1" ]]; then
    info "KLUG_SCRATCH=1 — HOME=$HOME, bin dir $BIN_DIR; ad-hoc signing, no launchctl, no daemon"
fi

# macOS: Tatami.app (see the top of this file). DAEMON_PATH is the tatamid
# launchd is to run in the layout this install makes.
USE_APP=0
APP_DIR="${APP_DIR:-}" APP="" APP_EXE="" APP_STAGE="" APP_PREV=""
DAEMON_PATH="$BIN_DIR/tatamid"
if [[ "$LINUX" == "0" ]]; then
    [[ "${TATAMI_NO_APP:-0}" == "1" ]] || USE_APP=1
    if [[ "$SCRATCH" == "1" ]]; then
        SYSTEM_APPS="${KLUG_SCRATCH_SYSTEM_APPS:-}"
    else
        SYSTEM_APPS="/Applications"
    fi
    if [[ -z "$APP_DIR" ]]; then
        if [[ -n "$SYSTEM_APPS" && -d "$SYSTEM_APPS" && -w "$SYSTEM_APPS" ]]; then
            APP_DIR="$SYSTEM_APPS"
        else
            APP_DIR="$HOME/Applications"
        fi
    fi
    APP_DIR="${APP_DIR%/}"
    if [[ "$SCRATCH" == "1" ]]; then
        case "$APP_DIR" in
            /Applications|/Applications/*|"")
                warn "KLUG_SCRATCH=1 with APP_DIR=${APP_DIR:-(empty)}: a scratch install never uses /Applications"
                exit 1 ;;
        esac
    fi
    APP="$APP_DIR/Tatami.app"
    APP_EXE="$APP/Contents/MacOS/tatamid"
    APP_STAGE="$APP_DIR/.Tatami.app.new"
    APP_PREV="$APP_DIR/.Tatami.app.prev"
    [[ "$USE_APP" == "1" ]] && DAEMON_PATH="$APP_EXE"
fi
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister

# 1. Locate or build the binaries.
SOURCE_DIR=""
if [[ "$MODE" == "rollback" ]]; then
    # Nothing is built: the installed CLI answers `paths` below.
    SOURCE_DIR="$BIN_DIR"
elif [[ -n "${TATAMI_BIN:-}" ]]; then
    if [[ -d "$TATAMI_BIN" ]]; then
        SOURCE_DIR="$TATAMI_BIN"
    elif [[ -x "$TATAMI_BIN" ]]; then
        SOURCE_DIR="$(dirname "$TATAMI_BIN")"
    else
        warn "TATAMI_BIN=$TATAMI_BIN — not a dir or executable file"
        exit 1
    fi
    info "using prebuilt binaries from $SOURCE_DIR"
elif [[ "${SKIP_BUILD:-0}" == "1" ]]; then
    SOURCE_DIR="target/release"
    info "SKIP_BUILD=1 — reusing target/release/{tatamid,tatami}"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass TATAMI_BIN=<dir-with-binaries> to skip the build step"
        exit 1
    fi
    info "building release binaries…"
    cargo build --release -p tatamid -p tatami
    SOURCE_DIR="target/release"
    ok "built target/release/{tatamid,tatami}"
fi
for b in "${BINS[@]}"; do
    if [[ ! -x "$SOURCE_DIR/$b" ]]; then
        warn "binary not found at $SOURCE_DIR/$b"
        exit 1
    fi
done

# Where the config and the state are, as the new build resolves them
# (`tatami paths`: the overrides, then ~/.klugutils/data/tatami once it
# exists, then the old folders). A build from before `paths` gets the old
# rule spelled out here.
CONFIG_DIR="" CONFIG_FILE="" STATE_DIR=""
resolve_dirs() {
    local cli="$1" out
    if out="$("$cli" paths 2>/dev/null)" && [[ -n "$out" ]]; then
        CONFIG_FILE="$(printf '%s\n' "$out" | sed -n 's/^config  *//p')"
        STATE_DIR="$(printf '%s\n' "$out" | sed -n 's/^state  *//p')"
    else
        CONFIG_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/tatami/config.toml"
        STATE_DIR="${TATAMI_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/tatami}"
    fi
    CONFIG_DIR="$(dirname "$CONFIG_FILE")"
}
resolve_dirs "$SOURCE_DIR/tatami"

# launchd, pgrep and pkill see the real session even from a scratch HOME,
# so a scratch run never asks them anything (unless a test put fakes of
# them first on PATH: KLUG_SCRATCH_LAUNCHD=1).
FAKE_SESSION=0
[[ "$SCRATCH" == "1" && "${KLUG_SCRATCH_LAUNCHD:-0}" == "1" ]] && FAKE_SESSION=1
real_session() {
    [[ "$SCRATCH" != "1" || "$FAKE_SESSION" == "1" ]]
}
service_loaded() {
    [[ "$LINUX" == "1" ]] && return 1
    real_session || return 1
    launchctl print "gui/$(id -u)/$LABEL" >/dev/null 2>&1
}
daemon_running() {
    if [[ "$LINUX" == "1" ]]; then
        [[ -n "$(wm_pids)" ]]
        return
    fi
    real_session || return 1
    pgrep -a -x tatamid >/dev/null 2>&1
}
# macOS: the pid launchd runs the agent as; empty when it runs none.
launchd_pid() {
    service_loaded || return 0
    launchctl print "gui/$(id -u)/$LABEL" 2>/dev/null \
        | sed -n 's/^[[:space:]]pid = \([0-9][0-9]*\)$/\1/p' | head -1
}
# macOS: a tatamid of ours that launchd did not start while its agent is
# loaded (one started from a terminal, or by a hot swap before 1.6.1):
# macOS checks its Accessibility against that terminal, not tatamid.
orphan_pid() {
    local lp pid
    [[ "$LINUX" == "0" ]] && service_loaded || return 0
    lp="$(launchd_pid)"
    for pid in $(pgrep -u "$(id -u)" -x tatamid 2>/dev/null || true); do
        if [[ "$pid" != "$lp" ]]; then
            printf '%s\n' "$pid"
            return 0
        fi
    done
}
# The running daemon's release, from `tatami ping`; empty with no answer.
running_version() {
    "$BIN_DIR/tatami" ping 2>/dev/null | sed -n 's/^pong: tatamid \([0-9][0-9.]*\).*/\1/p'
}

# Linux: this user's tatamids started from $BIN_DIR/tatamid, one pid per
# line. The kernel's link names the file each was started from (with
# " (deleted)" once an install replaced it); a debug tatamid of a test or
# a nested session is not the window manager, and a scratch run sees only
# its own bin dir's, never the real one.
wm_pids() {
    local pid exe want="$BIN_DIR/tatamid"
    [[ -d "$BIN_DIR" ]] && want="$(cd -P "$BIN_DIR" && pwd)/tatamid"
    for pid in $(pgrep -u "$(id -u)" -x tatamid 2>/dev/null || true); do
        exe="$(readlink "/proc/$pid/exe" 2>/dev/null || true)"
        [[ "${exe% (deleted)}" == "$want" ]] && printf '%s\n' "$pid"
    done
    return 0
}
# The installed CLI, aimed at window manager $1's socket: its HOME,
# KLUG_HOME, XDG_RUNTIME_DIR and TATAMI_SOCK as it has them (from /proc),
# so an install from ssh or a console, with another environment, still
# reaches the one in the X session.
wm_cli() {
    local pid="$1" v val
    local -a env=()
    shift
    for v in HOME KLUG_HOME XDG_RUNTIME_DIR TATAMI_SOCK; do
        val="$(tr '\0' '\n' < "/proc/$pid/environ" 2>/dev/null | sed -n "s/^$v=//p" | head -1)"
        [[ -n "$val" ]] && env+=("$v=$val")
    done
    env -u KLUG_HOME -u XDG_RUNTIME_DIR -u TATAMI_SOCK ${env[@]+"${env[@]}"} "$BIN_DIR/tatami" "$@"
}
# version_ge A B: dotted A >= B.
version_ge() {
    local IFS=. i
    local -a a b
    read -r -a a <<< "$1"
    read -r -a b <<< "$2"
    for i in 0 1 2; do
        (( ${a[i]:-0} > ${b[i]:-0} )) && return 0
        (( ${a[i]:-0} < ${b[i]:-0} )) && return 1
    done
    return 0
}

# Linux: the running window manager, found before anything is installed.
# A tatamid from 1.6.0 on swaps in place to the file at its path; an older
# one asks for "<path> (deleted)" once the file is replaced and cannot.
WM_PID="" WM_VERSION="" WM_CAN_SWAP=0
LINUX_WAITING=0
linux_preflight() {
    local pids reply
    pids="$(wm_pids)"
    [[ -n "$pids" ]] || return 0
    if [[ "$(printf '%s\n' "$pids" | wc -l | tr -d ' ')" != "1" ]]; then
        warn "more than one tatamid runs from $BIN_DIR (pids $(printf '%s' "$pids" | tr '\n' ' ')); one window manager"
        warn "was expected. Nothing installed."
        exit "$EX_WAITING"
    fi
    WM_PID="$pids"
    reply="$(wm_cli "$WM_PID" ping 2>/dev/null || true)"
    WM_VERSION="$(printf '%s\n' "$reply" | sed -n 's/^pong: tatamid \([0-9][0-9.]*\).*/\1/p')"
    if [[ -z "$WM_VERSION" ]]; then
        warn "tatamid (pid $WM_PID) is your window manager but does not answer on its socket."
        warn "Nothing installed; it is left as it is."
        exit "$EX_WAITING"
    fi
    if version_ge "$WM_VERSION" 1.6.0; then WM_CAN_SWAP=1; fi
    info "tatamid $WM_VERSION is your window manager (pid $WM_PID)"
}
# What to do about a window manager that kept running the old build.
linux_how_to_switch() {
    echo
    warn "$1"
    warn "The new build is installed in $BIN_DIR; the running tatamid (pid $WM_PID) is untouched."
    if [[ "$WM_CAN_SWAP" == "1" ]]; then
        warn "Switch in place, every window kept: alt+s u (or \`tatami hot-swap\`)."
        warn "Or end the session (alt+s q closes it and its windows); ~/.xinitrc starts the new"
        warn "tatamid at the next login."
    else
        warn "It cannot swap to a replaced binary (that came in 1.6.0). To switch, end the session:"
        warn "alt+s q (or \`tatami quit\`) closes it and every window in it, and ~/.xinitrc starts"
        warn "the new tatamid at the next login. Every later upgrade swaps in place."
    fi
    LINUX_WAITING=1
}
# Linux: put the window manager on the installed build, in place. Only
# when it runs a file that is no longer installed (its exe link says
# "(deleted)"): a rerun after a 75 still swaps, an unchanged install does
# nothing. Never a stop or a kill.
linux_swap() {
    local exe sock status line
    [[ -n "$WM_PID" ]] || return 0
    exe="$(readlink "/proc/$WM_PID/exe" 2>/dev/null || true)"
    if [[ "$exe" != *" (deleted)" ]]; then
        info "tatamid $WM_VERSION (pid $WM_PID) already runs the installed build"
        return 0
    fi
    if [[ -n "${TATAMI_NO_RELAUNCH:-}" ]]; then
        linux_how_to_switch "TATAMI_NO_RELAUNCH is set: the window manager was not swapped."
        return 0
    fi
    if [[ "$WM_CAN_SWAP" != "1" ]]; then
        linux_how_to_switch "tatamid $WM_VERSION predates swapping in place on Linux."
        return 0
    fi
    sock="$(wm_cli "$WM_PID" socket-path 2>/dev/null)" || sock=""
    if [[ -z "$sock" ]]; then
        linux_how_to_switch "could not ask tatamid for its socket."
        return 0
    fi
    status="${sock%/*}/swap-status"
    rm -f "$status"
    # The reply can be cut by the exec itself; the status file decides.
    wm_cli "$WM_PID" hot-swap >/dev/null 2>&1 || true
    for _ in $(seq 1 40); do
        if [[ -s "$status" ]]; then
            read -r line < "$status"
            case "$line" in
                ok*)
                    if kill -0 "$WM_PID" 2>/dev/null; then
                        ok "swapped the window manager in place to tatamid ${line#ok } (pid $WM_PID, no window moved)"
                        return 0
                    fi
                    linux_how_to_switch "tatamid said ok, but pid $WM_PID is gone."
                    return 0 ;;
                *)
                    linux_how_to_switch "hot swap failed: ${line#failed }"
                    return 0 ;;
            esac
        fi
        sleep 0.25
    done
    linux_how_to_switch "no word from tatamid after 10 s (its output goes where ~/.xinitrc sends it)."
}

# 2. Install, remembering each unsigned build's hash: the installed copy
# is re-signed below, so its bytes never match a fresh build, and the
# hash is what tells the relaunch step whether the daemon changed.
binary_changed() {
    local src="$1" sidecar="$2" new old
    new="$(sha256_of "$src")" || return 0
    [[ -n "$new" && -r "$sidecar" ]] || return 0
    old="$(cat "$sidecar" 2>/dev/null)" || return 0
    [[ "$new" != "$old" ]]
}

# The identity the installed tatamid is signed with now, if any.
current_signer() {
    [[ "$LINUX" == "0" && -x "$BIN_DIR/tatamid" ]] || return 0
    # Unsigned or ad hoc: no Authority line, and codesign exits non-zero.
    { codesign -dvv "$BIN_DIR/tatamid" 2>&1 || true; } | sed -n 's/^Authority=//p' | head -1
}

# Linux: a new file renamed over the old one. Writing into the file a
# running tatamid was started from fails (ETXTBSY), and after the rename
# the running daemon keeps its own copy until it swaps. The same bytes
# (nothing is signed there) are left alone: a new copy would make the
# window manager's file "(deleted)" and swap it for nothing.
put_binary() {
    if [[ "$LINUX" == "1" ]]; then
        local tmp="${2%/*}/.${2##*/}.new" have
        if [[ -f "$2" ]] && have="$(sha256_of "$2")" && [[ -n "$have" && "$have" == "$(sha256_of "$1")" ]]; then
            return 0
        fi
        install -m 755 "$1" "$tmp" && mv -f "$tmp" "$2"
    else
        # A link into Tatami.app (TATAMI_NO_APP=1 after 1.8.0): replaced,
        # never written through.
        if [[ -L "$2" ]]; then rm -f "$2"; fi
        install -m 755 "$1" "$2"
    fi
}

DAEMON_CHANGED=0
install_binaries() {
    local b sidecar changed hash
    if [[ "$USE_APP" == "1" ]]; then install_app; return; fi
    PREV_SIGNER="$(current_signer)"
    mkdir -p "$BIN_DIR"
    for b in "${BINS[@]}"; do
        sidecar="$BIN_DIR/.$b.sha256"
        changed=0
        if binary_changed "$SOURCE_DIR/$b" "$sidecar"; then changed=1; fi
        [[ "$b" == "tatamid" ]] && DAEMON_CHANGED=$changed
        put_binary "$SOURCE_DIR/$b" "$BIN_DIR/$b"
        if hash="$(sha256_of "$SOURCE_DIR/$b")" && [[ -n "$hash" ]]; then
            printf '%s\n' "$hash" > "$sidecar" || rm -f "$sidecar"
        else
            rm -f "$sidecar"
        fi
        if [[ "$changed" == "1" ]]; then
            ok "installed $BIN_DIR/$b"
        else
            ok "installed $BIN_DIR/$b (unchanged)"
        fi
    done
    sign_for_tcc
    app_aside
    smoke_test
}

# 3. Sign with a stable self-signed identity (see the header). The cert
# shape and keychain steps are the ones plyterm's installer settled on:
# non-critical keyUsage/extendedKeyUsage, PKCS#12 with a fixed local
# password, user-domain trust (one password/Touch ID prompt, once).
create_codesign_cert() {
    local cert="$1"
    info "creating '$cert' self-signed code-signing cert (one-time)…"
    info "macOS may ask for your password to mark it as trusted."
    local ossl="openssl"
    if [[ -x /usr/bin/openssl ]]; then ossl="/usr/bin/openssl"; fi
    local tmpdir conf
    tmpdir="$(mktemp -d)"
    conf="$tmpdir/openssl.cnf"
    cat > "$conf" <<EOF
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
EOF
    if ! "$ossl" req -x509 -newkey rsa:2048 -nodes -days 3650 \
            -keyout "$tmpdir/key.pem" -out "$tmpdir/cert.pem" \
            -config "$conf" >/dev/null 2>&1; then
        warn "openssl req failed — cert NOT created"; rm -rf "$tmpdir"; return 1
    fi
    local p12_pass="tatami-codesign-installer"
    if ! "$ossl" pkcs12 -export -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" -password "pass:$p12_pass" -name "$cert" >/dev/null 2>&1; then
        warn "openssl pkcs12 failed — cert NOT created"; rm -rf "$tmpdir"; return 1
    fi
    local login_kc="$HOME/Library/Keychains/login.keychain-db"
    # codesign alone may use the key; it asks once ("Always Allow") on the
    # first signing. Never -A: whatever this identity signs gets the
    # Accessibility grant, so an app that can sign with it can take it.
    if ! security import "$tmpdir/bundle.p12" -k "$login_kc" -P "$p12_pass" \
            -T /usr/bin/codesign >/dev/null 2>&1; then
        warn "security import failed — cert NOT created"; rm -rf "$tmpdir"; return 1
    fi
    security add-trusted-cert -r trustRoot -p codeSign -k "$login_kc" "$tmpdir/cert.pem" >/dev/null 2>&1 \
        || warn "trust setup didn't complete (re-run install.sh to retry)"
    rm -rf "$tmpdir"
    if security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$cert\""; then
        ok "created '$cert' in your login keychain"
        return 0
    fi
    warn "cert imported but not visible as a code-signing identity"
    return 1
}

has_identity() {
    security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$1\""
}

# TATAMI_CODESIGN_CERT, else SIGN_IDENTITY, else klugutils' shared
# identity when this Mac has it, else tatami's own.
sign_identity() {
    if [[ -n "${TATAMI_CODESIGN_CERT:-}" ]]; then
        printf '%s\n' "$TATAMI_CODESIGN_CERT"
    elif [[ -n "${SIGN_IDENTITY:-}" ]]; then
        printf '%s\n' "$SIGN_IDENTITY"
    elif has_identity klugutils-codesign; then
        printf 'klugutils-codesign\n'
    else
        printf 'tatami-codesign\n'
    fi
}

sign_for_tcc() {
    local b failed=0 cert
    # X has no Accessibility grant to keep: nothing to sign.
    [[ "$LINUX" == "1" ]] && return
    if [[ "${TATAMI_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "TATAMI_SKIP_CODESIGN=1 — skipping signing (Accessibility will re-prompt after each install)"
        return
    fi
    if [[ "$SCRATCH" == "1" ]]; then
        for b in "${BINS[@]}"; do
            codesign --force --sign - --identifier "$LABEL" "$BIN_DIR/$b" 2>/dev/null \
                || { warn "ad-hoc codesign failed for $BIN_DIR/$b"; failed=1; }
        done
        [[ "$failed" == "0" ]] && ok "signed binaries ad hoc (KLUG_SCRATCH=1)"
        return
    fi
    cert="$(sign_identity)"
    if ! has_identity "$cert"; then
        if [[ "$cert" == "tatami-codesign" ]]; then
            create_codesign_cert "$cert" || return
        else
            info "no '$cert' code-signing identity in your login keychain — skipping signing"
            return
        fi
    fi
    # Whether macOS still grants Accessibility is measured, not promised:
    # verify_daemon below asks tatamid (`tatami ping`), and a klug run
    # checks it after its installers (`klug privacy status`).
    if [[ -n "${KLUG:-}" ]]; then
        info "signing binaries with '${cert}'…"
    else
        info "signing binaries with '${cert}' (\`tatami ping\` below says whether Accessibility is granted)…"
    fi
    for b in "${BINS[@]}"; do
        if ! codesign --force --sign "$cert" --identifier "$LABEL" "$BIN_DIR/$b" 2>/dev/null; then
            warn "codesign failed for $BIN_DIR/$b"; failed=1
            continue
        fi
        # klug's Keychain grant (klugutils docs/plans/klug-one-password.md): in a
        # klug run, adds this build to the product's Keychain items so macOS
        # doesn't ask for them; a no-op (`:`) otherwise. Never fails the install.
        "${KLUG_GRANT:-:}" "$BIN_DIR/$b" || true
    done
    [[ "$failed" == "0" ]] || return 0
    ok "signed binaries with '$cert'"
    # The daemon's signature is what the Accessibility grant belongs to.
    if [[ -n "${PREV_SIGNER:-}" && "$PREV_SIGNER" != "$cert" ]]; then
        echo
        warn "tatamid is now signed by '$cert' (it was '$PREV_SIGNER'). macOS ties the"
        warn "Accessibility grant to the signature, so it has forgotten tatami's. That is"
        warn "expected, once per Mac: tick tatamid again in System Settings → Privacy &"
        warn "Security → Accessibility (opened for you once the daemon is up)."
        echo
    fi
}

# 3a. macOS: Tatami.app (see the top of this file).
APP_SWAPPED=0      # this run renamed a new Tatami.app into place
APP_HAD=0          # ... and kept the one it replaced as .Tatami.app.prev
APP_DIR_MADE=0     # this run made $APP_DIR
KEPT_BARE=()       # bare binaries this run kept as $BIN_DIR/.<name>.prev
STAGED_VERSION=""

# The identity Tatami.app is signed with now, if any.
app_signer() {
    [[ -d "$APP" ]] || return 0
    { codesign -dvv "$APP" 2>&1 || true; } | sed -n 's/^Authority=//p' | head -1
}

# Both binaries are the ones installed, in an app signed as this install
# would sign it: nothing to do, and the .prev of the last real change stays
# for --rollback.
app_unchanged() {
    [[ "$DAEMON_CHANGED" == "0" && "$1" == "0" ]] || return 1
    [[ -x "$APP_EXE" && -x "$APP/Contents/MacOS/tatami" && -f "$APP/Contents/Info.plist" ]] || return 1
    [[ "${TATAMI_SKIP_CODESIGN:-0}" == "1" ]] && return 0
    codesign --verify --strict "$APP" >/dev/null 2>&1 || return 1
    [[ "$SCRATCH" == "1" ]] && return 0
    [[ "$(app_signer)" == "$(sign_identity)" ]]
}

app_info_plist() {
    cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>Tatami</string>
	<key>CFBundleExecutable</key>
	<string>tatamid</string>
	<key>CFBundleIdentifier</key>
	<string>$LABEL</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Tatami</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$1</string>
	<key>CFBundleVersion</key>
	<string>$1</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
EOF
}

# The CLI first (nested code is signed before what holds it), then the app
# under the bundle id, which is what macOS keeps the Accessibility grant
# under. 1 when signing was asked for and failed: the install stops there.
sign_app() {
    local app="$1" cert cli="$1/Contents/MacOS/tatami"
    if [[ "${TATAMI_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "TATAMI_SKIP_CODESIGN=1 — Tatami.app is not signed (Accessibility will re-prompt after each install)"
        return 0
    fi
    if [[ "$SCRATCH" == "1" ]]; then
        if codesign --force --sign - --identifier "$LABEL.cli" "$cli" 2>/dev/null \
            && codesign --force --sign - --identifier "$LABEL" "$app" 2>/dev/null; then
            ok "signed Tatami.app ad hoc (KLUG_SCRATCH=1)"
            return 0
        fi
        warn "ad-hoc codesign failed for $app"
        return 1
    fi
    cert="$(sign_identity)"
    if ! has_identity "$cert"; then
        if [[ "$cert" == "tatami-codesign" ]]; then
            create_codesign_cert "$cert" || return 0
        else
            info "no '$cert' code-signing identity in your login keychain — skipping signing"
            return 0
        fi
    fi
    info "signing Tatami.app with '$cert'…"
    if ! codesign --force --sign "$cert" --identifier "$LABEL.cli" "$cli" 2>/dev/null \
        || ! codesign --force --sign "$cert" --identifier "$LABEL" "$app" 2>/dev/null; then
        warn "codesign failed for $app"
        return 1
    fi
    # klug's Keychain grant (klugutils docs/plans/klug-one-password.md), as
    # for the bare binaries; Tatami has no Keychain items, so it is a no-op.
    "${KLUG_GRANT:-:}" "$app" || true
    if ! codesign --verify --strict "$app" 2>/dev/null; then
        warn "Tatami.app does not verify after signing (\`codesign --verify --strict --verbose $app\`)"
        return 1
    fi
    ok "signed Tatami.app with '$cert'"
    if [[ -n "${PREV_SIGNER:-}" && "$PREV_SIGNER" != "$cert" ]]; then
        echo
        warn "Tatami is now signed by '$cert' (tatamid was '$PREV_SIGNER'). macOS ties the"
        warn "Accessibility grant to the signature, so it has forgotten tatami's: switch Tatami"
        warn "on again in System Settings → Privacy & Security → Accessibility."
        echo
    fi
}

# Builds and signs $APP_STAGE from the two binaries. Nothing installed
# changes here.
stage_app() {
    local version
    version="$("$SOURCE_DIR/tatami" --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -1)"
    if [[ -z "$version" ]]; then
        warn "\`$SOURCE_DIR/tatami --version\` names no version"
        return 1
    fi
    if [[ ! -d "$APP_DIR" ]]; then
        mkdir -p "$APP_DIR" || return 1
        APP_DIR_MADE=1
    fi
    rm -rf "$APP_STAGE"
    mkdir -p "$APP_STAGE/Contents/MacOS" || return 1
    install -m 755 "$SOURCE_DIR/tatamid" "$APP_STAGE/Contents/MacOS/tatamid" || return 1
    install -m 755 "$SOURCE_DIR/tatami" "$APP_STAGE/Contents/MacOS/tatami" || return 1
    app_info_plist "$version" > "$APP_STAGE/Contents/Info.plist" || return 1
    printf 'APPL????' > "$APP_STAGE/Contents/PkgInfo" || return 1
    sign_app "$APP_STAGE" || return 1
    if ! "$APP_STAGE/Contents/MacOS/tatami" --version >/dev/null 2>&1; then
        warn "the staged \`tatami --version\` does not run"
        return 1
    fi
    STAGED_VERSION="$version"
}

# Two renames: the installed app to .Tatami.app.prev, the staged one into
# its place. Either failing leaves the installed one where it was.
swap_app() {
    rm -rf "$APP_PREV"
    if [[ -e "$APP" || -L "$APP" ]]; then
        if ! mv "$APP" "$APP_PREV"; then
            rm -rf "$APP_STAGE"
            warn "could not move $APP aside; nothing was changed"
            exit 1
        fi
        APP_HAD=1
    fi
    if ! mv "$APP_STAGE" "$APP"; then
        if [[ "$APP_HAD" == "1" ]]; then mv "$APP_PREV" "$APP" || true; fi
        rm -rf "$APP_STAGE"
        warn "could not rename $APP_STAGE to $APP; the installed one is as it was"
        exit 1
    fi
    APP_SWAPPED=1
    touch "$APP"
    if [[ "$APP_HAD" == "1" ]]; then
        ok "installed $APP $STAGED_VERSION (the one it replaced is kept as $APP_PREV)"
    else
        ok "installed $APP $STAGED_VERSION"
    fi
    # LaunchServices learns the bundle id now, not at some later scan:
    # `tccutil reset Accessibility com.vgupta.tatami` finds the app through
    # it. (Ermine's installer does the same.)
    if [[ "$SCRATCH" != "1" && -x "$LSREGISTER" ]]; then
        "$LSREGISTER" -f "$APP" >/dev/null 2>&1 || true
    fi
}

# $BIN_DIR/tatamid and tatami become links into the app, each made beside
# its place and renamed over it, so the path is never missing (the agent
# may still name it). A bare binary there (1.7 and before) is kept as
# .<name>.prev for --rollback: a second name for the same file, made
# before the rename.
link_into_app() {
    local b dst tmp
    for b in "${BINS[@]}"; do
        dst="$BIN_DIR/$b"
        if [[ -e "$dst" && ! -L "$dst" ]]; then
            rm -f "$BIN_DIR/.$b.prev"
            if ! { ln "$dst" "$BIN_DIR/.$b.prev" 2>/dev/null || cp -p "$dst" "$BIN_DIR/.$b.prev"; }; then
                warn "could not keep $dst as $BIN_DIR/.$b.prev; it is left as it was"
                exit 1
            fi
            KEPT_BARE+=("$b")
        fi
        tmp="$BIN_DIR/.$b.link.new"
        rm -f "$tmp"
        if ! { ln -s "$APP/Contents/MacOS/$b" "$tmp" && mv -f "$tmp" "$dst"; }; then
            rm -f "$tmp"
            warn "could not link $dst to $APP/Contents/MacOS/$b"
            exit 1
        fi
    done
    if (( ${#KEPT_BARE[@]} )); then
        ok "kept the bare binaries as $BIN_DIR/.tatamid.prev and .tatami.prev (\`scripts/install.sh --rollback\` puts them back)"
    fi
    ok "linked $BIN_DIR/tatamid and $BIN_DIR/tatami → $APP/Contents/MacOS/"
}

install_app() {
    local b hash cli_changed=0
    PREV_SIGNER="$(current_signer)"
    mkdir -p "$BIN_DIR"
    if binary_changed "$SOURCE_DIR/tatamid" "$BIN_DIR/.tatamid.sha256"; then DAEMON_CHANGED=1; fi
    if binary_changed "$SOURCE_DIR/tatami" "$BIN_DIR/.tatami.sha256"; then cli_changed=1; fi
    if app_unchanged "$cli_changed"; then
        ok "$APP is unchanged"
    else
        if ! stage_app; then
            rm -rf "$APP_STAGE"
            [[ "$APP_DIR_MADE" == "1" ]] && rmdir "$APP_DIR" 2>/dev/null
            warn "Tatami.app was not built; nothing installed was changed"
            exit 1
        fi
        swap_app
    fi
    link_into_app
    for b in "${BINS[@]}"; do
        if hash="$(sha256_of "$SOURCE_DIR/$b")" && [[ -n "$hash" ]]; then
            printf '%s\n' "$hash" > "$BIN_DIR/.$b.sha256" || rm -f "$BIN_DIR/.$b.sha256"
        else
            rm -f "$BIN_DIR/.$b.sha256"
        fi
    done
    smoke_test
}

# The bare layout (TATAMI_NO_APP=1, --rollback to it): an installed
# Tatami.app goes aside as .Tatami.app.prev, so launchd, klug and System
# Settings see one tatamid.
app_aside() {
    [[ "$LINUX" == "0" && "$USE_APP" == "0" && -d "$APP" ]] || return 0
    rm -rf "$APP_PREV"
    if mv "$APP" "$APP_PREV"; then
        ok "moved $APP aside as $APP_PREV (the bare layout runs $BIN_DIR/tatamid)"
    else
        warn "could not move $APP aside"
    fi
}

# 4. Smoke test and PATH shadow check.
smoke_test() {
    local version_out resolved
    if version_out="$("$BIN_DIR/tatami" --version 2>&1)"; then
        ok "smoke test: $version_out"
    else
        warn "smoke test failed — \`$BIN_DIR/tatami --version\` did not run cleanly"
    fi
    if resolved="$(command -v tatami 2>/dev/null)" && [[ -n "$resolved" ]] && ! [[ "$resolved" -ef "$BIN_DIR/tatami" ]]; then
        echo
        warn "\`tatami\` on your PATH is NOT the one just installed:"
        warn "    runs:      $resolved"
        warn "    installed: $BIN_DIR/tatami"
        warn "Put $BIN_DIR earlier in PATH, or remove the other copy."
    fi
}

# 5. The running daemon. Hot swap first: the daemon hands over to the new
# build (Linux: an exec in place; macOS: launchd starts it) and the new
# one writes `ok <version>` to swap-status next to the socket (the old
# one writes `failed <why>` and keeps serving). A daemon that does not
# know the command, one from before 1.6.1 on macOS, or a failed swap,
# falls back to the cold restart through launchd: `quit` saves state and
# un-parks every window first, and the new build puts them back from
# state.json.
hot_swap_daemon() {
    local sock status out line pid ver
    sock="$("$BIN_DIR/tatami" socket-path 2>/dev/null)" || return 1
    status="${sock%/*}/swap-status"
    pid="$(pgrep -u "$(id -u)" -x tatamid | head -1)"
    if [[ "$LINUX" == "0" ]]; then
        ver="$(running_version)"
        if [[ -z "$ver" ]] || ! version_ge "$ver" 1.6.1; then
            info "tatamid ${ver:-(not answering)} would start the new build itself, and macOS would charge it to"
            info "the terminal that started it: restarting it through launchd instead"
            return 1
        fi
        if ! service_loaded; then
            info "no launchd agent is loaded, and only launchd may start tatamid: restarting instead"
            return 1
        fi
    fi
    rm -f "$status"
    if ! out="$("$BIN_DIR/tatami" hot-swap 2>&1)"; then
        case "$out" in
            *"unknown command"*)
                info "the running daemon predates hot swap — restarting it instead"
                return 1 ;;
            *) ;;   # the reply can be cut by the exec itself; the status file decides
        esac
    fi
    for _ in $(seq 1 40); do
        if [[ -s "$status" ]]; then
            read -r line < "$status"
            case "$line" in
                ok*)
                    if [[ "$LINUX" == "0" ]]; then
                        # The old one exits on the new one's word; launchd's
                        # is the only one left.
                        for _ in $(seq 1 20); do
                            kill -0 "$pid" 2>/dev/null && [[ "$pid" != "$(launchd_pid)" ]] || break
                            sleep 0.25
                        done
                        ok "hot-swapped the running daemon to tatamid ${line#ok } (pid $pid → $(launchd_pid), started by launchd; no window moved)"
                    else
                        ok "hot-swapped the running daemon to tatamid ${line#ok } (pid $pid → $(pgrep -u "$(id -u)" -x tatamid | tail -1), no window moved)"
                    fi
                    return 0 ;;
                *)   warn "hot swap failed: ${line#failed }"; return 1 ;;
            esac
        fi
        sleep 0.25
    done
    warn "no word from the daemon after 10 s — see $STATE_DIR/log/tatamid.log"
    return 0
}
# `tatami quit` (saves the layout, un-parks every window; launchd does not
# restart a clean exit), then SIGTERM if it will not go. $1 is the CLI to
# ask: the old one before an install, the new one after.
stop_daemon() {
    local cli="$1"
    # Linux: stopping the window manager ends the X session. Never.
    [[ "$LINUX" == "1" ]] && return 1
    daemon_running || return 0
    "$cli" quit >/dev/null 2>&1 || pkill -TERM -x tatamid 2>/dev/null || true
    for _ in $(seq 1 40); do
        daemon_running || return 0
        sleep 0.25
    done
    pkill -TERM -x tatamid 2>/dev/null || true
    for _ in $(seq 1 20); do
        daemon_running || return 0
        sleep 0.25
    done
    return 1
}
restart_daemon() {
    local orphan
    if [[ "$LINUX" == "1" ]]; then linux_swap; return; fi
    if agent_stale; then move_agent; return; fi
    if [[ -n "${TATAMI_NO_RELAUNCH:-}" ]]; then return; fi
    if ! daemon_running; then return; fi
    orphan="$(orphan_pid)"
    if [[ -n "$orphan" ]]; then
        warn "tatamid (pid $orphan) runs outside launchd (launchctl calls $LABEL \"not running\"):"
        warn "a terminal started it, or a hot swap before 1.6.1 did, so macOS checks its Accessibility"
        warn "against that terminal and tatamid's own grant does not apply. Moving it under launchd."
    elif [[ "$DAEMON_CHANGED" != "1" ]]; then
        info "the running daemon is unchanged — nothing to restart"
        return
    fi
    if hot_swap_daemon; then return; fi
    # Without an agent nothing may start the new build here (see
    # start_daemon_by_hand): leave the running one be rather than stop it.
    if ! service_loaded && [[ "${TATAMI_NO_SERVICE:-0}" != "1" ]]; then
        warn "no launchd agent is loaded, so nothing here may start tatamid: the running one (pid"
        warn "$(pgrep -u "$(id -u)" -x tatamid | head -1)) keeps the old build. \`tatami service install\`, then \`tatami hot-swap\`."
        return
    fi
    info "restarting the running daemon on the new build (layout is saved and restored)…"
    stop_daemon "$BIN_DIR/tatami" || true
    if service_loaded; then
        launchctl kickstart "gui/$(id -u)/$LABEL" >/dev/null 2>&1 || true
        ok "launchd restarted tatamid"
    else
        start_daemon_by_hand
    fi
}
# macOS: a path with its folder's links resolved but not its own name, so
# $BIN_DIR/tatamid stays itself when it links into the app.
dir_real() {
    local d
    d="$(cd -P "$(dirname "$1")" 2>/dev/null && pwd)" || { printf '%s\n' "$1"; return 0; }
    printf '%s/%s\n' "$d" "$(basename "$1")"
}
# What launchd runs for the agent, one a line: the loaded job's program
# (`launchctl print`) and the plist's. Either is left out when unknown.
agent_programs() {
    if service_loaded; then
        launchctl print "gui/$(id -u)/$LABEL" 2>/dev/null \
            | sed -n 's/^[[:space:]]program = //p' | head -1
    fi
    if [[ -f "$PLIST" ]]; then
        /usr/bin/plutil -extract ProgramArguments.0 raw -o - "$PLIST" 2>/dev/null || true
    fi
}
# The agent runs another tatamid than this layout's ($DAEMON_PATH): the
# first install of Tatami.app (it ran $BIN_DIR/tatamid), or a way back to
# the bare binaries. The program is in $STALE_PROGRAM.
STALE_PROGRAM=""
agent_stale() {
    local p want
    [[ "$LINUX" == "0" ]] || return 1
    want="$(dir_real "$DAEMON_PATH")"
    while IFS= read -r p; do
        [[ -n "$p" ]] || continue
        if [[ "$(dir_real "$p")" != "$want" ]]; then
            STALE_PROGRAM="$p"
            return 0
        fi
    done < <(agent_programs)
    return 1
}
# The agent out and in again, so launchd reads the plist's new program.
# bootout returns before launchd has let go of the job, and a bootstrap of
# a label still on its way out fails: wait for it to go, try three times,
# and believe `launchctl print`.
reload_agent() {
    local gui n
    gui="gui/$(id -u)"
    launchctl bootout "$gui/$LABEL" >/dev/null 2>&1 || true
    for (( n=0; n<100; n++ )); do
        launchctl print "$gui/$LABEL" >/dev/null 2>&1 || break
        sleep 0.1
    done
    for n in 1 2 3; do
        launchctl bootstrap "$gui" "$PLIST" >/dev/null 2>&1
        if launchctl print "$gui/$LABEL" >/dev/null 2>&1; then return 0; fi
        if (( n < 3 )); then sleep 2; fi
    done
    printf '\n\033[31m✗ the launchd agent %s is NOT loaded: tatami is not running and will not\n' "$LABEL" >&2
    printf '  start at login. Load it by hand:\n\n      launchctl bootstrap %s %s\033[0m\n\n' "$gui" "$PLIST" >&2
    return 1
}
# The agent ran another tatamid: its plist is written for this layout's,
# and, with the daemon running, the agent reloaded. launchd takes a new
# program only when it loads an agent, so this is a cold restart (`quit`
# saves the layout and un-parks every window, the new tatamid puts them
# back), never a hot swap, which would leave launchd on the old program.
# To macOS the new program is a new client: its Accessibility is asked
# for once (`tatami ping` says; `klug privacy fix` walks it through).
move_agent() {
    info "launchd's agent runs $STALE_PROGRAM; this install's tatamid is $DAEMON_PATH"
    if ! "$BIN_DIR/tatami" service write-plist >/dev/null; then
        warn "could not rewrite $PLIST; launchd still runs $STALE_PROGRAM"
        return 0
    fi
    ok "pointed $PLIST at $DAEMON_PATH"
    if ! service_loaded; then
        info "the agent is not loaded: launchd reads it at the next login (\`tatami service install\` loads it now)"
        return 0
    fi
    if [[ -n "${TATAMI_NO_RELAUNCH:-}" ]]; then
        info "TATAMI_NO_RELAUNCH is set: launchd runs $STALE_PROGRAM until the next login or \`tatami service install\`"
        return 0
    fi
    if ! daemon_running; then
        info "tatamid is not running (it was quit): launchd starts $DAEMON_PATH at the next login, or now with \`tatami service install\`"
        return 0
    fi
    info "restarting tatamid as $DAEMON_PATH (the layout is saved, every window un-parked, then put back)…"
    stop_daemon "$BIN_DIR/tatami" || warn "tatamid would not stop; reloading the agent anyway"
    if reload_agent; then
        ok "launchd started $DAEMON_PATH ($LABEL reloaded)"
        if [[ "$USE_APP" == "1" ]]; then
            info "to macOS, Tatami.app is a new app: it asks for Accessibility once (switch Tatami on); a"
            info "\`tatamid\` entry left in that list from before is harmless and can be removed with −"
        fi
        if [[ "$MODE" != "full" && "$SCRATCH" != "1" ]]; then verify_daemon || true; fi
    fi
}

# The daemon must answer before this script calls itself done: a launchd
# job that never came up, or a build without Accessibility, is the first
# thing a new install runs into, and silence here is what makes it look
# like "the install did not start the server".
verify_daemon() {
    local reply=""
    for _ in $(seq 1 40); do
        if reply="$("$BIN_DIR/tatami" ping 2>/dev/null)"; then break; fi
        reply=""
        sleep 0.25
    done
    if [[ -z "$reply" ]]; then
        warn "tatamid is not answering on its socket after 10 s — see $STATE_DIR/log/tatamid.log"
        warn "and \`tatami service status\`; \`tatami service start\` starts it"
        return 1
    fi
    ok "tatamid is running: ${reply#pong: }"
    case "$reply" in
        *"NOT granted"*)
            # What System Settings lists: the app, or the bare binary.
            local what=tatamid
            [[ "$USE_APP" == "1" ]] && what=Tatami
            if [[ -n "${KLUG:-}" ]]; then
                # klug checks every grant after its installers and walks
                # this one through (`klug privacy fix`): one Settings window.
                info "tatamid cannot manage windows until $what is switched on under System Settings →"
                info "Privacy & Security → Accessibility; klug walks you through it at the end of this run"
            else
                warn "tatamid cannot manage windows until $what is switched on under System Settings →"
                warn "Privacy & Security → Accessibility (opening it now); the daemon notices by itself"
                open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" 2>/dev/null || true
            fi
            ;;
    esac
}
DAEMON_NOT_STARTED=0
start_daemon_by_hand() {
    if [[ "$LINUX" == "1" ]]; then
        info "the X session starts tatamid (~/.xinitrc); this script never does"
        return
    fi
    if [[ "$SCRATCH" == "1" && "$FAKE_SESSION" != "1" ]]; then
        info "KLUG_SCRATCH=1 — not starting tatamid (it would manage the real desktop)"
        DAEMON_NOT_STARTED=1
        return
    fi
    # macOS charges a process's Accessibility to whoever started it: one
    # started here is this terminal's, and the grant ticked for tatamid
    # does not apply. launchd starts it, unless TATAMI_NO_SERVICE=1 asked
    # for no agent.
    if [[ "${TATAMI_NO_SERVICE:-0}" != "1" ]]; then
        if [[ -f "$PLIST" ]] && "$BIN_DIR/tatami" service start >/dev/null 2>&1; then
            ok "launchd started tatamid (\`tatami service start\`), not this terminal"
        else
            warn "launchd could not start tatamid (no agent at $PLIST, or \`tatami service start\` failed)."
            warn "Not starting it from this terminal: macOS would check its Accessibility against the"
            warn "terminal, not tatamid. \`tatami service install\` sets launchd up and starts it."
            DAEMON_NOT_STARTED=1
        fi
        return
    fi
    warn "TATAMI_NO_SERVICE=1: starting tatamid from this terminal, which macOS asks Accessibility of"
    mkdir -p "$STATE_DIR/log"
    # Fully detached: no inherited stdio, or a pipeline running this script
    # (`install.sh | tee`) would wait on the daemon forever.
    # The subshell closes its own stdio before exec'ing the daemon, so a
    # pipeline running this script never waits on tatamid.
    (
        exec </dev/null >>"$STATE_DIR/log/tatamid.log" 2>&1
        cd "$HOME" && RUST_LOG="${RUST_LOG:-info}" exec nohup "$BIN_DIR/tatamid"
    ) &
    disown 2>/dev/null || true
    ok "started tatamid (log: $STATE_DIR/log/tatamid.log)"
}

# A config seeded from an older template carries the old defaults as plain
# lines, comment and all. When a built-in default moves (1.0 → dwm's
# master and stack), those lines would pin the old behaviour for good, so
# a line still wearing the template's own comment is moved along with the
# default; a line the user rewrote is a choice and stays.
migrate_config() {
    local f="$1" changed=0
    [[ -f "$f" ]] || return 0
    if grep -qE '^default = "h_tiles" +# .*h_accordion' "$f"; then
        sed_inplace -E 's|^default = "h_tiles" +# .*|default = "h_master"         # dwm: one master window, the rest stacked beside it; "h_tiles" for i3 columns|' "$f"
        changed=1
    fi
    if grep -qE '^attach = "master" +# .*"stack" puts it atop the stack' "$f"; then
        sed_inplace -E 's|^attach = "master" +# .*|attach = "stack"             # a new window goes to the top of the stack, the master stays; "master" makes it the master (dwm)|' "$f"
        changed=1
    fi
    if grep -qE '^new_window = "own-workspace" +# .*"tile" opens it beside' "$f"; then
        sed_inplace -E 's|^new_window = "own-workspace" +# .*|new_window = "tile"          # a new window joins the visible workspace; "own-workspace" gives it one of its own|' "$f"
        changed=1
    fi
    if (( changed )); then
        ok "moved $f to the current defaults (h_master, attach = \"stack\", new_window = \"tile\"); edit it back for i3"
    fi
}

finish_upgrade() {
    migrate_config "$CONFIG_FILE"
    restart_daemon
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *) echo; warn "$BIN_DIR is not on your PATH. Add it:"; echo "    export PATH=\"$BIN_DIR:\$PATH\"" ;;
    esac
    echo
    bold "tatami upgraded."
    if [[ "$LINUX" == "1" && -z "$WM_PID" ]]; then
        info "tatamid is not running; the X session starts it (~/.xinitrc: exec tatamid)"
    fi
    linux_exit
}
# Linux: 75 when the window manager is still on the old build.
linux_exit() {
    if [[ "$LINUX" == "1" && "$LINUX_WAITING" == "1" ]]; then exit "$EX_WAITING"; fi
}

# --- --migrate ----------------------------------------------------------
#
# The three old folders, as tatami found them before klugutils (klug-paths'
# tatami_legacy_*_dir): the config folder ($XDG_CONFIG_HOME when not
# empty), the state folder ($XDG_STATE_HOME when set), and ~/.tatami (the
# socket's run/, and the oldest config.toml).
OLD_CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/tatami"
if [[ -n "${XDG_STATE_HOME+set}" ]]; then
    OLD_STATE="$XDG_STATE_HOME/tatami"
else
    OLD_STATE="$HOME/.local/state/tatami"
fi
OLD_HOME_DIR="$HOME/.tatami"
STAGE="$KLUG_ROOT/data/.tatami.migrating"

MIG_ACTIVE=0          # a failure from here on rolls everything back
MIG_BACKUP=""         # the old binaries, sidecars and plist
MIG_MOVES=()          # "src<TAB>dst", in the order done
MIG_STAGED=0          # STAGE was renamed to NEW_DIR
MIG_REWROTE=0         # config.toml was rewritten; the original is $MIG_CONFIG_BACKUP
MIG_CONFIG_BACKUP="config.toml.pre-1.6.1"
MIG_MADE_ROOT=()      # folders made for data/tatami, removed on rollback when empty
MIG_MADE_DIRS=()      # folders made inside the moved ones, removed before they move back
MIG_WAS_RUNNING=0
MIG_WAS_LOADED=0
MIG_HAD_PLIST=0
MIG_STARTED=0
MIG_LOADED_NEW=0      # this run loaded the agent (with the new plist)

fail() {
    warn "migrate failed: $*"
    exit 1
}
fail_point() {
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "$1" ]]; then
        fail "KLUG_MIGRATE_FAIL_AFTER=$1 (failing on purpose)"
    fi
}
move() {
    local src="$1" dst="$2"
    mkdir -p "$(dirname "$dst")"
    mv "$src" "$dst" || fail "could not move $src to $dst"
    MIG_MOVES+=("$src"$'\t'"$dst")
    info "moved $src → ${dst/#"$STAGE"/$NEW_DIR}"
}
# Folders a stray old daemon or a half-run left behind with no file in
# them (sockets aside): not data, so not worth refusing over.
only_empty_dirs() {
    [[ -d "$1" && ! -L "$1" ]] || return 1
    [[ -z "$(find "$1" \( -type f -o -type l \) -print -quit 2>/dev/null)" ]]
}
# The hash of every file under each folder given, sorted: the same list
# before and after the move proves nothing was lost or changed. HASH_SKIP
# names one file to leave out (the rewritten config.toml, whose original
# is in the list as its backup).
hashes() {
    local d
    for d in "$@"; do
        if [[ -d "$d" ]]; then
            (cd "$d" && find . -type f -print | while IFS= read -r f; do
                [[ "$d/${f#./}" == "${HASH_SKIP:-}" ]] || sha256_of "$f"
            done)
        fi
    done | sort
}

# Paths config.toml names inside the folders just moved name nothing once
# they are gone (megabox: [info] command = "~/.config/tatami/sysinfo.sh"):
# the new build points each at the same file in its new folder, in the
# same spelling (~, $HOME, absolute), comments and the rest of the line
# as they were, and keeps the original as config.toml.pre-1.6.1. Runs in
# the stage, before the rename, so the rollback finds both there.
rewrite_old_paths() {
    local cfg="$STAGE/config/config.toml" bak m src dst out line old new got want
    local args=() lines=()
    bak="$STAGE/config/$MIG_CONFIG_BACKUP"
    [[ -f "$cfg" ]] || return 0
    for m in ${MIG_MOVES[@]+"${MIG_MOVES[@]}"}; do
        src="${m%%$'\t'*}"
        dst="${m#*$'\t'}"
        [[ "$dst" == "<rmdir>" ]] && continue
        args+=("$src" "${dst/#"$STAGE"/$NEW_DIR}")
    done
    (( ${#args[@]} )) || return 0
    out="$("$SOURCE_DIR/tatami" rewrite-old-paths "$cfg" "$bak" "${args[@]}")" \
        || fail "could not point $NEW_DIR/config/config.toml at the new folders"
    [[ -e "$bak" ]] || return 0
    MIG_REWROTE=1
    while IFS=$'\t' read -r line old new; do
        [[ -n "$line" ]] || continue
        info "config.toml line $line: $old → $new"
        lines+=("$line")
    done <<< "$out"
    # Only the lines it named differ from the original, and no line was
    # added or lost.
    got="$(awk 'NR == FNR { a[FNR] = $0; n = FNR; next }
                $0 != a[FNR] { print FNR }
                END { if (FNR != n) print "length" }' "$bak" "$cfg" | sort -u)"
    want="$(printf '%s\n' "${lines[@]}" | sort -u)"
    [[ "$got" == "$want" ]] || fail "config.toml changed in lines it did not name (${got//$'\n'/ })"
    ok "kept the original as $NEW_DIR/config/$MIG_CONFIG_BACKUP"
}

# The agent back in after a rollback took it out. bootout returns before
# launchd has let go of the job, and a bootstrap of a label still on its
# way out fails ("5: Input/output error"): wait for it to go, try three
# times, and believe `launchctl print`, not bootstrap's exit code. An
# agent left out means no tatami now and none at the next login, so that
# is said loudly, with the command that puts it back.
load_agent_back() {
    local gui n
    gui="gui/$(id -u)"
    for (( n=0; n<100; n++ )); do
        launchctl print "$gui/$LABEL" >/dev/null 2>&1 || break
        sleep 0.1
    done
    for n in 1 2 3; do
        launchctl bootstrap "$gui" "$PLIST" >/dev/null 2>&1
        if launchctl print "$gui/$LABEL" >/dev/null 2>&1; then
            ok "launchd started the old tatamid"
            return 0
        fi
        if (( n < 3 )); then sleep 2; fi
    done
    printf '\n\033[31m✗ the launchd agent %s is NOT loaded: tatami is not running and will not\n' "$LABEL" >&2
    printf '  start at login. Load it by hand:\n\n      launchctl bootstrap %s %s\033[0m\n\n' "$gui" "$PLIST" >&2
    return 1
}

rollback() {
    set +e
    local i src dst
    warn "rolling back: tatami goes back to its old folders and binaries"
    if [[ "$MIG_STARTED" == "1" ]]; then
        stop_daemon "$BIN_DIR/tatami" || warn "the new tatamid would not stop"
    fi
    if [[ "$MIG_WAS_LOADED" == "1" || "$MIG_LOADED_NEW" == "1" ]]; then
        launchctl bootout "gui/$(id -u)/$LABEL" >/dev/null 2>&1
    fi
    if [[ "$MIG_STAGED" == "1" ]]; then
        mv "$NEW_DIR" "$STAGE" || warn "could not move $NEW_DIR back to $STAGE"
    fi
    # The original config.toml (the file itself, renamed) goes back first,
    # so it is what moves back to the old folder.
    if [[ "$MIG_REWROTE" == "1" ]]; then
        if mv -f "$STAGE/config/$MIG_CONFIG_BACKUP" "$STAGE/config/config.toml"; then
            info "put back the original config.toml"
        else
            warn "could not put $STAGE/config/$MIG_CONFIG_BACKUP back as config.toml — do it by hand"
        fi
    fi
    for d in ${MIG_MADE_DIRS[@]+"${MIG_MADE_DIRS[@]}"}; do
        rmdir "$d" 2>/dev/null
    done
    for (( i=${#MIG_MOVES[@]}-1; i>=0; i-- )); do
        src="${MIG_MOVES[$i]%%$'\t'*}"
        dst="${MIG_MOVES[$i]#*$'\t'}"
        if [[ "$dst" == "<rmdir>" ]]; then
            (umask 077; mkdir -p "$src")
            continue
        fi
        mkdir -p "$(dirname "$src")"
        if mv "$dst" "$src"; then
            info "moved back $src"
        else
            warn "could not move $dst back to $src — do it by hand"
        fi
    done
    # What is left in the stage is only the folders made for the new
    # layout; anything else stays for a person to look at.
    if [[ -d "$STAGE" ]]; then
        find "$STAGE" -depth -type d -empty -delete 2>/dev/null
        [[ -e "$STAGE" ]] && warn "left $STAGE (not empty) — look inside before removing it"
    fi
    for (( i=${#MIG_MADE_ROOT[@]}-1; i>=0; i-- )); do
        rmdir "${MIG_MADE_ROOT[$i]}" 2>/dev/null
    done
    # macOS: the app this run put in goes, and the one before comes back.
    if [[ "$APP_SWAPPED" == "1" ]]; then
        rm -rf "$APP"
        if [[ "$APP_HAD" == "1" ]]; then mv "$APP_PREV" "$APP" || warn "could not put $APP_PREV back"; fi
        [[ "$APP_DIR_MADE" == "1" ]] && rmdir "$APP_DIR" 2>/dev/null
    fi
    for b in ${KEPT_BARE[@]+"${KEPT_BARE[@]}"}; do
        rm -f "$BIN_DIR/.$b.prev"
    done
    if [[ -n "$MIG_BACKUP" ]]; then
        for b in "${BINS[@]}"; do
            # A link into the app is replaced, never written through.
            rm -f "$BIN_DIR/$b"
            if [[ -e "$MIG_BACKUP/$b" ]]; then
                cp -p "$MIG_BACKUP/$b" "$BIN_DIR/$b" || warn "could not restore $BIN_DIR/$b"
            else
                rm -f "$BIN_DIR/$b"
            fi
            if [[ -e "$MIG_BACKUP/.$b.sha256" ]]; then
                cp -p "$MIG_BACKUP/.$b.sha256" "$BIN_DIR/.$b.sha256"
            else
                rm -f "$BIN_DIR/.$b.sha256"
            fi
        done
        if [[ "$MIG_HAD_PLIST" == "1" ]]; then
            cp -p "$MIG_BACKUP/plist" "$PLIST" || warn "could not restore $PLIST"
            info "restored the previous binaries and $PLIST"
        else
            info "restored the previous binaries"
        fi
    fi
    STATE_DIR="$OLD_STATE"
    if [[ "$MIG_WAS_LOADED" == "1" ]]; then
        load_agent_back
    elif [[ "$MIG_WAS_RUNNING" == "1" ]]; then
        start_daemon_by_hand
    fi
    [[ -n "$MIG_BACKUP" ]] && rm -rf "$MIG_BACKUP"
}
on_exit() {
    local rc=$?
    if [[ "$MIG_ACTIVE" == "1" && "$rc" != "0" ]]; then
        MIG_ACTIVE=0
        rollback
        warn "tatami is as it was before --migrate; nothing under $NEW_DIR"
    fi
    exit "$rc"
}
trap on_exit EXIT

migrate() {
    local d b leftovers=() cli want_state want_config want_sock got before after log since
    if [[ -n "${TATAMI_CONFIG:-}" || -n "${TATAMI_STATE_DIR:-}" ]]; then
        fail "TATAMI_CONFIG / TATAMI_STATE_DIR are set: --migrate moves the default folders only; unset them first"
    fi
    # Linux: the folders cannot move under a running window manager (it
    # writes the layout and watches the config), and stopping it closes
    # the X session with every window in it.
    if [[ "$LINUX" == "1" && -n "$WM_PID" && ! -d "$NEW_DIR" ]]; then
        warn "tatamid $WM_VERSION (pid $WM_PID) is your window manager and keeps its folders open: they"
        warn "cannot move under it, and stopping it closes the X session with every window in it."
        warn "Nothing moved, nothing installed. Migrate during one login without tatami:"
        warn "    echo dwm > ~/.config/wm      (or however ~/.xinitrc picks the window manager)"
        warn "    log out and in; run this again (klug migrate, or scripts/install.sh --migrate)"
        warn "    echo tatami > ~/.config/wm   and log out and in"
        exit "$EX_WAITING"
    fi

    # Already migrated: old folders with nothing in them are leftovers;
    # anything else is two copies, and a person must choose.
    if [[ -d "$NEW_DIR" ]]; then
        for d in "$OLD_CONFIG" "$OLD_STATE" "$OLD_HOME_DIR"; do
            if only_empty_dirs "$d"; then
                rm -rf "$d" && info "removed the empty leftover $d"
            elif [[ -e "$d" ]]; then
                leftovers+=("$d")
            fi
        done
        if (( ${#leftovers[@]} )); then
            fail "$NEW_DIR exists and so do ${leftovers[*]}; nothing moved. Merge by hand, then run again"
        fi
        ok "already migrated: $NEW_DIR"
        install_binaries
        resolve_dirs "$BIN_DIR/tatami"
        if [[ -f "$PLIST" ]] && ! grep -qF "$STATE_DIR/log/tatamid.log" "$PLIST"; then
            "$BIN_DIR/tatami" service write-plist >/dev/null \
                && ok "pointed $PLIST at $STATE_DIR/log (launchd reads it at the next load)"
        fi
        finish_upgrade
        return
    fi
    [[ -e "$STAGE" ]] && fail "$STAGE is left from a migrate that was killed; move its contents back by hand"

    # Before anything moves: what to put back.
    MIG_BACKUP="$(mktemp -d "${TMPDIR:-/tmp}/tatami-migrate.XXXXXX")"
    for b in "${BINS[@]}"; do
        if [[ -e "$BIN_DIR/$b" ]]; then cp -p "$BIN_DIR/$b" "$MIG_BACKUP/$b"; fi
        if [[ -e "$BIN_DIR/.$b.sha256" ]]; then cp -p "$BIN_DIR/.$b.sha256" "$MIG_BACKUP/.$b.sha256"; fi
    done
    if [[ -f "$PLIST" ]]; then cp -p "$PLIST" "$MIG_BACKUP/plist"; MIG_HAD_PLIST=1; fi
    if daemon_running; then MIG_WAS_RUNNING=1; fi
    if service_loaded; then MIG_WAS_LOADED=1; fi

    # Stop it as --upgrade's cold restart does: quit saves the layout and
    # un-parks every window. The CLI that knows the running daemon's
    # socket is the installed one (or the new build, which resolves the
    # same old socket while data/tatami does not exist). One that will
    # not stop is still serving, and nothing has changed yet.
    cli="$BIN_DIR/tatami"; [[ -x "$cli" ]] || cli="$SOURCE_DIR/tatami"
    if [[ "$MIG_WAS_RUNNING" == "1" ]]; then
        info "stopping tatamid (the layout is saved and every window un-parked)…"
        if ! stop_daemon "$cli"; then
            rm -rf "$MIG_BACKUP"
            fail "tatamid would not stop; nothing moved"
        fi
        ok "stopped tatamid"
    fi
    MIG_ACTIVE=1
    before="$(hashes "$OLD_CONFIG" "$OLD_STATE" "$OLD_HOME_DIR")"

    # Move: everything into a stage beside the new folder, which becomes
    # data/tatami in one rename at the end, so tatami sees either the old
    # folders or a complete new one.
    for d in "$KLUG_ROOT" "$KLUG_ROOT/data"; do
        if [[ ! -d "$d" ]]; then
            (umask 077; mkdir -p "$d") || fail "could not make $d"
            MIG_MADE_ROOT+=("$d")
        fi
    done
    (umask 077; mkdir "$STAGE") || fail "could not make $STAGE"
    [[ -e "$OLD_CONFIG" || -L "$OLD_CONFIG" ]] && move "$OLD_CONFIG" "$STAGE/config"
    [[ -e "$OLD_STATE" || -L "$OLD_STATE" ]] && move "$OLD_STATE" "$STAGE/state"
    if [[ -d "$OLD_HOME_DIR" ]]; then
        [[ -e "$OLD_HOME_DIR/run" ]] && move "$OLD_HOME_DIR/run" "$STAGE/run"
        # The oldest config.toml joins config/ when it is the only one
        # (the one tatami was reading), with its keymaps.
        if [[ -e "$OLD_HOME_DIR/config.toml" && ! -e "$STAGE/config/config.toml" ]]; then
            move "$OLD_HOME_DIR/config.toml" "$STAGE/config/config.toml"
            if [[ -e "$OLD_HOME_DIR/keymaps" && ! -e "$STAGE/config/keymaps" ]]; then
                move "$OLD_HOME_DIR/keymaps" "$STAGE/config/keymaps"
            fi
        fi
        # Anything else (an unused config.toml) is kept, in run/.
        for d in "$OLD_HOME_DIR"/* "$OLD_HOME_DIR"/.[!.]*; do
            [[ -e "$d" || -L "$d" ]] || continue
            [[ -e "$STAGE/run/$(basename "$d")" ]] && fail "both $d and run/$(basename "$d") exist"
            move "$d" "$STAGE/run/$(basename "$d")"
        done
        rmdir "$OLD_HOME_DIR" || fail "could not remove the emptied $OLD_HOME_DIR"
        MIG_MOVES+=("$OLD_HOME_DIR"$'\t'"<rmdir>")
    fi
    # The folders the new layout needs, noted so a rollback does not
    # leave an empty keymaps/ in the old config folder.
    for d in "$STAGE/config/keymaps" "$STAGE/state/log" "$STAGE/run"; do
        while [[ "$d" != "$STAGE" && ! -e "$d" ]]; do
            MIG_MADE_DIRS+=("$d")
            d="$(dirname "$d")"
        done
    done
    (umask 077; mkdir -p "$STAGE/config/keymaps" "$STAGE/state/log" "$STAGE/run")
    after="$(hashes "$STAGE/config" "$STAGE/state" "$STAGE/run")"
    [[ "$before" == "$after" ]] || fail "the moved files differ from the old ones (one is missing or changed)"
    rewrite_old_paths
    if [[ "$MIG_REWROTE" == "1" ]]; then
        # Again, with the original standing in for the rewritten config.
        after="$(HASH_SKIP="$STAGE/config/config.toml" hashes "$STAGE/config" "$STAGE/state" "$STAGE/run")"
        [[ "$before" == "$after" ]] || fail "after the rewrite, the moved files differ from the old ones"
    fi
    fail_point rewrite
    mv "$STAGE" "$NEW_DIR" || fail "could not rename $STAGE to $NEW_DIR"
    MIG_STAGED=1
    ok "moved tatami's folders into $NEW_DIR (config/, state/, run/)"
    fail_point rename

    install_binaries
    fail_point install

    # Everything now resolves under data/tatami: check it with the binary.
    resolve_dirs "$BIN_DIR/tatami"
    want_config="$NEW_DIR/config/config.toml"
    want_state="$NEW_DIR/state"
    [[ "$CONFIG_FILE" == "$want_config" ]] || fail "tatami reads its config from $CONFIG_FILE, not $want_config"
    [[ "$STATE_DIR" == "$want_state" ]] || fail "tatami keeps its state in $STATE_DIR, not $want_state"
    if [[ -z "${XDG_RUNTIME_DIR+set}" && -z "${TATAMI_SOCK+set}" ]]; then
        want_sock="$NEW_DIR/run/sock"
        got="$("$BIN_DIR/tatami" socket-path)"
        [[ "$got" == "$want_sock" ]] || fail "tatami's socket is $got, not $want_sock"
    fi
    ok "tatami resolves config, state and socket under $NEW_DIR"

    # The launchd agent names the log, which moved with the state.
    if [[ "$MIG_HAD_PLIST" == "1" ]]; then
        "$BIN_DIR/tatami" service write-plist >/dev/null || fail "could not rewrite $PLIST"
        grep -qF "$STATE_DIR/log/tatamid.log" "$PLIST" || fail "$PLIST does not name $STATE_DIR/log/tatamid.log"
        ok "pointed the launchd agent's log at $STATE_DIR/log/tatamid.log"
    fi

    # Start it again (only if it ran, or launchd had it), and check that
    # it answers on the new socket and loaded the moved state.json. On
    # Linux it never ran (the preflight refuses), and the X session is
    # what starts it.
    if [[ "$LINUX" == "1" ]]; then
        info "tatamid was not running; the X session starts it (~/.xinitrc: exec tatamid)"
    elif [[ "$SCRATCH" == "1" ]]; then
        info "KLUG_SCRATCH=1 — not starting tatamid (it would manage the real desktop)"
    elif [[ "$MIG_WAS_RUNNING" == "1" || "$MIG_WAS_LOADED" == "1" ]]; then
        # The daemon trims its log as it starts, so its lines are found by
        # their stamp (RFC 3339 UTC, to the second), not by an offset.
        log="$STATE_DIR/log/tatamid.log"
        since="$(date -u +%Y-%m-%dT%H:%M:%S)"
        MIG_STARTED=1
        if [[ "$MIG_WAS_LOADED" == "1" || "$MIG_HAD_PLIST" == "1" ]]; then
            MIG_LOADED_NEW=1
            "$BIN_DIR/tatami" service install >/dev/null || fail "launchd would not load $PLIST"
            ok "launchd started tatamid from $BIN_DIR"
        else
            start_daemon_by_hand
        fi
        if [[ "$DAEMON_NOT_STARTED" == "1" ]]; then
            # It ran without an agent: launchd cannot start it, and one
            # started from here would lack the Accessibility grant.
            MIG_STARTED=0
        else
            verify_daemon || fail "tatamid does not answer on $("$BIN_DIR/tatami" socket-path)"
            if [[ -f "$STATE_DIR/state.json" ]]; then
                if awk -v since="$since" 'substr($0, 1, 19) >= since' "$log" 2>/dev/null \
                        | grep -qF -e "from $STATE_DIR/state.json" -e "ignoring $STATE_DIR/state.json"; then
                    ok "tatamid loaded $STATE_DIR/state.json"
                else
                    fail "tatamid did not say it loaded $STATE_DIR/state.json (see $log)"
                fi
            fi
        fi
    else
        info "tatamid was not running; start it with \`tatami service start\`"
    fi

    MIG_ACTIVE=0
    rm -rf "$MIG_BACKUP"
    echo
    bold "tatami migrated to $NEW_DIR."
}

# --- --rollback (macOS) --------------------------------------------------
#
# Back to what the last install replaced. With the app installed: the
# previous app when the last install kept one (.Tatami.app.prev; the two
# trade places, so a second --rollback goes forward again), else the bare
# binaries the first install of the app kept (.tatamid.prev, .tatami.prev),
# which become $BIN_DIR/tatamid and tatami again while the app goes aside
# as .Tatami.app.prev. Then tatamid is restarted through launchd: a cold
# restart (the older build may not take a newer one's hand-over), with the
# agent reloaded when the program it runs changed.
rollback_install() {
    local b tmp
    if [[ "$LINUX" == "1" ]]; then
        warn "--rollback is macOS's: on Linux an install is one rename, and the running window manager keeps its build"
        exit 1
    fi
    if [[ ! -L "$BIN_DIR/tatamid" ]]; then
        warn "$BIN_DIR/tatamid is not a link into Tatami.app: the bare layout is installed, nothing to roll back"
        exit 1
    fi
    if [[ -d "$APP_PREV" && -x "$APP_PREV/Contents/MacOS/tatamid" ]]; then
        tmp="$APP_DIR/.Tatami.app.rollback"
        rm -rf "$tmp"
        mv "$APP" "$tmp" || { warn "could not move $APP aside; nothing was changed"; exit 1; }
        if ! mv "$APP_PREV" "$APP"; then
            mv "$tmp" "$APP"
            warn "could not put $APP_PREV back; nothing was changed"
            exit 1
        fi
        mv "$tmp" "$APP_PREV"
        USE_APP=1 DAEMON_PATH="$APP_EXE"
        ok "put the previous Tatami.app back ($("$BIN_DIR/tatami" --version 2>/dev/null || echo '?')); the one it replaced is $APP_PREV"
    elif [[ -f "$BIN_DIR/.tatamid.prev" && -f "$BIN_DIR/.tatami.prev" ]]; then
        for b in "${BINS[@]}"; do
            mv -f "$BIN_DIR/.$b.prev" "$BIN_DIR/$b" || { warn "could not put $BIN_DIR/$b back"; exit 1; }
            # The hash of the build it came from is not known: the next
            # install counts it as changed.
            rm -f "$BIN_DIR/.$b.sha256"
        done
        USE_APP=0 DAEMON_PATH="$BIN_DIR/tatamid"
        ok "put the bare binaries back ($("$BIN_DIR/tatami" --version 2>/dev/null || echo '?')) in $BIN_DIR"
        app_aside
        info "\`klug update\` installs Tatami.app again; TATAMI_NO_APP=1 keeps the bare binaries"
    else
        warn "nothing kept to roll back to (no $APP_PREV, no $BIN_DIR/.tatamid.prev)"
        exit 1
    fi
    if agent_stale; then
        move_agent
    elif [[ -z "${TATAMI_NO_RELAUNCH:-}" ]] && daemon_running && service_loaded; then
        info "restarting tatamid on it (the layout is saved, every window un-parked, then put back)…"
        stop_daemon "$BIN_DIR/tatami" || true
        launchctl kickstart "gui/$(id -u)/$LABEL" >/dev/null 2>&1 || true
        ok "launchd restarted tatamid"
        [[ "$SCRATCH" == "1" ]] || verify_daemon || true
    fi
    echo
    bold "tatami rolled back."
}

if [[ "$LINUX" == "1" ]]; then
    linux_preflight
fi

if [[ "$MODE" == "rollback" ]]; then
    rollback_install
    exit 0
fi

if [[ "$MODE" == "migrate" ]]; then
    migrate
    exit 0
fi

install_binaries

if [[ "$MODE" == "upgrade" ]]; then
    finish_upgrade
    exit 0
fi

# 6. Seed the config dir. tatami runs on built-in defaults without a file;
# the template (every option at its default, commented) is there to be
# edited — the menu's "Edit config…" opens it.
mkdir -p "$CONFIG_DIR/keymaps" "$STATE_DIR/log"
if [[ -f "$CONFIG_FILE" ]]; then
    migrate_config "$CONFIG_FILE"
    info "$CONFIG_FILE already exists — leaving it alone"
else
    "$BIN_DIR/tatami" config-template > "$CONFIG_FILE"
    ok "wrote default config to $CONFIG_FILE"
fi

# 7 (Linux). The X session starts tatamid; a running one is swapped.
if [[ "$LINUX" == "1" ]]; then
    linux_swap
    echo
    bold "tatami installed (the X11 window manager)."
    echo
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *) warn "$BIN_DIR is not on your PATH. Add it:"; echo "    export PATH=\"$BIN_DIR:\$PATH\""; echo ;;
    esac
    cat <<EOF
Next steps:

  - Start it:        the X session starts tatamid, in dwm's place: in
                     ~/.xinitrc, \`exec tatamid\` instead of \`exec dwm\`.
                     A crash (a non-zero exit) is worth a restart, which
                     brings every window back; a clean quit (alt+s q) ends
                     the session. docs/USER_GUIDE.md ("Linux") has a loop
                     that falls back to dwm.
  - Try it first:    scripts/nested-x11.sh runs it in a window (Xephyr).
  - Try the keys:    alt+h/j/k/l focus, alt+shift+h/j/k/l move, alt+1..9
                     workspaces, alt+f fullscreen, alt+t float, alt+i info.
                     Hold Alt for the key sheet. Alt and the left button
                     drag a window, Alt and the right button resize it.
  - All keys:        tatami keymap
  - Config:          $CONFIG_FILE    (hot-reloaded; every option is in it, commented)
  - Upgrades:        ./scripts/install.sh --upgrade swaps a running tatamid
                     in place (alt+s u does it by hand), every window kept.

Layout (\`tatami paths\` prints it):
  $CONFIG_FILE      config (+ keymaps/ for your own presets)
  $STATE_DIR/state.json   live layout, saved a second after every change
  $STATE_DIR/x11-commands how each app was started, to bring them back after a crash

Uninstall: rm $BIN_DIR/{tatamid,tatami} (and $CONFIG_DIR, $STATE_DIR for a clean slate)
EOF
    linux_exit
    exit 0
fi

# 7. Start at login, and run now.
if [[ "$SCRATCH" == "1" ]]; then
    info "KLUG_SCRATCH=1 — no launchd agent, and tatamid is not started"
elif [[ "${TATAMI_NO_SERVICE:-0}" == "1" ]]; then
    info "TATAMI_NO_SERVICE=1 — not installing the launchd agent"
    if daemon_running; then restart_daemon; else start_daemon_by_hand; fi
elif service_loaded; then
    restart_daemon
    ok "launchd agent already installed ($LABEL)"
else
    if daemon_running; then
        # Hand it over to launchd: stop the manual one first.
        "$BIN_DIR/tatami" quit >/dev/null 2>&1 || true
        for _ in $(seq 1 40); do daemon_running || break; sleep 0.25; done
    fi
    if "$BIN_DIR/tatami" service install >/dev/null 2>&1; then
        ok "installed launchd agent $LABEL (starts at login, restarts after a crash)"
    else
        warn "launchd agent install failed — \`tatami service install\` for the error"
        start_daemon_by_hand
    fi
fi
[[ "$SCRATCH" == "1" ]] || verify_daemon || true

# 8. Next steps.
echo
bold "tatami installed."
echo
case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) warn "$BIN_DIR is not on your PATH. Add it:"; echo "    export PATH=\"$BIN_DIR:\$PATH\""; echo ;;
esac
if [[ "$USE_APP" == "1" ]]; then
    GRANTEE="Tatami" UNINSTALL_APP=" && rm -rf $APP"
else
    GRANTEE="tatamid" UNINSTALL_APP=""
fi
cat <<EOF
Next steps:

  - Accessibility:   if macOS asked, switch $GRANTEE on in System Settings →
                     Privacy & Security → Accessibility; the daemon notices
                     by itself. \`tatami ping\` reports it.
  - Try the keys:    alt+h/j/k/l focus, alt+shift+h/j/k/l move, alt+1..9
                     workspaces, alt+f fullscreen, alt+t float. Hold Alt
                     for the key sheet. Everything acts on the monitor
                     under the mouse.
  - All keys:        tatami keymap
  - Config:          $CONFIG_FILE    (hot-reloaded; every option is in
                     it, commented; \`tatami edit-config\` or the menu opens it)
  - Menu bar:        the grid icon lists workspaces per monitor and the
                     profiles, and the service actions (reload, edit
                     config, enable, start at login, hot-swap, quit)
  - Profiles:        named layouts: Save profile… in the menu, or
                     tatami profile save <name> | restore <name> | list
  - Desks:           one layout per set of monitors, switched when you dock
                     or undock; tatami desk list, or the menu

Layout (\`tatami paths\` prints it):
  $CONFIG_FILE      config (+ keymaps/ for your own presets)
  $STATE_DIR/state.json   live layout, saved a second after every change
  $STATE_DIR/profiles/    named layouts; desks/ one layout per set of monitors
  $STATE_DIR/log/tatamid.log

Daemon: tatami service status | start | stop | restart     tatami quit (stays quit)
Start at login: tatami service enable | disable, or the menu bar item
Upgrade: git pull && ./scripts/install.sh --upgrade  (hot-swaps the daemon in place;
         ./scripts/install.sh --rollback goes back to the build it replaced)
Uninstall: tatami service uninstall && rm $BIN_DIR/{tatamid,tatami}$UNINSTALL_APP
           (and $CONFIG_DIR, $STATE_DIR for a clean slate)
EOF
