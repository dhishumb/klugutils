#!/usr/bin/env bash
# ply install script.
#
# Installs three binaries: ply (GUI), plyd (daemon), ply-ai (sidecar).
#
# Two install modes:
#
#   default   Full install — build (or reuse) release binaries, install
#             them, and ensure ~/.ply/ exists. Safe to re-run.
#
#   --upgrade Binary-only — install the binaries and stop. No config
#             touched. Use this when ~/.ply/ is already set up and
#             you just want fresher binaries on $PATH.
#
#   --migrate --upgrade, after moving ~/.ply to ~/.klugutils/data/ply
#             (klug migrate runs it). It builds first, refuses when the
#             state's Keychain account isn't the plain `db-key` (a
#             PLY_STATE_DIR or XDG_DATA_HOME store), renames the folder
#             while plyd runs (one rename(2): open files stay valid),
#             leaves ~/.ply as a symlink to it for shells started before,
#             installs, and hot-swaps plyd as --upgrade does: no shell
#             ends, nothing is stopped. Then it checks the state opens
#             with its key, the socket answers in the new folder and
#             every shell from before is alive. Any failure puts the
#             folder, the binaries and the daemon back and exits 1. Run
#             again after a success, it is --upgrade.
#             KLUG_MIGRATE_FAIL_AFTER=rename|install fails on purpose,
#             for tests.
#
# On Linux, a running plyd that can't switch builds in place (older than
# 2.0.0, or already running something older than the last install) makes
# --upgrade and --migrate stop before anything is installed, and exit 75:
# there is no window to hold back for, and the first new `ply` to meet that
# daemon would replace it, ending every shell. It says how many shells it
# holds and how to restart it when you're ready. --migrate waits the same
# way on macOS. Either way it prints one `klug-signal: ply-restart-needed
# pid=… shells=… why=…` line: klug explains, asks, and on a yes runs
# --upgrade with KLUG_PLY_RESTART=1 (install, have the new plyd read the
# state's key, touch nothing running; the previous build goes back if it
# can't), restarts the daemon itself and runs --migrate again. The Linux
# install also puts plyterm.desktop and the icon in ~/.local/share, so
# launchers list Plyterm.
#
# Either way, an install never ends a running shell. The daemon (plyd)
# owns every shell, so if plyd is unchanged only the plyterm window is
# relaunched on the new build and every shell keeps running. If plyd
# changed and the running one can hot-swap, it is told to (SIGUSR1): it
# execs the new plyd in place, keeping every shell, and the window
# follows: one from 3.14.1 on re-executes itself on the new ply, and an
# older one is relaunched by the installer (on Linux, on the old window's
# own display, attached to its session). A daemon too old for that is
# left alone and keeps serving until you type `restart now` in plyterm's
# palette (⌘;), at a moment you choose. PLY_NO_RELAUNCH=1 leaves a
# running plyterm alone entirely.
#
# Sources for the binaries (checked in order):
#
#   1. $PLY_BIN              # directory containing ply/plyd/ply-ai;
#                             # release tarballs set this to "." so the
#                             # extracted bundle's binaries get used.
#   2. target/release/*       # output of `cargo build --release`
#   3. cargo build --release  # fresh build (skipped if SKIP_BUILD=1)
#
# Override targets:
#   PREFIX=/usr/local        ./scripts/install.sh   # install to /usr/local/bin
#   BIN_DIR=...              ./scripts/install.sh   # the bin dir itself (default $PREFIX/bin)
#   APP_DIR=...              ./scripts/install.sh   # where Plyterm.app goes (default
#                                                   # /Applications when writable, else ~/Applications)
#   SIGN_IDENTITY=...        ./scripts/install.sh   # code-signing identity (default
#                                                   # klugutils-codesign when it exists, else
#                                                   # pyre-codesign / ply-codesign); PLY_CODESIGN_CERT wins
#   KLUG_SCRATCH=1           ./scripts/install.sh   # a scratch HOME: ad-hoc signing, no
#                                                   # certificate, nothing in /Applications, no
#                                                   # window relaunch; bin and app dirs from HOME
#   PLY_CONFIG_DIR=...      ./scripts/install.sh   # use a different config dir
#   SKIP_BUILD=1             ./scripts/install.sh   # reuse existing target/release/*
#   PLY_BIN=./bundle        ./scripts/install.sh --upgrade   # release-tarball flow
#
# Inside a release tarball:
#   tar xzf ply-0.1.0-aarch64-apple-darwin.tar.gz
#   cd ply-0.1.0-aarch64-apple-darwin
#   PLY_BIN=. ./scripts/install.sh           # full install for a new user
#   PLY_BIN=. ./scripts/install.sh --upgrade # binary-only for an existing user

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

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="${BIN_DIR:-$PREFIX/bin}"

# KLUG_SCRATCH=1: an install into a scratch HOME (klug's and this repo's
# migrate tests). Ad-hoc signing, no certificate made, nothing in
# /Applications, and no window relaunched: the windows on this Mac are
# the user's, whatever HOME says.
SCRATCH="${KLUG_SCRATCH:-0}"

# Ply's folder: ~/.klugutils/data/ply once it exists (klug migrate), else
# ~/.ply; the same rule as ply's own (ply_config::paths). A new install on
# a Mac already laid out by klug (~/.klugutils/data exists) starts there.
KLUG_ROOT="${KLUG_HOME:-$HOME/.klugutils}"
NEW_DIR="$KLUG_ROOT/data/ply"
OLD_DIR="$HOME/.ply"
if [[ -d "$NEW_DIR" ]] || { [[ -d "$KLUG_ROOT/data" ]] && [[ ! -e "$OLD_DIR" ]]; }; then
    PLY_HOME_DIR="$NEW_DIR"
else
    PLY_HOME_DIR="$OLD_DIR"
fi
CONFIG_DIR="${PLY_CONFIG_DIR:-$PLY_HOME_DIR}"

# Where Plyterm.app goes: /Applications when this user can write there,
# else ~/Applications (a managed Mac). A scratch install never uses
# /Applications.
if [[ -z "${APP_DIR:-}" ]]; then
    if [[ "$SCRATCH" != "1" && -w /Applications ]]; then
        APP_DIR="/Applications"
    else
        APP_DIR="$HOME/Applications"
    fi
fi

BINS=(ply plyd ply-ai)

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# Daemon bookkeeping, defined before anything is built or moved: a
# failed --migrate puts things back from an EXIT trap, at any step.

# The plyd release installed last time, read before this install writes
# its own: it is what a daemon started since then is running.
PLYD_VERSION_FILE="$BIN_DIR/.plyd.version"
PREV_PLYD_VERSION="$(cat "$PLYD_VERSION_FILE" 2>/dev/null || true)"

# The ply installed before this one: what the running windows run (unless
# one is older still). From 3.14.1 a window follows its daemon onto a new
# build by itself: when plyd answers a reconnect as another build, the
# window re-executes in place on the installed ply (same session, place
# and focus). `--version` touches nothing in HOME, in any release.
PREV_PLY_VERSION="$("$BIN_DIR/ply" --version 2>/dev/null | head -1 | awk '{print $2}' || true)"
FOLLOW_SINCE="3.14.1"
# Linux: the windows on the old build when plyd was told to switch.
PRE_SWAP_WINDOWS=""

# Daemons that were running when a different plyd was installed
# (`note_stale_daemons`).
STALE_DAEMONS="$BIN_DIR/.plyd.stale-pids"

# Every running plyd, by pid. macOS pgrep (and pkill) leave out the
# caller's own ancestors, and a shell in a plyterm pane has plyd above
# it: run from there, `pgrep -x plyd` found nothing, so the installer
# thought no daemon was running, skipped the swap and said the daemon
# was unchanged — while the daemon swapped itself on the new window's
# handshake. `-a` puts the ancestors back. Linux pgrep never drops
# them, and its `-a` means something else.
#
# A scratch install counts only daemons running its own $BIN_DIR/plyd:
# the user's plyd is on this Mac too, and its pid must not even be
# written into a scratch folder's bookkeeping.
plyd_pids() {
    local all pid
    if [[ "$(uname -s)" == "Darwin" ]]; then
        all="$(pgrep -a -x plyd 2>/dev/null || true)"
    else
        all="$(pgrep -x plyd 2>/dev/null || true)"
    fi
    if [[ "$SCRATCH" != "1" ]]; then
        [[ -z "$all" ]] || printf '%s\n' "$all"
        return 0
    fi
    for pid in $all; do
        runs_installed_plyd "$pid" && printf '%s\n' "$pid"
    done
    return 0
}

# The file process $1 was started from. macOS `ps -o comm=` is the path it
# was launched by. Linux's is only the name, so the kernel's link is read
# instead; it says `<path> (deleted)` once an install has replaced the
# file under a running daemon, which is still the binary it started from.
exe_of() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        ps -o comm= -p "$1" 2>/dev/null || true
    else
        local exe
        exe="$(readlink "/proc/$1/exe" 2>/dev/null || true)"
        printf '%s\n' "${exe% (deleted)}"
    fi
}

# Is process $1 a plyd started from $BIN_DIR/plyd? Linux's link is the
# resolved path, so $BIN_DIR is resolved too.
runs_installed_plyd() {
    local exe want="$BIN_DIR/plyd"
    exe="$(exe_of "$1")"
    if [[ "$(uname -s)" != "Darwin" && -d "$BIN_DIR" ]]; then
        want="$(cd -P "$BIN_DIR" && pwd)/plyd"
    fi
    [[ -n "$exe" && "$exe" == "$want" ]]
}

# The daemons running the installed binary, one pid per line. Only these
# are ever swapped: a leftover test plyd from `target/debug` (integration
# tests spawn them) must not make the user's one look like one of several.
installed_daemons() {
    local pid
    for pid in $(plyd_pids); do
        runs_installed_plyd "$pid" && printf '%s\n' "$pid"
    done
    return 0
}

# sha256 of a file, in hex: shasum where there is one (macOS, most Linux),
# else coreutils' sha256sum (Arch puts shasum off the default PATH).
sha256_of() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" 2>/dev/null | awk '{print $1}'
    elif command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" 2>/dev/null | awk '{print $1}'
    fi
}

# The processes plyd started, by pid: every pane's shell (or command).
# `-a` as in `plyd_pids`: run from a pane, this shell is one of them.
daemon_children() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        pgrep -a -P "$1" 2>/dev/null || true
    else
        pgrep -P "$1" 2>/dev/null || true
    fi
}

# Every running window, the same way. The window that started plyd is
# its parent, and so an ancestor of every shell in a pane: after a cold
# start, `pgrep -x ply` from inside plyterm missed it, and the install
# said nothing about the window and never relaunched it.
ply_pids() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        pgrep -a -x ply 2>/dev/null || true
    else
        pgrep -x ply 2>/dev/null || true
    fi
}

# 2.0.0 is the first plyd release that hot-swaps on SIGUSR1; a 1.x plyd
# treats SIGUSR1 as fatal (default action: terminate) and dies instead
# of swapping. SIGUSR1 is only ever sent to a daemon known to be at
# least this.
HOTSWAP_SINCE="2.0.0"

# `a >= b` for dotted versions (numeric per field; a pre-release suffix
# like `-rc1` is ignored, so it counts as its release).
version_ge() {
    local IFS=. i
    local -a a b
    read -r -a a <<< "${1%%-*}"
    read -r -a b <<< "${2%%-*}"
    for i in 0 1 2; do
        local x="${a[i]:-0}" y="${b[i]:-0}"
        [[ "$x" =~ ^[0-9]+$ && "$y" =~ ^[0-9]+$ ]] || return 1
        if (( 10#$x > 10#$y )); then return 0; fi
        if (( 10#$x < 10#$y )); then return 1; fi
    done
    return 0
}

# Where plyd keeps its socket, and the swap-status file next to it. The
# same lookup as plyd's own (`ply_config::paths::run_dir`): the run folder
# moves with ply's folder.
ply_runtime_dir() {
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
        printf '%s\n' "$XDG_RUNTIME_DIR/ply"
    elif [[ -d "$NEW_DIR" ]]; then
        printf '%s\n' "$NEW_DIR/run"
    elif [[ -n "${HOME:-}" ]]; then
        printf '%s\n' "$HOME/.ply/run"
    else
        printf '%s\n' "/tmp/ply-${USER:-anon}"
    fi
}

# Run "$@" for at most $1 seconds; its output on stdout, and 124 if it
# had to be stopped. macOS has no timeout(1).
run_with_timeout() {
    local secs="$1" out p i=0 rc
    shift
    out="$(mktemp)"
    "$@" >"$out" 2>&1 &
    p=$!
    while kill -0 "$p" 2>/dev/null && (( i < secs * 10 )); do
        sleep 0.1
        i=$((i + 1))
    done
    if kill -0 "$p" 2>/dev/null; then
        kill "$p" 2>/dev/null
        wait "$p" 2>/dev/null
        cat "$out"
        echo "no answer within ${secs}s"
        rm -f "$out"
        return 124
    fi
    wait "$p"
    rc=$?
    cat "$out"
    rm -f "$out"
    return "$rc"
}

# Before a swap: the new plyd must read the session state's key itself.
# A new build is a new binary to the keychain, so its first read brings
# up macOS's prompt for it — here, in the foreground, where the user can
# answer it (Always Allow), never in a daemon with every shell waiting.
# The swap then hands the key over anyway; this is what lets the next
# cold start open the state. A build that can't read it isn't swapped in.
check_new_build_key() {
    local out
    if [[ "$(uname -s)" == "Darwin" ]]; then
        info "checking the new plyd can read the session state's key (macOS may ask once: Always Allow)…"
    else
        info "checking the new plyd can read the session state's key…"
    fi
    if out="$(run_with_timeout 120 "$BIN_DIR/plyd" --check-key)"; then
        ok "$out"
        return 0
    fi
    warn "the new plyd can't read the session state's key: ${out#plyd: }"
    warn "the daemon was left on the old build, with every shell, layout and the state as they were"
    return 1
}

# A 2.x daemon keeps its state in plaintext, `state.redb`; the first 3.x
# image to open it migrates it into the encrypted `state.db` and removes
# it. A swap onto such a build keeps a 0600 copy aside first, and a swap
# back puts it back (with the new `state.db` moved aside): the old build
# then reads the layouts it wrote, rather than starting each adopted
# shell in a tab of its own. The copy goes once the new build is kept.
# The folder is plyd's: PLY_STATE_DIR, else $XDG_DATA_HOME/ply, else ply's.
LEGACY_KEPT=""
legacy_state_dir() {
    if [[ -n "${PLY_STATE_DIR:-}" ]]; then
        printf '%s\n' "$PLY_STATE_DIR"
    elif [[ -n "${XDG_DATA_HOME:-}" ]]; then
        printf '%s\n' "$XDG_DATA_HOME/ply"
    else
        printf '%s\n' "$PLY_HOME_DIR"
    fi
}
keep_legacy_state() {
    local d
    d="$(legacy_state_dir)"
    [[ -f "$d/state.redb" && ! -e "$d/state.db" ]] || return 0
    if (umask 077 && cp -p "$d/state.redb" "$d/state.redb.pre-swap"); then
        LEGACY_KEPT="state.redb.pre-swap"
        info "kept a copy of the plaintext session state for a switch back ($d/state.redb.pre-swap)"
    fi
}
restore_legacy_state() {
    local d f
    [[ -n "$LEGACY_KEPT" ]] || return 0
    d="$(legacy_state_dir)"
    [[ -f "$d/$LEGACY_KEPT" ]] || return 0
    for f in state.db state.db-wal state.db-shm; do
        [[ -e "$d/$f" ]] && mv -f "$d/$f" "$d/$f.rolled-back"
    done
    mv -f "$d/$LEGACY_KEPT" "$d/state.redb" && LEGACY_KEPT=""
}
drop_legacy_state() {
    [[ -n "$LEGACY_KEPT" ]] || return 0
    rm -f "$(legacy_state_dir)/$LEGACY_KEPT"
    LEGACY_KEPT=""
}

# `pid` runs the installed build (it swapped, or the build it runs was
# put back): no longer one to hold back for.
unmark_stale() {
    [[ -f "$STALE_DAEMONS" ]] || return 0
    grep -vx "$1" "$STALE_DAEMONS" > "$STALE_DAEMONS.tmp" || true
    if [[ -s "$STALE_DAEMONS.tmp" ]]; then
        mv "$STALE_DAEMONS.tmp" "$STALE_DAEMONS"
    else
        rm -f "$STALE_DAEMONS.tmp" "$STALE_DAEMONS"
    fi
}

# Put the binaries installed before this run back, so what is installed
# is what the daemon runs: left in place, the new `ply` meeting the old
# daemon would have it swap itself without the checks above. Returns 1
# when there is no previous build to put back.
restore_previous_build() {
    local b
    for b in "${BINS[@]}"; do
        [[ -x "$BIN_DIR/.$b.prev" ]] || return 1
    done
    for b in "${BINS[@]}"; do
        cp -p "$BIN_DIR/.$b.prev" "$BIN_DIR/.$b.back" && mv -f "$BIN_DIR/.$b.back" "$BIN_DIR/$b"
        # The next install must see this build as changed again.
        rm -f "$BIN_DIR/.$b.sha256"
    done
    printf '%s\n' "$PREV_PLYD_VERSION" > "$PLYD_VERSION_FILE"
}

# The swap went through but the new image couldn't open the state: put
# the previous build back (all three binaries) and swap the daemon onto
# it. Returns 0 when the daemon is on the previous build again.
swap_back() {
    local pid="$1" dir="$2" status i=0
    if ! restore_previous_build; then
        warn "no previous build to go back to; the daemon stays on this one, locked"
        return 1
    fi
    rm -f "$dir/swap-status"
    restore_legacy_state
    kill -USR1 "$pid" 2>/dev/null || return 1
    while [[ ! -s "$dir/swap-status" && "$i" -lt 150 ]]; do
        sleep 0.1
        i=$((i + 1))
    done
    status="$(head -1 "$dir/swap-status" 2>/dev/null || true)"
    [[ "$status" == ok\ * ]]
}

# Swap the running daemon onto the plyd just installed, keeping every
# shell. Only when that is known to be safe: exactly one plyd, running
# the installed binary, started since the last install (so it runs the
# version that install recorded), and that version hot-swaps. Anything
# else returns 1 and the caller falls back to "restart when ready".
# On success the daemon is no longer stale.
#
# Under --migrate the folder has to go back before the build does, so
# this never puts the previous build back itself there: a key the new
# build can't read returns 1, and a state the new daemon couldn't open
# returns 3 (swapped, and to be swapped back), for the migrate's
# rollback.
hot_swap_daemon() {
    local running pid dir status i=0
    [[ -n "$PREV_PLYD_VERSION" ]] || return 1
    version_ge "$PREV_PLYD_VERSION" "$HOTSWAP_SINCE" || return 1
    running="$(installed_daemons)"
    [[ -n "$running" && "$(printf '%s\n' "$running" | wc -l | tr -d ' ')" == "1" ]] || return 1
    pid="$running"
    if printf '%s\n' "$PREV_STALE_PIDS" | grep -qx "$pid"; then
        return 1   # running something older than the last install
    fi
    if ! check_new_build_key; then
        [[ "$MODE" == "migrate" ]] && return 1
        if restore_previous_build; then
            unmark_stale "$pid"
            warn "this build was not installed: the previous one is back in $BIN_DIR"
            warn "run the installer again where you can answer the keychain prompt"
            return 2
        fi
        return 1
    fi
    dir="$(ply_runtime_dir)"
    rm -f "$dir/swap-status"
    keep_legacy_state
    # The windows on the build being left, before any of them follows the
    # switch (linux_follow_windows).
    if [[ "$(uname -s)" == "Linux" ]]; then
        PRE_SWAP_WINDOWS="$(old_build_windows)"
    fi
    info "switching the running daemon (pid $pid) to the new build in place…"
    kill -USR1 "$pid" 2>/dev/null || { drop_legacy_state; return 1; }
    # The new image writes `ok <version>` once every pane is adopted; the
    # old one writes `failed <why>` if it refused and is still serving.
    while [[ ! -s "$dir/swap-status" && "$i" -lt 150 ]]; do
        sleep 0.1
        i=$((i + 1))
    done
    status="$(head -1 "$dir/swap-status" 2>/dev/null || true)"
    case "$status" in
        ok\ *)
            ok "daemon is now plyd ${status#ok }, same pid; every shell kept running"
            unmark_stale "$pid"
            # Safe now that the daemon is this build: a client of another
            # version would start the upgrade path. The old image handed
            # the key over, so the state should be open; if it isn't, the
            # previous build had it open, so go back to that.
            if "$BIN_DIR/ply" store status 2>/dev/null | grep -q '^state: locked'; then
                warn "the new daemon couldn't open the session state:"
                "$BIN_DIR/ply" store status 2>/dev/null | head -1 >&2 || true
                [[ "$MODE" == "migrate" ]] && return 3
                if swap_back "$pid" "$dir"; then
                    unmark_stale "$pid"
                    warn "switched back to plyd $PREV_PLYD_VERSION; every shell, layout and the state are as they were"
                    warn "this build is not installed; the previous one is back in $BIN_DIR"
                    return 2
                fi
                warn "nothing is being saved until  ply store unlock"
            fi
            [[ "$MODE" == "migrate" ]] || drop_legacy_state
            return 0
            ;;
        failed\ *)
            drop_legacy_state
            warn "the daemon declined the switch: ${status#failed }"
            warn "it is still running the old build, with every shell"
            return 1
            ;;
        *)
            if kill -0 "$pid" 2>/dev/null; then
                warn "the daemon didn't report back on the switch within 15s"
            else
                warn "the daemon (pid $pid) is gone — reopen plyterm; sessions return from disk"
            fi
            return 1
            ;;
    esac
}

# 1. Locate or build the binaries. Priority: PLY_BIN → existing
# target/release/* → fresh cargo build (unless SKIP_BUILD=1).
SOURCE_DIR=""
if [[ -n "${PLY_BIN:-}" ]]; then
    # PLY_BIN can be a directory containing the binaries (release-
    # tarball flow) or a path to the GUI binary itself. Accept both.
    if [[ -d "$PLY_BIN" ]]; then
        SOURCE_DIR="$PLY_BIN"
    elif [[ -x "$PLY_BIN" ]]; then
        SOURCE_DIR="$(dirname "$PLY_BIN")"
    else
        warn "PLY_BIN=$PLY_BIN — not a dir or executable file"
        exit 1
    fi
    for b in "${BINS[@]}"; do
        if [[ ! -x "$SOURCE_DIR/$b" ]]; then
            warn "PLY_BIN dir is missing $b — was the tarball extracted intact?"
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
    info "SKIP_BUILD=1 — reusing target/release/{ply,plyd,ply-ai}"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass PLY_BIN=<dir-with-binaries> to skip the build step"
        exit 1
    fi
    info "building release binaries (this can take a couple of minutes)…"
    cargo build --release --workspace
    SOURCE_DIR="target/release"
    ok "built target/release/{ply,plyd,ply-ai}"
fi
for b in "${BINS[@]}"; do
    if [[ ! -x "$SOURCE_DIR/$b" ]]; then
        warn "binary not found at $SOURCE_DIR/$b"
        exit 1
    fi
done

# 1a. Linux: wait for a daemon that can't switch builds in place.
#
# On macOS an install goes ahead and holds the window back until `restart
# now`. Linux has no window the installer relaunches, and the first new
# `ply` to meet the old daemon (a window opened from the launcher, a `ply`
# in a shell) would replace it at a moment nobody chose, ending every
# shell. So nothing is installed and nothing is stopped: the user restarts
# the daemon when ready, then runs this again. Exit 75 (EX_TEMPFAIL): klug
# reports the product as waiting and goes on with the others.
# PLY_NO_RELAUNCH=1 installs anyway, as on macOS.
WAIT_FOR_RESTART=75

# Why the running daemons ($1, one pid per line) can't switch to a new
# build in place; nothing when they can.
cannot_switch_why() {
    local running="$1" n pid
    n="$(printf '%s\n' "$running" | wc -l | tr -d ' ')"
    pid="$(printf '%s\n' "$running" | head -1)"
    if [[ "$n" != "1" ]]; then
        echo "$n daemons run $BIN_DIR/plyd"
    elif [[ -z "$PREV_PLYD_VERSION" ]]; then
        echo "its version isn't known ($PLYD_VERSION_FILE is missing)"
    elif ! version_ge "$PREV_PLYD_VERSION" "$HOTSWAP_SINCE"; then
        echo "plyd $PREV_PLYD_VERSION predates switching in place ($HOTSWAP_SINCE)"
    elif grep -qx "$pid" "$STALE_DAEMONS" 2>/dev/null; then
        echo "it runs a build older than the last install"
    fi
    return 0
}

# The shells (every pane's process) the daemons in $1 hold: what a restart
# ends.
daemon_shell_count() {
    local p count=0 shells
    for p in $1; do
        shells="$(daemon_children "$p" | wc -l | tr -d ' ')"
        count=$((count + shells))
    done
    echo "$count"
}

# The machine-readable line klug reads (tools/klug/src/plyrestart.rs) when
# this installer waits for a daemon that can't switch in place: with it,
# and exit 75, klug explains, asks, and restarts Ply itself on a yes, so
# its Keychain grant reaches the new build. One line, `key=value` fields,
# `why` last (it has spaces).
klug_restart_signal() { # pid shells why
    echo "klug-signal: ply-restart-needed pid=$1 shells=$2 why=$3"
}

# KLUG_PLY_RESTART=1: klug installs this build to restart the daemon onto
# it right after (the user said yes), so there is nothing to wait for.
linux_wait_for_unswappable_daemon() {
    [[ "$(uname -s)" == "Linux" && -z "${PLY_NO_RELAUNCH:-}" ]] || return 0
    [[ "${KLUG_PLY_RESTART:-}" != "1" ]] || return 0
    [[ "$MODE" == "upgrade" || "$MODE" == "migrate" || "$MODE" == "full" ]] || return 0
    local running pid why count
    running="$(installed_daemons)"
    [[ -n "$running" ]] || return 0
    pid="$(printf '%s\n' "$running" | head -1)"
    why="$(cannot_switch_why "$running")"
    [[ -n "$why" ]] || return 0
    count="$(daemon_shell_count "$running")"
    echo
    warn "plyd $(printf '%s\n' "$running" | tr '\n' ' ' | sed 's/ $//') holds $count shell$([[ "$count" == 1 ]] || echo s); they end when it restarts, and it can't switch to the new build in place: $why"
    warn "nothing was installed and nothing was stopped; every shell is still running"
    if [[ "${KLUG:-}" == "1" ]]; then
        echo "  klug says what restarting it means and offers to do it."
    else
        echo "  When you're ready: type \`restart now\` in plyterm's palette (Super+;), or"
        echo "  run \`kill -TERM $pid\` (sessions, tabs, layout and scrollback come back;"
        echo "  the shells don't). Then run this again."
    fi
    klug_restart_signal "$pid" "$count" "$why"
    exit "$WAIT_FOR_RESTART"
}
linux_wait_for_unswappable_daemon

# 1b. --migrate: move ~/.ply to ~/.klugutils/data/ply under a running plyd.
#
# Nothing is stopped. The move is one rename(2) on one filesystem, so
# every file plyd and the shells have open stays valid, and ~/.ply is
# left as a symlink to the new folder: shells started before hold
# ~/.ply paths (ZDOTDIR, PLY_SHELL_INTEGRATION) and keep working. The
# install and the hot-swap below are --upgrade's; the new plyd then
# resolves everything to the new folder. Any failure from the move on
# puts the folder, the binaries and the daemon back (migrate_on_exit).
MIGRATING=0         # the folder was moved by this run
INSTALLED=0         # the new binaries are in $BIN_DIR
SWAPPED=0           # the running plyd was swapped onto them
SWAP_PID=""         # that plyd
SHELLS_BEFORE=""    # its children (every pane's process) before the move
MIGRATE_AT=""       # Unix seconds of the move
MIGRATE_MADE=""     # the topmost folder the move had to create
MIGRATE_OLD_ACCOUNT=""  # a scratch store's hashed account, re-filed after
REFILED_KEY=""      # the scratch test-keystore copy made for the new account
MIGRATE_DONE=0

dev_of() {
    if [[ "$(uname -s)" == "Darwin" ]]; then stat -f %d "$1"; else stat -c %d "$1"; fi
}

canon_dir() {
    (cd -P "$1" 2>/dev/null && pwd)
}

migrate_refuse() {
    warn "--migrate: $*"
    warn "nothing was changed"
    exit 1
}

# Everything that has to hold before anything is touched.
migrate_preflight() {
    if [[ -n "${PLY_STATE_DIR:-}" || -n "${XDG_DATA_HOME:-}" ]]; then
        migrate_refuse "the session state isn't in ~/.ply (PLY_STATE_DIR or XDG_DATA_HOME is set); its key's Keychain account is a hashed one, which a move would strand"
    fi
    if [[ -L "$OLD_DIR" || ! -e "$OLD_DIR" ]]; then
        if [[ -d "$NEW_DIR" ]]; then
            info "ply's folder is already $NEW_DIR: nothing to move, upgrading"
            MODE="upgrade"
            return 0
        fi
        if [[ ! -L "$OLD_DIR" ]]; then
            info "there is no $OLD_DIR to move: upgrading"
            MODE="upgrade"
            return 0
        fi
        migrate_refuse "$OLD_DIR is a symlink, but $NEW_DIR isn't a folder"
    fi
    [[ -d "$OLD_DIR" ]] || migrate_refuse "$OLD_DIR isn't a folder"
    if [[ -e "$NEW_DIR" || -L "$NEW_DIR" ]]; then
        migrate_refuse "both $OLD_DIR and $NEW_DIR exist; move one of them aside by hand first"
    fi
    # One filesystem, or `mv` would copy instead of rename: plyd's open
    # files would then point at the old copy.
    local anc
    anc="$(dirname "$NEW_DIR")"
    while [[ ! -e "$anc" ]]; do anc="$(dirname "$anc")"; done
    if [[ "$(dev_of "$OLD_DIR")" != "$(dev_of "$anc")" ]]; then
        migrate_refuse "$NEW_DIR would be on another filesystem than $OLD_DIR; the move has to be a rename"
    fi
    # The key: the real ~/.ply's is filed under `db-key`, and so is the
    # new folder's (klug-paths' rule; the symlink resolves to it). Any
    # other account is a hash of the folder's path, which the move
    # changes: refused, but in a scratch install on a debug build, whose
    # keys are files in the folder itself and are re-filed after the move.
    local out account kind
    out="$("$SOURCE_DIR/plyd" --key-account "$OLD_DIR")" \
        || migrate_refuse "the new plyd couldn't say which account the state's key is under"
    account="$(awk '$1 == "account" {print $2}' <<<"$out")"
    kind="$(awk '$1 == "keystore" {print $2}' <<<"$out")"
    if [[ "$account" != "db-key" ]]; then
        if [[ "$SCRATCH" == "1" && "$kind" == "test" ]]; then
            MIGRATE_OLD_ACCOUNT="$account"
        else
            migrate_refuse "the state's key is filed under $account, not db-key: this isn't your real ~/.ply (a scratch HOME, or KLUG_HOME set), and the move would strand the key"
        fi
    fi
    # The running daemon has to switch builds in place: nothing is ever
    # stopped, and the folder goes back only onto a build that can. One
    # that can't makes this wait (exit 75, nothing changed), as on Linux:
    # under klug the line klug_restart_signal prints lets klug restart it
    # once the user says yes, then run this again.
    local running pid b why count
    running="$(installed_daemons)"
    if [[ -n "$running" ]]; then
        if [[ "$(printf '%s\n' "$running" | wc -l | tr -d ' ')" != "1" ]]; then
            migrate_refuse "more than one plyd runs $BIN_DIR/plyd"
        fi
        pid="$running"
        why="$(cannot_switch_why "$running")"
        if [[ -n "$why" ]]; then
            count="$(daemon_shell_count "$running")"
            warn "--migrate: the running plyd (pid $pid) can't switch to a new build in place ($why); it holds $count shell$([[ "$count" == 1 ]] || echo s), which end when it restarts"
            warn "nothing was changed"
            if [[ "${KLUG:-}" == "1" ]]; then
                echo "  klug says what restarting it means and offers to do it."
            else
                echo "  Run --upgrade, type \`restart now\` in the palette when ready, then --migrate."
            fi
            klug_restart_signal "$pid" "$count" "$why"
            exit "$WAIT_FOR_RESTART"
        fi
        for b in "${BINS[@]}"; do
            [[ -x "$BIN_DIR/$b" ]] || migrate_refuse "no installed $BIN_DIR/$b to go back to if the move fails"
        done
    fi
    return 0
}

migrate_fail() {
    warn "--migrate failed: $*"
    exit 1   # migrate_on_exit puts everything back
}

# Rename the folder, leave the symlink, re-file a scratch key.
migrate_move() {
    if [[ ! -d "$KLUG_ROOT" ]]; then
        MIGRATE_MADE="$KLUG_ROOT"
    elif [[ ! -d "$KLUG_ROOT/data" ]]; then
        MIGRATE_MADE="$KLUG_ROOT/data"
    fi
    if [[ -n "$MIGRATE_MADE" ]]; then
        mkdir -p "$KLUG_ROOT/data"
        chmod 700 "$MIGRATE_MADE" "$KLUG_ROOT/data"
    fi
    SWAP_PID="$(installed_daemons)"
    if [[ -n "$SWAP_PID" ]]; then
        SHELLS_BEFORE="$(daemon_children "$SWAP_PID" | tr '\n' ' ')"
    fi
    MIGRATE_AT="$(date +%s)"
    [[ ! -e "$NEW_DIR" && ! -L "$NEW_DIR" ]] || migrate_fail "$NEW_DIR appeared"
    info "moving $OLD_DIR to $NEW_DIR (plyd keeps running; its open files stay valid)…"
    mv "$OLD_DIR" "$NEW_DIR" || migrate_fail "couldn't rename $OLD_DIR to $NEW_DIR"
    MIGRATING=1
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "rename" ]]; then
        migrate_fail "KLUG_MIGRATE_FAIL_AFTER=rename"
    fi
    ln -s "$NEW_DIR" "$OLD_DIR" || migrate_fail "couldn't link $OLD_DIR to $NEW_DIR"
    ok "moved $OLD_DIR to $NEW_DIR; $OLD_DIR links to it for the shells already running"
    if [[ -n "$MIGRATE_OLD_ACCOUNT" ]]; then
        local out account store from
        out="$("$SOURCE_DIR/plyd" --key-account "$NEW_DIR")" \
            || migrate_fail "the new plyd couldn't name the new folder's account"
        account="$(awk '$1 == "account" {print $2}' <<<"$out")"
        store="$(awk '$1 == "keystore" {print $3}' <<<"$out")"
        from="$store/$MIGRATE_OLD_ACCOUNT"
        if [[ -n "$account" && "$account" != "$MIGRATE_OLD_ACCOUNT" && -f "$from" && ! -e "$store/$account" ]]; then
            cp -p "$from" "$store/$account" || migrate_fail "couldn't re-file the scratch key"
            REFILED_KEY="$store/$account"
            info "scratch: the test key is re-filed from $MIGRATE_OLD_ACCOUNT to $account"
        fi
    fi
    # When the move happened, for klug's cleanup: it removes the symlink
    # once no shell from before then is alive (ply daemon shells --before).
    (umask 077 && printf '%s\n' "$MIGRATE_AT" > "$NEW_DIR/migrated-at") \
        || migrate_fail "couldn't write $NEW_DIR/migrated-at"
}

# After the install: swap plyd onto the new build, then check the state
# opens with its key, the socket answers in the new folder and every
# shell from before the move is alive.
migrate_switch_and_check() {
    local rc=0 out sock st db p ppid n
    if [[ -n "$SWAP_PID" ]]; then
        hot_swap_daemon && rc=0 || rc=$?
        case "$rc" in
            0) SWAPPED=1 ;;
            3) SWAPPED=1; migrate_fail "the new plyd couldn't open the session state in $NEW_DIR" ;;
            *) migrate_fail "plyd (pid $SWAP_PID) didn't switch to the new build" ;;
        esac
    else
        info "no plyd is running; the next one starts in $NEW_DIR"
    fi
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "install" ]]; then
        migrate_fail "KLUG_MIGRATE_FAIL_AFTER=install"
    fi
    if ! out="$(run_with_timeout 120 "$BIN_DIR/plyd" --check-key)"; then
        migrate_fail "the state in $NEW_DIR doesn't open with its key: ${out#plyd: }"
    fi
    ok "$out"
    [[ -n "$SWAP_PID" ]] || return 0
    sock="$(ply_runtime_dir)/sock"
    [[ -S "$sock" ]] || migrate_fail "no socket at $sock"
    if [[ -z "${XDG_RUNTIME_DIR:-}" && "$(canon_dir "$(dirname "$sock")")" != "$(canon_dir "$NEW_DIR")/run" ]]; then
        migrate_fail "the socket isn't in $NEW_DIR/run: $sock"
    fi
    st="$("$BIN_DIR/ply" store status --json 2>&1)" || migrate_fail "plyd doesn't answer at $sock: $st"
    [[ "$st" == *'"state":"open"'* ]] || migrate_fail "the state isn't open after the switch: $st"
    db="$(grep -o '"db":"[^"]*"' <<<"$st" | head -1 | cut -d'"' -f4)"
    if [[ "$(canon_dir "$(dirname "$db")")" != "$(canon_dir "$NEW_DIR")" ]]; then
        migrate_fail "plyd has the state open from $db, not from $NEW_DIR"
    fi
    ok "plyd answers at $sock with the state open from $NEW_DIR"
    n=0
    for p in $SHELLS_BEFORE; do
        ppid="$(ps -o ppid= -p "$p" 2>/dev/null | tr -d ' ')"
        [[ "$ppid" == "$SWAP_PID" ]] || migrate_fail "pane process $p from before the move is gone"
        n=$((n + 1))
    done
    ok "plyd (pid $SWAP_PID) kept all $n of its shells from before the move"
}

# EXIT trap of a migrate: unless it finished, put back what it changed,
# in the order that leaves plyd consistent: the folder first, so the
# build swapped back in resolves ~/.ply again.
migrate_on_exit() {
    local rc=$?
    trap - EXIT
    if [[ "$MIGRATE_DONE" == "1" ]]; then
        exit "$rc"
    fi
    set +e
    if [[ "$MIGRATING" == "1" || "$INSTALLED" == "1" ]]; then
        warn "putting everything back as it was…"
    fi
    [[ -n "$REFILED_KEY" ]] && rm -f "$REFILED_KEY"
    if [[ "$MIGRATING" == "1" ]]; then
        rm -f "$NEW_DIR/migrated-at"
        [[ -L "$OLD_DIR" ]] && rm -f "$OLD_DIR"
        if [[ ! -e "$OLD_DIR" ]] && mv "$NEW_DIR" "$OLD_DIR"; then
            ok "$OLD_DIR is back where it was"
        else
            warn "couldn't move $NEW_DIR back to $OLD_DIR: do that by hand"
        fi
    fi
    if [[ -n "$MIGRATE_MADE" ]]; then
        rmdir "$KLUG_ROOT/data" 2>/dev/null
        [[ "$MIGRATE_MADE" == "$KLUG_ROOT" ]] && rmdir "$KLUG_ROOT" 2>/dev/null
    fi
    if [[ "$SWAPPED" == "1" ]]; then
        if swap_back "$SWAP_PID" "$(ply_runtime_dir)"; then
            unmark_stale "$SWAP_PID"
            ok "plyd (pid $SWAP_PID) is back on plyd $PREV_PLYD_VERSION, every shell kept; the previous build is in $BIN_DIR"
        else
            warn "plyd (pid $SWAP_PID) didn't switch back; its shells are still running"
        fi
    elif [[ "$INSTALLED" == "1" ]]; then
        if restore_previous_build; then
            ok "the previous build is back in $BIN_DIR"
        else
            warn "there was no previous build to put back in $BIN_DIR"
        fi
    fi
    exit 1
}

if [[ "$MODE" == "migrate" ]]; then
    migrate_preflight
fi
if [[ "$MODE" == "migrate" ]]; then
    trap migrate_on_exit EXIT
    migrate_move
fi

# 2. Install binaries. Retire the pre-1.2 names (pyre / pyred / pyre-ai)
# so two daemons never fight over the state file; the old daemon itself
# is stopped by the first `ply` launch, which also moves ~/.pyre to ~/.ply.
mkdir -p "$BIN_DIR"
for old in pyre pyred pyre-ai; do
    if [[ -e "$BIN_DIR/$old" ]]; then
        rm -f "$BIN_DIR/$old" && info "removed old $BIN_DIR/$old (renamed to plyterm)"
    fi
done
if [[ "$SCRATCH" != "1" && -d /Applications/Pyre.app ]]; then
    rm -rf /Applications/Pyre.app && info "removed /Applications/Pyre.app (now Plyterm.app)"
fi

# Did this binary change since the last install? The installed copies
# are re-signed below, so their bytes never match a fresh build; compare
# the unsigned build with the hash recorded next to it last time. No
# record, or no shasum, counts as changed: the cautious answer, because
# a changed daemon is what makes the relaunch below hold back.
binary_changed() {
    local src="$1" sidecar="$2" new old
    new="$(sha256_of "$src")" || return 0
    [[ -n "$new" && -r "$sidecar" ]] || return 0
    old="$(cat "$sidecar" 2>/dev/null)" || return 0
    [[ "$new" != "$old" ]]
}

PLY_CHANGED=0
PLYD_CHANGED=0
for b in "${BINS[@]}"; do
    sidecar="$BIN_DIR/.$b.sha256"
    changed=0
    if binary_changed "$SOURCE_DIR/$b" "$sidecar"; then changed=1; fi
    case "$b" in   # ply-ai needs no relaunch: each AI pane starts it afresh
        ply)  PLY_CHANGED=$changed ;;
        plyd) PLYD_CHANGED=$changed ;;
    esac
    # What was installed before, signed as it was, so a swap that leaves
    # the daemon worse off can go back to it (`swap_back`). All three: a
    # new `ply` meeting an old plyd would start the upgrade path again.
    if [[ -x "$BIN_DIR/$b" ]]; then
        cp -p "$BIN_DIR/$b" "$BIN_DIR/.$b.prev" 2>/dev/null || rm -f "$BIN_DIR/.$b.prev"
    fi
    install -m 755 "$SOURCE_DIR/$b" "$BIN_DIR/$b"
    if hash="$(sha256_of "$SOURCE_DIR/$b")" && [[ -n "$hash" ]]; then
        printf '%s\n' "$hash" > "$sidecar" || rm -f "$sidecar"
    else
        rm -f "$sidecar"
    fi
    if [[ "$b" == "plyd" ]]; then
        # `plyd 1.5.1` → `1.5.1`, for the next install's hot-swap check.
        if v="$("$SOURCE_DIR/plyd" --version 2>/dev/null | head -1 | awk '{print $2}')" \
            && [[ -n "$v" ]]; then
            printf '%s\n' "$v" > "$PLYD_VERSION_FILE" || rm -f "$PLYD_VERSION_FILE"
        else
            rm -f "$PLYD_VERSION_FILE"
        fi
    fi
    if [[ "$changed" == "1" ]]; then
        ok "installed $BIN_DIR/$b"
    else
        ok "installed $BIN_DIR/$b (unchanged)"
    fi
done
INSTALLED=1

# A plyd that was running when a different plyd was installed keeps
# running the old code until it restarts, and the *next* install may
# find plyd unchanged against its record. Remember those daemons by pid
# (pruning any that have since gone) so a later install still treats
# the running daemon as old and doesn't relaunch a window onto it.
note_stale_daemons() {
    local running pid keep=""
    running="$(plyd_pids)"
    for pid in $running; do
        if [[ "$PLYD_CHANGED" == "1" ]] || grep -qx "$pid" "$STALE_DAEMONS" 2>/dev/null; then
            keep+="$pid"$'\n'
        fi
    done
    if [[ -n "$keep" ]]; then
        printf '%s' "$keep" > "$STALE_DAEMONS" || true
    else
        rm -f "$STALE_DAEMONS"
    fi
}
# Daemons already stale before this install run code older than the
# last install, of no known version: never hot-swapped (see below).
PREV_STALE_PIDS="$(cat "$STALE_DAEMONS" 2>/dev/null || true)"
note_stale_daemons

# 2a-pre. macOS-only: code-sign the binaries with a stable self-signed
# identity so TCC permission grants (Documents/Downloads/Desktop access)
# persist across rebuilds. Without this, every new build has a fresh
# cdhash and macOS re-prompts the user every single time.
#
# We auto-create the cert on first run via openssl + `security import`.
# The trust step uses user-domain `add-trusted-cert`, which on modern
# macOS prompts for Touch ID / password once and then sticks.
# `PLY_SKIP_CODESIGN=1` opts out entirely.

create_codesign_cert() {
    local cert="$1"
    info "creating '$cert' self-signed code-signing cert (one-time)…"
    info "macOS may ask for your password to mark it as trusted."

    # macOS-bundled LibreSSL produces a PKCS#12 that `security import`
    # accepts; Homebrew's OpenSSL 3.x defaults break unless you pin
    # specific algorithms. Prefer /usr/bin/openssl when present.
    local ossl="openssl"
    if [[ -x /usr/bin/openssl ]]; then ossl="/usr/bin/openssl"; fi

    local tmpdir
    tmpdir="$(mktemp -d)"
    local conf="$tmpdir/openssl.cnf"
    # Cert shape that codesign + Apple's keychain actually accept:
    # - keyUsage = digitalSignature, NON-critical. Marking it critical
    #   or adding keyCertSign makes `find-identity` annotate "Invalid
    #   Key Usage for policy" and codesign refuses.
    # - extendedKeyUsage = codeSigning, NON-critical for the same
    #   reason.
    # - basicConstraints = CA:FALSE (no critical flag).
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
        warn "openssl req failed — cert NOT created"
        rm -rf "$tmpdir"
        return 1
    fi

    # PKCS#12 bundle so `security import` can take both halves at once.
    # NB: empty PKCS#12 passwords trigger "MAC verification failed"
    # on macOS — `security import` has a long-standing bug there. We
    # pick a fixed local-only password; the bundle is deleted right
    # after import so the password never escapes this function.
    local p12_pass="ply-codesign-installer"
    if ! "$ossl" pkcs12 -export \
            -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" \
            -password "pass:$p12_pass" -name "$cert" \
            >/dev/null 2>&1; then
        warn "openssl pkcs12 failed — cert NOT created"
        rm -rf "$tmpdir"
        return 1
    fi

    local login_kc="$HOME/Library/Keychains/login.keychain-db"
    # Only codesign may use the private key (it asks once; pick Always
    # Allow). Not -A: the state key's keychain item trusts plyd as signed
    # by this identity, so an app that could sign with it could sign its
    # own "plyd" and read the state key without a prompt.
    if ! security import "$tmpdir/bundle.p12" \
            -k "$login_kc" -P "$p12_pass" \
            -T /usr/bin/codesign \
            >/dev/null 2>&1; then
        warn "security import failed — cert NOT created"
        rm -rf "$tmpdir"
        return 1
    fi

    # Trust step: without this, `find-identity -p codesigning -v` won't
    # list the cert and `codesign --sign` refuses to use it. User-domain
    # trust (no -d flag) avoids needing sudo on modern macOS but does
    # surface a one-time auth prompt. We don't fail the install if this
    # bombs — `sign_for_tcc` will just skip and the user can re-run.
    security add-trusted-cert -r trustRoot -p codeSign \
        -k "$login_kc" "$tmpdir/cert.pem" >/dev/null 2>&1 \
        || warn "trust setup didn't complete (you can re-run install.sh to retry)"

    rm -rf "$tmpdir"

    if security find-identity -p codesigning -v 2>/dev/null \
            | grep -q "\"$cert\""; then
        ok "created '$cert' in your login keychain"
        return 0
    else
        warn "cert imported but not visible as a code-signing identity"
        warn "(see docs/CODE_SIGNING.md → Troubleshooting)"
        return 1
    fi
}

has_identity() {
    security find-identity -p codesigning -v 2>/dev/null | grep -q "\"$1\""
}

# The identity to sign with: PLY_CODESIGN_CERT (ply's own knob), else
# SIGN_IDENTITY (klug's, for every product), else `klugutils-codesign`
# when it exists (the one certificate klug makes), else today's: a
# `pyre-codesign` from a pre-1.2 install (no new trust prompt, TCC
# grants carry over), else `ply-codesign`. A scratch install signs
# ad hoc (`-`).
signing_identity() {
    if [[ "$SCRATCH" == "1" ]]; then echo "-"; return; fi
    if [[ -n "${PLY_CODESIGN_CERT:-}" ]]; then echo "$PLY_CODESIGN_CERT"; return; fi
    if [[ -n "${SIGN_IDENTITY:-}" ]]; then echo "$SIGN_IDENTITY"; return; fi
    if has_identity klugutils-codesign; then echo "klugutils-codesign"; return; fi
    if has_identity pyre-codesign; then echo "pyre-codesign"; return; fi
    echo "ply-codesign"
}

sign_for_tcc() {
    if [[ "$(uname -s)" != "Darwin" ]]; then return; fi
    if [[ "${PLY_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "PLY_SKIP_CODESIGN=1 — skipping signing"
        return
    fi
    local cert b
    cert="$(signing_identity)"
    if [[ "$cert" == "-" ]]; then
        for b in "${BINS[@]}"; do
            codesign --force --sign - "$BIN_DIR/$b" 2>/dev/null \
                || warn "ad-hoc codesign failed for $BIN_DIR/$b"
        done
        ok "signed binaries ad hoc"
        return
    fi
    if ! has_identity "$cert"; then
        # Only auto-create the default cert. If the user explicitly set
        # PLY_CODESIGN_CERT or SIGN_IDENTITY to something else, assume
        # they manage that cert themselves (klug makes klugutils-codesign)
        # and don't surprise them with creation.
        if [[ "$cert" == "ply-codesign" ]]; then
            if ! create_codesign_cert "$cert"; then
                return
            fi
        else
            info "no '$cert' code-signing identity in your login keychain"
            info "(skipping signing — set SIGN_IDENTITY / PLY_CODESIGN_CERT or see docs/CODE_SIGNING.md)"
            return
        fi
    fi
    info "signing binaries with '$cert' (TCC grants will persist)…"
    local failed=0
    for b in "${BINS[@]}"; do
        if ! codesign --force --sign "$cert" "$BIN_DIR/$b" 2>/dev/null; then
            warn "codesign failed for $BIN_DIR/$b"
            failed=1
            continue
        fi
        # klug's Keychain grant (klugutils docs/plans/klug-one-password.md): in a
        # klug run, adds this build to the product's Keychain items so macOS
        # doesn't ask for them; a no-op (`:`) otherwise. Never fails the install.
        "${KLUG_GRANT:-:}" "$BIN_DIR/$b" || true
    done
    if [[ "$failed" == "0" ]]; then
        ok "signed binaries with '$cert'"
    fi
}
sign_for_tcc

# 2a. Smoke-test the freshly-installed ply. `--version` is cheap.
if version_out="$("$BIN_DIR/ply" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/ply --version\` did not run cleanly"
fi

# 2a'. The one we installed has to be the one `ply` runs. Being *on*
# PATH isn't enough — an older copy earlier on PATH (a previous prefix,
# a tarball directory, /usr/local/bin) silently wins every command,
# and an old enough one treats unknown arguments as a session name and
# opens a window. Report the shadow by path rather than running it.
if resolved="$(command -v ply 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/ply" ]]; then
    echo
    warn "\`ply\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/ply"
    warn "Put $BIN_DIR earlier in PATH, or remove the other copy."
fi

# 2b. macOS-only: build & install Plyterm.app so the Dock / Launchpad /
# Cmd-Tab show the real ply icon. The .app is a thin shim around
# the binary we just installed, so updates flow through automatically.
maybe_install_macapp() {
    if [[ "${PLY_SKIP_MACAPP:-0}" == "1" ]]; then
        info "PLY_SKIP_MACAPP=1 — skipping Plyterm.app build"
        return
    fi
    if [[ "$(uname -s)" != "Darwin" ]]; then return; fi
    if [[ ! -x "$REPO_ROOT/scripts/macapp.sh" ]]; then return; fi
    if [[ ! -f "$REPO_ROOT/assets/plyterm.icns" ]]; then
        info "no assets/plyterm.icns in tree — skipping Plyterm.app build"
        info "(rebuild it with \`iconutil -c icns assets/plyterm.iconset -o assets/plyterm.icns\`)"
        return
    fi
    if [[ "$SCRATCH" == "1" && "$APP_DIR" == "/Applications" ]]; then
        warn "KLUG_SCRATCH=1 never installs into /Applications — skipping Plyterm.app"
        return
    fi
    info "building Plyterm.app for the Dock + Launchpad…"
    if PLY_SHIM_BIN="$BIN_DIR/ply" APP_DIR="$APP_DIR" KLUG_SCRATCH="$SCRATCH" \
        SIGN_IDENTITY="$(signing_identity)" \
        "$REPO_ROOT/scripts/macapp.sh" --install >/dev/null 2>&1; then
        ok "installed $APP_DIR/Plyterm.app (drag onto Dock to pin)"
    else
        warn "Plyterm.app build/install failed — ply still works from CLI"
        warn "(run \`./scripts/macapp.sh\` directly for the error)"
    fi
}

# 2c. Linux: a desktop entry and the icon, so app launchers (and Pluck's)
# list Plyterm. Refreshed on every install, like the Mac's .app; Exec is
# the installed path, since a launcher's PATH may not have $BIN_DIR.
maybe_install_desktop_entry() {
    if [[ "$(uname -s)" == "Darwin" ]]; then return; fi
    local data="${XDG_DATA_HOME:-$HOME/.local/share}" src="$REPO_ROOT/assets/plyterm.desktop"
    if [[ ! -f "$src" ]]; then
        [[ -f "${SOURCE_DIR:-}/plyterm.desktop" ]] || return 0
        src="$SOURCE_DIR/plyterm.desktop"
    fi
    mkdir -p "$data/applications" "$data/icons/hicolor/256x256/apps" "$data/icons/hicolor/scalable/apps"
    sed -e "s|^Exec=ply |Exec=$BIN_DIR/ply |" -e "s|^TryExec=ply\$|TryExec=$BIN_DIR/ply|" \
        "$src" > "$data/applications/plyterm.desktop.tmp" \
        && mv -f "$data/applications/plyterm.desktop.tmp" "$data/applications/plyterm.desktop"
    [[ -f "$REPO_ROOT/assets/plyterm-256.png" ]] \
        && cp -f "$REPO_ROOT/assets/plyterm-256.png" "$data/icons/hicolor/256x256/apps/plyterm.png"
    [[ -f "$REPO_ROOT/assets/plyterm.svg" ]] \
        && cp -f "$REPO_ROOT/assets/plyterm.svg" "$data/icons/hicolor/scalable/apps/plyterm.svg"
    ok "installed $data/applications/plyterm.desktop (app launchers list Plyterm)"
}

# Linux, after plyd switched builds: the windows still on the build it
# left. A window from 3.14.1 on follows the daemon by itself (it
# re-executes in place when it reconnects to another build), so it is
# given a moment. One older can't: the installer starts its replacement
# on the old window's own display (its environment, read from /proc),
# attached to its session (`ply -f`, as the desktop entry runs it) and
# detached from this script (setsid), and only once that one is attached
# asks the old one to quit (SIGTERM; plyd is never signalled). Every
# shell is plyd's, so nothing ends, this script's own output included
# when it runs in one of that window's panes.

# The windows running the installed ply as it was before this install:
# the file has been replaced since, so /proc says `(deleted)`. A scratch
# install's $BIN_DIR is its own, so it only ever finds its own windows.
old_build_windows() {
    local pid exe want
    want="$(cd -P "$BIN_DIR" && pwd)/ply"
    for pid in $(ply_pids); do
        exe="$(readlink "/proc/$pid/exe" 2>/dev/null || true)"
        [[ "$exe" == "$want (deleted)" ]] && printf '%s\n' "$pid"
    done
    return 0
}

# The release window $1 runs: its own binary, still readable through
# /proc after the install replaced the file, asked `--version` (which
# reads nothing else, in every release). Empty when it won't say.
window_version() {
    run_with_timeout 5 "/proc/$1/exe" --version 2>/dev/null | head -1 | awk '$1 == "ply" {print $2}'
}

# Windows attached to plyd right now, over every session.
windows_attached() {
    "$BIN_DIR/ply" ls --json 2>/dev/null | grep -o '"windows_open":[0-9]*' \
        | awk -F: '{n += $2} END {print n + 0}'
}

# Start window $1's replacement and, once it is attached, quit $1.
# Returns 1, leaving $1 alone, when there is no display to start one on
# or the new one didn't attach.
relaunch_window() {
    local pid="$1" e display="" log=/dev/null before new i
    local -a envs=() argv=() run=(-f)
    mapfile -d '' argv <"/proc/$pid/environ" 2>/dev/null || return 1
    # Its environment, but the runtime folder this script reached plyd
    # through: a window that looked elsewhere for the socket would start a
    # second daemon.
    for e in "${argv[@]}"; do
        case "$e" in
            XDG_RUNTIME_DIR=*) continue ;;
            DISPLAY=?* | WAYLAND_DISPLAY=?*) display="${e#*=}" ;;
        esac
        envs+=("$e")
    done
    [[ -z "${XDG_RUNTIME_DIR:-}" ]] || envs+=("XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR")
    [[ -n "$display" ]] || return 1
    argv=()
    # Its session, when it was started with one; else what a bare window
    # opens (the last session), as the desktop entry does.
    mapfile -d '' argv <"/proc/$pid/cmdline" 2>/dev/null || true
    for ((i = 1; i + 1 < ${#argv[@]}; i++)); do
        if [[ "${argv[i]}" == attach ]]; then
            run+=(attach "${argv[i + 1]}")
            break
        fi
    done
    # Its log, when it had one: a file on stderr.
    e="$(readlink "/proc/$pid/fd/2" 2>/dev/null || true)"
    [[ -f "$e" && -w "$e" ]] && log="$e"
    before="$(windows_attached)"
    # No job control in a script, so the background job isn't a process
    # group leader and setsid execs in place: $! is the new window.
    setsid env -i "${envs[@]}" "$BIN_DIR/ply" "${run[@]}" </dev/null >>"$log" 2>&1 &
    new=$!
    i=0
    until (( $(windows_attached) > before )); do
        if ! kill -0 "$new" 2>/dev/null || (( i >= 300 )); then
            kill -TERM "$new" 2>/dev/null || true
            warn "the new window for $pid didn't attach (display $display); the old one is left open"
            return 1
        fi
        sleep 0.1
        i=$((i + 1))
    done
    # Still the window it was (a pid is reused only once it has gone).
    if [[ "$(readlink "/proc/$pid/exe" 2>/dev/null || true)" == *"/ply (deleted)" ]]; then
        kill -TERM "$pid" 2>/dev/null || true
    fi
    i=0
    while kill -0 "$pid" 2>/dev/null && (( i < 100 )); do
        sleep 0.1
        i=$((i + 1))
    done
    if kill -0 "$pid" 2>/dev/null; then
        warn "window $pid didn't quit; its replacement (pid $new) is attached — close the old one by hand"
    else
        ok "window $pid → pid $new on display $display, attached (${run[*]}); the old window quit"
    fi
    return 0
}

linux_follow_windows() {
    local pids pid v e left followers=() others=() i=0 failed=0
    # Those on the old build when plyd was told to switch, and any since.
    pids="$(printf '%s\n%s\n' "$PRE_SWAP_WINDOWS" "$(old_build_windows)" | awk 'NF && !seen[$0]++')"
    [[ -n "$pids" ]] || return 0
    for pid in $pids; do
        kill -0 "$pid" 2>/dev/null || continue
        if [[ "$(readlink "/proc/$pid/exe" 2>/dev/null || true)" != *" (deleted)" ]]; then
            ok "window $pid followed the daemon onto the new build by itself (same pid)"
            continue
        fi
        v="$(window_version "$pid")"
        if [[ -n "$v" ]] && version_ge "$v" "$FOLLOW_SINCE"; then
            followers+=("$pid")
        else
            others+=("$pid:${v:-unknown}")
        fi
    done
    if (( ${#followers[@]} > 0 )); then
        info "waiting for ${#followers[@]} window(s) to follow the daemon onto the new build…"
        while (( i < 150 )); do
            left=""
            for pid in "${followers[@]}"; do
                if [[ "$(readlink "/proc/$pid/exe" 2>/dev/null || true)" == *" (deleted)" ]]; then
                    left+="$pid "
                fi
            done
            [[ -n "$left" ]] || break
            sleep 0.1
            i=$((i + 1))
        done
        for pid in "${followers[@]}"; do
            if [[ " $left " == *" $pid "* ]]; then
                others+=("$pid:${FOLLOW_SINCE}+")
            elif kill -0 "$pid" 2>/dev/null; then
                ok "window $pid followed the daemon onto the new build by itself (same pid)"
            fi
        done
    fi
    (( ${#others[@]} > 0 )) || return 0
    echo
    bold "Relaunching the windows still on the old build…"
    echo "  The daemon switched to the new build in place, so every shell keeps running."
    echo "  (PLY_NO_RELAUNCH=1 skips this.)"
    for e in "${others[@]}"; do
        pid="${e%%:*}"
        info "window $pid (ply ${e#*:}) can't follow by itself; starting its replacement…"
        relaunch_window "$pid" || failed=1
    done
    if [[ "$failed" == "1" ]]; then
        echo "  Close each window left on the old build and open plyterm again when"
        echo "  convenient: the new window reattaches to the same sessions."
        echo "  (Windows: pid $(old_build_windows | tr '\n' ' ' | sed 's/ $//').)"
    fi
}

# Put a running plyterm on the new build without ending a shell. plyd
# owns every PTY, so restarting it ends every shell; the window (`ply`)
# can restart freely, and the new one reattaches to the same daemon.
#
#   - Nothing running: nothing to do; the next launch uses the new build.
#   - plyd unchanged: relaunch only the window. Every shell keeps running.
#   - plyd changed, and the daemon can hot-swap (`hot_swap_daemon`): it
#     execs the new plyd in place, keeping every shell, and then this
#     goes on as if plyd were unchanged.
#   - plyd changed (now, or at an install whose daemon is still running)
#     and the daemon can't hot-swap: restart nothing. A new window
#     meeting the old daemon over a changed version or protocol would
#     replace the daemon on the spot, ending every shell at a moment
#     nobody chose. Say so, and leave the moment to the user: `restart
#     now` in the palette.
#
# This script is usually run *inside* plyterm, so the shell it is
# running in dies with the old window. The relaunch therefore happens in
# a nohup'd helper that outlives this shell: SIGTERM the window, wait
# for it to go, and `open` the app — via launchd, so the Dock keeps the
# real icon. The helper's `-a` is `ply_pids`'s: the window can be its
# ancestor, and macOS pkill would spare it.
relaunch_running_app() {
    if [[ -n "${PLY_NO_RELAUNCH:-}" ]]; then return; fi
    if [[ "$SCRATCH" == "1" ]]; then
        # The windows on this Mac are the user's whatever HOME says: a
        # scratch install never ends or opens one. Its own daemon (one
        # running $BIN_DIR/plyd) still switches builds, as --upgrade's.
        # On Linux its own windows (running $BIN_DIR/ply) follow too.
        local scratch_swapped=0
        if [[ "$MODE" == "migrate" ]]; then
            [[ "$SWAPPED" == "1" ]] && scratch_swapped=1
        elif [[ -s "$STALE_DAEMONS" && -n "$(installed_daemons)" ]]; then
            hot_swap_daemon && scratch_swapped=1 || true
        fi
        if [[ "$scratch_swapped" == "1" && "$(uname -s)" == "Linux" ]]; then
            linux_follow_windows
        fi
        return
    fi
    local gui=0 daemon=0
    if [[ -n "$(ply_pids)" ]]; then gui=1; fi
    if [[ -n "$(plyd_pids)" ]]; then daemon=1; fi
    if [[ "$gui" == "0" && "$daemon" == "0" ]]; then
        return   # nothing running; the next launch picks up the new binaries
    fi
    local swapped=0 rc=1
    if [[ "$MODE" == "migrate" ]]; then
        # The migrate swapped (or found no daemon) already.
        [[ "$SWAPPED" == "1" ]] && rc=0
    elif [[ -s "$STALE_DAEMONS" && "$daemon" == "1" ]]; then
        hot_swap_daemon && rc=0 || rc=$?
    fi
    if [[ "$rc" == "0" ]]; then
        swapped=1   # from here on, as if plyd were unchanged
    elif [[ "$rc" == "2" ]]; then
        return   # rolled back: the window is already on the build it had
    fi
    if [[ "$swapped" == "1" && "$(uname -s)" == "Linux" ]]; then
        linux_follow_windows
        return
    fi
    if [[ -s "$STALE_DAEMONS" && "$(uname -s)" != "Darwin" ]]; then
        echo
        bold "The daemon changed; the running one was left alone, and so was every shell."
        echo "  Shells keep running on the old build until you restart. When you're ready,"
        echo "  type \`restart now\` in plyterm's palette (Super+;): every shell ends, and"
        echo "  sessions, tabs, layout and scrollback come back. Opening a new plyterm"
        echo "  window replaces the daemon the same way, so open one only when you're ready."
        return
    fi
    if [[ -s "$STALE_DAEMONS" ]]; then
        echo
        bold "The daemon changed; the running one was left alone, and so was every shell."
        echo "  Shells keep running on the old build until you restart. When you're ready,"
        echo "  open plyterm's palette (⌘;) and type \`restart now\`: every shell ends,"
        echo "  and sessions, tabs, layout and scrollback come back."
        echo "  Quitting plyterm and opening it again replaces the daemon too when its"
        echo "  version or protocol changed, ending every shell the same way — so quit"
        echo "  only when you're ready. If the palette doesn't know \`restart\` yet (a window"
        echo "  from before this build): quit plyterm (⌘q), run \`pkill -TERM -x plyd\` from"
        echo "  another terminal, then open Plyterm."
        return
    fi
    if [[ "$PLY_CHANGED" != "1" ]]; then
        echo
        if [[ "$swapped" == "1" ]]; then
            info "the window is unchanged and has reconnected — nothing to relaunch"
        else
            info "the window and the daemon are unchanged — nothing to relaunch"
        fi
        return
    fi
    if [[ "$gui" == "0" ]]; then
        return   # only the daemon is running; the next window is the new one
    fi
    if [[ "$(uname -s)" != "Darwin" ]]; then
        # The daemon is unchanged (a switch went to linux_follow_windows),
        # so no window is behind it: they keep working, and are left as
        # they are.
        echo
        bold "plyterm's open windows are still on the old build."
        echo "  The daemon is unchanged, so every shell keeps running."
        echo "  Close each window and open plyterm again when convenient: the new window"
        echo "  reattaches to the same sessions. (Windows: pid $(ply_pids | tr '\n' ' ' | sed 's/ $//').)"
        return
    fi
    # Windows from 3.14.1 on follow the switched daemon by themselves:
    # relaunching them too would open the window twice.
    if [[ "$swapped" == "1" ]] && version_ge "${PREV_PLY_VERSION:-0}" "$FOLLOW_SINCE"; then
        echo
        bold "The window follows the daemon onto the new build by itself."
        echo "  The daemon switched to the new build in place, so every shell keeps running,"
        echo "  and the window (ply ${PREV_PLY_VERSION}) reopens itself on the new ply, where it was."
        return
    fi
    local app=""
    for cand in "$APP_DIR/Plyterm.app" "/Applications/Plyterm.app" "$HOME/Applications/Plyterm.app"; do
        if [[ -d "$cand" ]]; then app="$cand"; break; fi
    done
    if [[ -z "$app" ]]; then
        warn "plyterm is running but Plyterm.app wasn't found — quit and relaunch it by hand"
        warn "(the daemon is unchanged, so every shell survives that)"
        return
    fi
    echo
    bold "Relaunching the window on the new build…"
    if [[ "$swapped" == "1" ]]; then
        echo "  The daemon switched to the new build in place, so every shell keeps running."
    else
        echo "  The daemon is unchanged, so every shell keeps running."
    fi
    echo "  (PLY_NO_RELAUNCH=1 skips this.)"
    nohup /bin/sh -c '
        sleep 1
        pkill -TERM -a -x ply 2>/dev/null
        for _ in $(seq 1 40); do
            pgrep -a -x ply >/dev/null 2>&1 || break
            sleep 0.25
        done
        exec /usr/bin/open -a "$0"
    ' "$app" >/dev/null 2>&1 &
    disown 2>/dev/null || true
}

# KLUG_PLY_RESTART=1 with --upgrade: klug is about to restart a daemon that
# can't switch in place onto this build (the user typed yes), so nothing
# running is touched here: no swap, no window. First the new plyd reads
# the session state's key (check_new_build_key, as before any swap), and
# klug stops the daemon only after `klug-signal: ply-key-ok`. A build that
# can't read it is not left installed under the running daemon: the
# previous one goes back, and klug restarts nothing.
klug_restart_check() {
    local restored=0
    if check_new_build_key; then
        echo "klug-signal: ply-key-ok"
        exit 0
    fi
    if restore_previous_build; then
        restored=1
        warn "this build was not installed: the previous one is back in $BIN_DIR"
    fi
    echo "klug-signal: ply-key-unreadable restored=$restored"
    exit 1
}

# 3. Upgrade mode stops here — leave config alone (but still refresh
# the Mac .app so its shim points at the new binary). A migrate is an
# upgrade whose daemon swap (forced: the new build must resolve the new
# folder) and checks decide whether the move stays.
if [[ "$MODE" == "upgrade" || "$MODE" == "migrate" ]]; then
    maybe_install_macapp
    maybe_install_desktop_entry
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
    echo
    if [[ "$MODE" == "migrate" ]]; then
        migrate_switch_and_check
        drop_legacy_state
        MIGRATE_DONE=1
        trap - EXIT
        bold "ply migrated: its folder is now $NEW_DIR"
        echo "  $OLD_DIR links there for the shells started before the move. klug"
        echo "  removes the link once none of them is left:"
        echo "    ply daemon shells --before $((MIGRATE_AT + 1))"
    else
        bold "ply upgraded."
    fi
    if [[ "$MODE" == "upgrade" && "${KLUG_PLY_RESTART:-}" == "1" ]]; then
        klug_restart_check
    fi
    relaunch_running_app
    exit 0
fi

# 4. Seed config dir (empty by default — ply falls back to baked-in
# defaults when config.toml is missing, so we just create the dir
# and leave a stub the user can edit).
mkdir -p "$CONFIG_DIR" "$CONFIG_DIR/ai_history"
ok "ensured $CONFIG_DIR exists"

CONFIG_FILE="$CONFIG_DIR/config.toml"
if [[ -f "$CONFIG_FILE" ]]; then
    info "$CONFIG_FILE already exists — leaving it alone"
else
    cat > "$CONFIG_FILE" <<EOF
# ply configuration. Every section is optional — missing fields
# fall back to baked-in defaults. See docs/USER_GUIDE.md for the
# full reference.

[font]
size        = 14.0
line_height = 18.0
# family    = "Iosevka"      # an installed monospace face; skips the fallback scan

[theme]
preset      = "dracula"      # "ply", "one_dark", or any Ghostty theme name
bg_opacity  = 0.92

[window]
decorations = false          # no title bar; true brings it back (Cmd+b toggles)
maximized   = false
# blur      = 20             # macOS blur behind a translucent window
# cols = 100                 # initial grid size when not maximized
# rows = 32

[cursor]
blink_ms = 500

[keys]
preset = "ply"              # "zellij" for Ctrl+p/t/n/h/s/o/g modes
# "cmd+d" = "split down"     # any chord → palette action(s)

[shell]
integration = true           # zsh prompt marks + cwd via a ZDOTDIR shim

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
#
# [ai.providers.copilot]
# kind  = "copilot"          # GitHub Copilot via a logged-in gh CLI
# model = "gpt-4o-mini"
#
# [ai.providers.aalpaca]
# kind = "aalpaca"           # local, policy-gated, Ollama-compatible
# url  = "http://127.0.0.1:11435"
EOF
    ok "wrote default config to $CONFIG_FILE"
fi

# 4b. Build & install Plyterm.app (macOS only — silently no-ops elsewhere),
# or the desktop entry (Linux).
maybe_install_macapp
maybe_install_desktop_entry

# 5. Tell the user what to do next.
echo
bold "ply installed."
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

  - Try it:                 ply        (macOS: open -a Plyterm)
  - Help overlay:           ⌘?  inside ply — the live key bindings
  - Edit your config:       \$EDITOR $CONFIG_FILE
                            (zellij keys: [keys] preset = "zellij")
  - Optional helpers (auto-detected):
      fd · rg               — \`⌘e\` / \`⌘f\` finder backends
      ollama                — local AI sidecar (\`⌘i\` inside ply):
                              brew install ollama && ollama serve
                              ollama pull llama3.2
      chafa · ffmpeg        — non-image previews in TUI file managers
                              like yazi
      delta · gtrash        — copy-mode \`d\` / \`t\` actions

Layout under $CONFIG_DIR:
  config.toml          live config (theme/font reload live; keys on relaunch)
  state.db             sessions, encrypted (key in the login keychain, or the Secret Service
                       on Linux; ply store status)
  shell/               zsh integration shim (written by the daemon)
  run/                 AI sidecar context + keymap files (transient)
  ai_history/          per-session JSONL chat logs (created on use)
  last_session         name of the most-recently-attached session

Full reference: docs/USER_GUIDE.md

Uninstall: rm $BIN_DIR/{ply,plyd,ply-ai}   (and $CONFIG_DIR for a clean slate)
EOF
relaunch_running_app
