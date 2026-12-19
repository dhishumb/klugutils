#!/usr/bin/env bash
# update-e2e-linux.sh: the Linux rehearsal of `./klug update` from tag
# last-migrate (what every machine runs today, already on the new layout)
# to this checkout. scripts/update-e2e.sh hands over to it on Linux. Built
# for megabox (Arch, X11), on the real installers and release builds, in a
# scratch world:
#
#   scripts/update-e2e-linux.sh [--scenario a|b|both] [--log-dir DIR]
#                               [--keep-build] [--no-ermine] [--cache DIR]
#                               [--ort FILE] [--shell PATH]
#
# --scenario  a: a migrated machine (every product installed by the tag's
#             own `klug setup`, with data and daemons) updated to this
#             checkout; b: Issei and Yoink never moved (their old folders
#             real, no data/<t>): update leaves them alone and updates
#             Kludge; both (the default)
# --log-dir   keep every klug and installer log there (default: inside the
#             scratch root, removed at the end)
# --keep-build  keep this checkout's target/, dist/ and bundle/ (iterating)
# --no-ermine leave Ermine out (its CEF build is the heaviest)
# --cache     where the CEF download is kept between runs (CEF_PATH=<it>/cef;
#             default ~/scratch/kw-klug-cache)
# --ort       an offline host (the capped container of scripts/linux-
#             container.sh, network none): the ONNX Runtime archive Kludge's
#             build downloads (`linux-container.sh pack` ships it), unpacked
#             into each scratch HOME's ~/.cache where ort-sys would have put
#             its download (default: none; the build downloads it)
# --shell     the shell plyd runs for its sessions (default /usr/bin/zsh,
#             megabox's; the container image has no zsh: /usr/bin/bash)
# CARGO_BUILD_JOBS in the environment is passed on (default 16; the capped
# container's 6 CPUs and 12 GB want 6).
#
# In the capped container (no host home, display or bus is mounted; the
# cache read-only under /ro):
#   src/scripts/linux-container.sh run --vendor vendor --cache cache \
#       --ro ~/scratch/kw-klug-cache src -- \
#       env E2E_LIVE_PIDS=1 CARGO_BUILD_JOBS=6 bash scripts/update-e2e-linux.sh \
#       --cache /ro/kw-klug-cache --ort /cache/ort.tgz --shell /usr/bin/bash --log-dir /cache/LOGS
# The checkout must be a git work tree with tag last-migrate in it (the
# rehearsal exports the tag, and klug reads HEAD's tree of each product):
# ship a clone's .git, with the tag, alongside the packed tree.
#
# The world:
#   - a scratch root /tmp/kuel.XXXXXX; per scenario its own HOME,
#     XDG_RUNTIME_DIR and KLUG_HOME (~/.klugutils in that HOME), and
#     KLUG_SCRATCH=1; PATH has the scratch ~/.local/bin, cargo and /usr/bin,
#     never the real ~/.local/bin or ~/.cargo/bin;
#   - its own D-Bus session bus (dbus-run-session) with its own
#     gnome-keyring-daemon, unlocked by a test password, which owns
#     org.freedesktop.secrets before anything asks: every product's store
#     key goes there, under a scratch account db-key-<hash>;
#   - Xvfb on the first free display from :80, never :0;
#   - tag last-migrate exported to the scratch root as a git repo of its
#     own; each tree's installers build their own release builds, as on
#     the user's machines.
#
# Scenario A:
#   1. the tag's `./klug setup <products> --no-pull --no-repair
#      --allow-unreleased`, then data: an Issei story, a Kludge collection
#      and its server, an Ermine store holding a session (no Ermine
#      running), a Yoink vault with a login, Tatami's config, keymap, state
#      and profile (no tatamid, as before: it is the X session's window
#      manager), a Ply session with a live shell under a scratch plyd,
#      Pluck history (one item pinned) and its daemon; ~/.ply a symlink to
#      data/ply (megabox's shape);
#   2. this checkout's `./klug update --no-pull --allow-unreleased`
#      (KLUG_RESTART=yes);
#   3. exit 0; every product on this checkout's build; its data read back
#      through its own command, its key in the scratch Secret Service; the
#      Ply shell alive under the same plyd (switched in place); no old
#      folder in the scratch HOME; `klug check` exit 0; a second update
#      changes nothing; `klug migrate` refuses with the pointer and changes
#      nothing.
# Scenario B: Issei, Yoink and Kludge set up the same way, then Issei's and
# Yoink's files moved back to their old folders (no data/<t>); the update
# leaves both alone with the needs-you pointer (nothing installed for
# them, their folders as they were), updates Kludge, exits 0.
#
# At the end: every daemon of the scratch root stopped through its own
# command; no process whose environment names the scratch root is left
# (checked through /proc); the user's live processes (E2E_LIVE_PIDS,
# default: every plyd, kludge, pluck, tatamid, ermine and gnome-keyring-
# daemon of this user not started from /tmp) have the same pid, start time
# and command line; the user's ~/.klugutils, keyrings and installed
# binaries are unchanged (listed before and after). Never a bare ply, never
# sudo, nothing installed into the real home.
set -uo pipefail

WT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
SELF="$WT/scripts/update-e2e-linux.sh"
TAG=last-migrate

ok()   { PASSED=$((PASSED + 1)); printf '  ok   %s\n' "$*"; }
bad()  { FAILED=$((FAILED + 1)); FAILS+=("[$SCEN] $*"); printf '  FAIL %s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }
show() { sed 's/^/       | /'; }
check() { local n="$1"; shift; if "$@" >/dev/null 2>&1; then ok "$n"; else bad "$n"; fi; }
eq() { if [[ "$2" == "$3" ]]; then ok "$1: $2"; else bad "$1: got '$2', want '$3'"; fi; }
wait_until() {   # wait_until <seconds> <command...>
    local secs="$1" i=0
    shift
    until "$@" >/dev/null 2>&1; do
        i=$((i + 1))
        ((i < secs * 10)) || return 1
        sleep 0.1
    done
}
PASSED=0 FAILED=0 FAILS=() SCEN="setup"

# =============================================================================
# Outside: check, record, make the scratch root, run the rest on a bus of
# its own, then check what is left.
# =============================================================================
if [[ -z "${E2E_INNER:-}" ]]; then
    SCENARIO="both" LOG_DIR="" KEEP_BUILD_DIRS=0 NO_ERMINE=0
    REAL_HOME="$(getent passwd "$(id -un)" | cut -d: -f6)"
    CACHE="$REAL_HOME/scratch/kw-klug-cache"
    ORT="" SHELL_BIN=/usr/bin/zsh
    while (($#)); do
        case "$1" in
            --scenario) SCENARIO="${2:-}"; shift ;;
            --log-dir) LOG_DIR="${2:-}"; shift ;;
            --keep-build) KEEP_BUILD_DIRS=1 ;;
            --no-ermine) NO_ERMINE=1 ;;
            --cache) CACHE="${2:-}"; shift ;;
            --ort) ORT="${2:-}"; shift ;;
            --shell) SHELL_BIN="${2:-}"; shift ;;
            -h|--help) awk 'NR > 1 && /^set -uo/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
            *) echo "update-e2e-linux: unknown argument $1 (see --help)" >&2; exit 2 ;;
        esac
        shift
    done
    case "$SCENARIO" in a|b|both) ;; *) echo "update-e2e-linux: --scenario a|b|both" >&2; exit 2 ;; esac
    [[ "$(uname -s)" == Linux ]] || { echo "update-e2e-linux: Linux only" >&2; exit 2; }
    for t in dbus-run-session gnome-keyring-daemon secret-tool Xvfb python3 "$SHELL_BIN" git getent busctl; do
        command -v "$t" >/dev/null || { echo "update-e2e-linux: needs $t" >&2; exit 2; }
    done
    git -C "$WT" rev-parse -q --verify "refs/tags/$TAG" >/dev/null || { echo "update-e2e-linux: no tag $TAG in this checkout's .git" >&2; exit 2; }
    if [[ -n "$ORT" ]]; then
        [[ -f "$ORT" ]] || { echo "update-e2e-linux: no $ORT (--ort)" >&2; exit 2; }
        [[ "$(sha256sum <"$ORT" | cut -d' ' -f1)" == f88a8c1e4b4813a1cfa79af3f35b23addf2f0f36e66c5cd7c88103cb9b30509d ]] \
            || { echo "update-e2e-linux: $ORT is not ONNX Runtime 1.20.0 static x86_64-unknown-linux-gnu (ort-sys 2.0.0-rc.9's dist.txt)" >&2; exit 2; }
    fi
    REAL_CARGO_HOME="${CARGO_HOME:-$REAL_HOME/.cargo}"
    REAL_RUSTUP_HOME="${RUSTUP_HOME:-$REAL_HOME/.rustup}"
    [[ -x "$REAL_CARGO_HOME/bin/cargo" ]] || command -v cargo >/dev/null || { echo "update-e2e-linux: no cargo" >&2; exit 2; }
    mkdir -p "$CACHE/cef" 2>/dev/null || [[ -d "$CACHE/cef" ]] || { echo "update-e2e-linux: no $CACHE/cef (--cache)" >&2; exit 2; }

    echo "update-e2e-linux: scenario $SCENARIO; tag $TAG -> this checkout; cache $CACHE"

    # The user's live processes and real folders, before.
    if [[ -z "${E2E_LIVE_PIDS:-}" ]]; then
        E2E_LIVE_PIDS=""
        for p in /proc/[0-9]*; do
            [[ -O "$p" ]] || continue
            exe="$(readlink "$p/exe" 2>/dev/null)" || continue
            case "$exe" in /tmp/*) continue ;; esac
            case "${exe##*/}" in
                plyd|kludge|kl|pluck|tatamid|ermine|gnome-keyring-daemon) E2E_LIVE_PIDS+="${p#/proc/} " ;;
            esac
        done
    fi
    read -r -a LIVE_PIDS <<<"$E2E_LIVE_PIDS"
    live_now() { local p; for p in ${LIVE_PIDS[@]+"${LIVE_PIDS[@]}"}; do ps -o pid=,lstart=,args= -p "$p" 2>/dev/null || echo "$p (not running)"; done; }
    user_state() {
        local d f
        for d in .klugutils/data .local/share/keyrings .config/dhishumb; do
            [[ -e "$REAL_HOME/$d" ]] && (cd "$REAL_HOME" && find "$d" -maxdepth 1 -printf '%M %p\n' 2>/dev/null | sort -k2) || echo "no ~/$d"
        done
        for f in .local/bin/ply .local/bin/plyd .local/bin/ply-ai .local/bin/kludge .local/bin/.plyd.version .local/bin/ermine .local/bin/issei .local/bin/pluck .local/bin/yoink .local/bin/tatami .local/bin/tatamid .config/systemd/user/pluck.service; do
            if [[ -e "$REAL_HOME/$f" ]]; then echo "$f $(sha256sum <"$REAL_HOME/$f" | cut -c1-16) $(stat -c %Y "$REAL_HOME/$f")"; else echo "$f absent"; fi
        done
    }
    LIVE_BEFORE="$(live_now)"
    USER_BEFORE="$(user_state)"
    printf "the user's live processes:\n"; printf '%s\n' "$LIVE_BEFORE" | show

    T="$(mktemp -d /tmp/kuel.XXXXXX)" || exit 1
    T="$(cd -P "$T" && pwd)"
    case "$T" in /tmp/kuel.*) ;; *) echo "update-e2e-linux: odd scratch root $T" >&2; rm -rf "$T"; exit 2 ;; esac
    LOGS="${LOG_DIR:-$T/logs}"
    mkdir -p "$LOGS" "$T/tools" "$T/home" "$T/run"
    chmod 700 "$T/run"
    LOGS="$(cd -P "$LOGS" && pwd)"
    for t in cargo rustc rustup rustdoc rustfmt cargo-clippy clippy-driver; do
        [[ -x "$REAL_CARGO_HOME/bin/$t" ]] && ln -s "$REAL_CARGO_HOME/bin/$t" "$T/tools/$t"
    done

    # Everything else runs with only these variables, on its own bus.
    env -i \
        HOME="$T/home" USER="$(id -un)" LOGNAME="$(id -un)" LANG="${LANG:-C.UTF-8}" TERM="${TERM:-dumb}" \
        PATH="$T/tools:/usr/local/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" \
        CARGO_HOME="$REAL_CARGO_HOME" RUSTUP_HOME="$REAL_RUSTUP_HOME" CEF_PATH="$CACHE/cef" \
        E2E_INNER=1 E2E_T="$T" E2E_WT="$WT" E2E_LOGS="$LOGS" E2E_SCENARIO="$SCENARIO" \
        E2E_NO_ERMINE="$NO_ERMINE" E2E_REAL_HOME="$REAL_HOME" E2E_CACHE="$CACHE" \
        E2E_ORT="$ORT" E2E_SHELL="$SHELL_BIN" E2E_JOBS="${CARGO_BUILD_JOBS:-16}" \
        dbus-run-session -- bash "$SELF"
    rc=$?
    read -r PASSED FAILED <"$T/result" 2>/dev/null || { PASSED=0 FAILED=1; FAILS+=("[setup] the inner run left no result (rc $rc)"); }
    [[ -f "$T/fails" ]] && mapfile -t -O "${#FAILS[@]}" FAILS <"$T/fails"

    SCEN="end"
    step "end: nothing of the scratch root is left, and the user's world is as it was"
    scratch_procs() {
        local p envs
        for p in /proc/[0-9]*; do
            envs="$({ tr '\0' '\n' <"$p/environ"; } 2>/dev/null)" || continue
            if grep -q "^HOME=$T/" <<<"$envs" || grep -qx "HOME=$T/home" <<<"$envs" || grep -q "^XDG_RUNTIME_DIR=$T/" <<<"$envs"; then
                printf '%s %s\n' "${p#/proc/}" "$({ tr '\0' ' ' <"$p/cmdline"; } 2>/dev/null)"
            fi
        done
    }
    left="$(scratch_procs)"
    if [[ -z "$left" ]]; then
        ok "no process whose environment names $T is left (/proc)"
    else
        printf '%s\n' "$left" | show
        bad "processes of the scratch root were still running; stopping them by pid"
        # shellcheck disable=SC2046
        kill $(awk '{print $1}' <<<"$left") 2>/dev/null
        sleep 1
    fi
    if ((KEEP_BUILD_DIRS == 0)); then
        for p in "$WT"/products/*/ "$WT/tools/klug/"; do
            rm -rf "${p}target" "${p}dist" "${p}bundle"
        done
        ok "removed every product's target/, dist/ and bundle/, and tools/klug/target"
    fi
    LIVE_AFTER="$(live_now)"
    printf '  the live processes before:\n'; printf '%s\n' "$LIVE_BEFORE" | show
    printf '  and after:\n'; printf '%s\n' "$LIVE_AFTER" | show
    if [[ "$LIVE_AFTER" == "$LIVE_BEFORE" ]]; then
        ok "the user's live processes: the same pids, start times and command lines"
    else
        bad "the user's live processes changed"
    fi
    USER_AFTER="$(user_state)"
    if [[ "$USER_AFTER" == "$USER_BEFORE" ]]; then
        ok "the user's ~/.klugutils/data, keyrings and installed binaries: unchanged ($(wc -l <<<"$USER_BEFORE") entries)"
    else
        diff <(printf '%s\n' "$USER_BEFORE") <(printf '%s\n' "$USER_AFTER") | show
        bad "the user's folders or binaries changed"
    fi
    rm -rf "$T"
    [[ -n "$LOG_DIR" ]] && echo "  logs kept in $LOG_DIR"
    printf '\nupdate-e2e-linux: %d passed, %d failed (scenario %s)\n' "$PASSED" "$FAILED" "$SCENARIO"
    for f in ${FAILS[@]+"${FAILS[@]}"}; do printf '  FAILED %s\n' "$f"; done
    ((FAILED == 0 && rc == 0))
    exit $?
fi

# =============================================================================
# Inside: a private session bus, a scratch keyring, Xvfb, the scenarios.
# =============================================================================
T="$E2E_T"
LOGS="$E2E_LOGS"
WT="$E2E_WT"
START=$(date +%s)
STARTED=()   # pids this run started directly (Xvfb, keyring)
OLD="$T/old"
NEW="$WT"
ENDED="klug: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."

pyjson() {   # pyjson <dotted.key> < json: the value ('' when missing; true/false for bools)
    python3 -I -c '
import json, sys
try:
    d = json.loads(sys.stdin.read())
except Exception:
    print(""); sys.exit(0)
for k in sys.argv[1].split("."):
    d = d.get(k) if isinstance(d, dict) else None
print("" if d is None else (json.dumps(d) if isinstance(d, (bool, dict, list)) else d))' "$1"
}

procs_of() {   # processes whose HOME or XDG_RUNTIME_DIR is under $1
    local p envs
    for p in /proc/[0-9]*; do
        envs="$({ tr '\0' '\n' <"$p/environ"; } 2>/dev/null)" || continue
        if grep -q "^HOME=$1/" <<<"$envs" || grep -q "^XDG_RUNTIME_DIR=$1/" <<<"$envs"; then
            printf '%s %s\n' "${p#/proc/}" "$({ tr '\0' ' ' <"$p/cmdline"; } 2>/dev/null | cut -c1-120)"
        fi
    done
}

stop_daemons() {   # the scenario's own daemons, through their own commands
    local b="$HOME/.local/bin"
    [[ -x "$b/pluck" ]] && "$b/pluck" daemon stop >/dev/null 2>&1
    [[ -x "$b/kludge" ]] && "$b/kludge" server stop </dev/null >/dev/null 2>&1
    [[ -x "$b/ply" && -S "$XDG_RUNTIME_DIR/ply/sock" ]] && "$b/ply" daemon stop --force >/dev/null 2>&1
    for _ in $(seq 1 100); do [[ -z "$(procs_of "$R")" ]] && break; sleep 0.1; done
    return 0
}

inner_teardown() {
    local rc=$? p
    set +e
    trap - EXIT INT TERM
    SCEN="teardown"
    if [[ -n "${R:-}" ]]; then stop_daemons; fi
    for p in ${STARTED[@]+"${STARTED[@]}"}; do kill -TERM "$p" 2>/dev/null; done
    sleep 0.5
    printf '%s %s\n' "$PASSED" "$((FAILED + (rc != 0 && FAILED == 0 ? 1 : 0)))" >"$T/result"
    : >"$T/fails"
    ((${#FAILS[@]} == 0)) || printf '%s\n' "${FAILS[@]}" >"$T/fails"
    echo "  (inner run: $(($(date +%s) - START))s)"
    exit "$rc"
}
trap inner_teardown EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

step "the scratch session: D-Bus, Secret Service, display"
case "${DBUS_SESSION_BUS_ADDRESS:-}" in
    *"$T"*|unix:path=/tmp/dbus-*|unix:abstract=*|unix:dir=*|unix:tmpdir=*) ok "a private session bus: $DBUS_SESSION_BUS_ADDRESS" ;;
    *) bad "not a private bus: '${DBUS_SESSION_BUS_ADDRESS:-}'"; exit 1 ;;
esac
[[ "$DBUS_SESSION_BUS_ADDRESS" != "unix:path=/run/user/"* ]] || { bad "the user's bus"; exit 1; }

DN=80
while [[ -e "/tmp/.X$DN-lock" || -e "/tmp/.X11-unix/X$DN" ]]; do DN=$((DN + 1)); done
Xvfb ":$DN" -screen 0 1920x1080x24 -nolisten tcp >"$LOGS/xvfb.log" 2>&1 &
STARTED+=("$!")
if wait_until 10 test -e "/tmp/.X11-unix/X$DN"; then
    export DISPLAY=":$DN"
    ok "Xvfb on $DISPLAY (pid ${STARTED[-1]}; never :0)"
else
    bad "Xvfb :$DN did not start"; exit 1
fi

KR="$T/kr"
mkdir -p "$KR/.local/share" "$T/krrun"
chmod 700 "$T/krrun"
printf 'klug-e2e-test-password' | HOME="$KR" XDG_DATA_HOME="$KR/.local/share" XDG_RUNTIME_DIR="$T/krrun" \
    gnome-keyring-daemon --foreground --unlock --components=secrets >"$LOGS/keyring.log" 2>&1 &
STARTED+=("$!")
KR_PID="${STARTED[-1]}"
secrets_pid() {
    busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
        GetConnectionUnixProcessID s org.freedesktop.secrets 2>/dev/null | awk '{print $2}'
}
export -f secrets_pid
if wait_until 15 bash -c '[[ "$(secrets_pid)" == "$1" ]]' _ "$KR_PID" \
    && printf x | secret-tool store --label=probe klug-e2e probe && secret-tool clear klug-e2e probe; then
    ok "a scratch Secret Service: gnome-keyring-daemon $KR_PID owns org.freedesktop.secrets on the private bus, unlocked by a test password"
else
    show <"$LOGS/keyring.log"; bad "the scratch Secret Service did not come up (owner: $(secrets_pid))"; exit 1
fi

export KLUG_SCRATCH=1 KEEP_BUILD=1 SHELL="$E2E_SHELL" CARGO_BUILD_JOBS="$E2E_JOBS" KLUG_RESTART=yes

step "tag $TAG into $OLD (a git repo of its own, so that its klug reads its trees)"
mkdir -p "$OLD"
if git -C "$WT" archive "$TAG" | tar -x -C "$OLD" \
    && git -C "$OLD" init -q \
    && git -C "$OLD" add -A \
    && git -C "$OLD" -c user.name=update-e2e -c user.email=update-e2e@invalid commit -q -m "$TAG"; then
    ok "tag $TAG ($(git -C "$WT" rev-parse --short "$TAG")) exported"
else
    bad "export of tag $TAG"; exit 1
fi

SEL=(issei kludge yoink tatami ply pluck)
[[ "$E2E_NO_ERMINE" == 1 ]] || SEL=(issei kludge ermine yoink tatami ply pluck)
sel() { [[ " ${SEL[*]} " == *" $1 "* ]]; }

enter_scratch() {   # enter_scratch <a|b>
    R="$T/$1"
    mkdir -p "$R/h" "$R/r" "$R/tmp" "$R/orig"
    export HOME="$R/h"
    case "$HOME" in "$T"/*) ;; *) echo "HOME $HOME is not scratch" >&2; exit 2 ;; esac
    [[ "$HOME" != "$E2E_REAL_HOME" && "$HOME" != "$E2E_REAL_HOME/"* ]] || { echo "refusing: the real home" >&2; exit 2; }
    export XDG_RUNTIME_DIR="$R/r" KLUG_HOME="$HOME/.klugutils" CARGO_INSTALL_ROOT="$HOME/.cargo" TMPDIR="$R/tmp"
    export PATH="$HOME/.local/bin:$T/tools:/usr/local/bin:/usr/bin:/bin"
    chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
    mkdir -p "$HOME/.local/bin" "$HOME/.cargo/bin"
    : >"$HOME/.zshrc"
    if [[ -n "$E2E_ORT" ]]; then   # where ort-sys would have downloaded it (offline host)
        local od="$HOME/.cache/ort.pyke.io/dfbin/x86_64-unknown-linux-gnu/F88A8C1E4B4813A1CFA79AF3F35B23ADDF2F0F36E66C5CD7C88103CB9B30509D"
        mkdir -p "$od" && tar -C "$od" -xzf "$E2E_ORT" && [[ -d "$od/onnxruntime" ]] || { echo "no ONNX Runtime from $E2E_ORT" >&2; exit 2; }
    fi
    B="$HOME/.local/bin"
    NEWD="$KLUG_HOME/data"
    SL="$LOGS/$1"
    mkdir -p "$SL"
}

klug() {   # klug <tree> <log> <args...>: that tree's ./klug, the scratch environment
    local tree="$1" log="$2"
    shift 2
    (cd "$tree" && ./klug "$@") </dev/null >"$log" 2>&1
}
has_line() { [[ -f "$1" ]] && grep -qx "$2" "$1"; }
ppid_of() { ps -o ppid= -p "$1" 2>/dev/null | tr -d ' '; }
exe_of() { local e; e="$(readlink "/proc/$1/exe" 2>/dev/null)"; printf '%s\n' "${e% (deleted)}"; }
# Ermine files its key under the attribute `account` (store.rs), the others under `username`.
key_of() { local v; v="$(secret-tool lookup service "dev.dhishumb.$1" username "$2" 2>/dev/null)"; [[ -n "$v" ]] || v="$(secret-tool lookup service "dev.dhishumb.$1" account "$2" 2>/dev/null)"; printf '%s' "$v"; }
pid_of_exe() {   # pid_of_exe <path> [first arg]: this scenario's process running it
    local p
    for p in /proc/[0-9]*; do
        [[ "$(exe_of "${p#/proc/}")" == "$1" ]] || continue
        if [[ -n "${2:-}" ]]; then
            [[ "$({ tr '\0' '\n' <"$p/cmdline"; } 2>/dev/null | sed -n 2p)" == "$2" ]] || continue
        fi
        echo "${p#/proc/}"; return 0
    done
    return 1
}
pluck_up() { pid_of_exe "$B/pluck" daemon >/dev/null; }

bins_of() {
    case "$1" in
        issei) echo "$B/issei" ;;
        kludge) echo "$B/kludge" ;;
        ermine) echo "$B/ermine $B/ermine-cli" ;;
        yoink) echo "$B/yoink" ;;
        tatami) echo "$B/tatami $B/tatamid" ;;
        ply) echo "$B/ply $B/plyd $B/ply-ai" ;;
        pluck) echo "$B/pluck" ;;
    esac
}
bin_sig() {
    local f
    for f in $(bins_of "$1"); do
        printf '%s %s\n' "$f" "$(sha256sum <"$(readlink -f "$f")" 2>/dev/null | cut -c1-16)"
    done
}

with_password() {   # with_password <command...>: answers every password prompt (Yoink's init) through a pty
    TEST_PW="klug-test-password-1" python3 -I -c '
import os, pty, re, sys
pw = os.environ["TEST_PW"].encode() + b"\n"
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
buf = b""
while True:
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        break
    if not chunk:
        break
    sys.stdout.buffer.write(chunk); sys.stdout.flush()
    buf += chunk
    if re.search(rb"[Pp]assword[^:\r\n]*: $", buf):
        os.write(fd, pw); buf = b""
_, status = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(status))' "$@"
}

PLYD_PID="" SHELL_PID=""
STORY_TITLE="Update the products from last-migrate"
TATAMI_STATE='{"version":1,"saved_at":"2026-11-20T10:00:00Z","model":"tatami","monitors":[]}'
OLD_FOLDERS=(.kludge .config/issei .pluck .ermine .yoink .tatami .config/tatami .local/state/tatami)

before_state() {   # before_state <products...>
    local ps=("$@") p out t0=$SECONDS rc
    step "$SCEN: the tag's ./klug setup ${ps[*]} --no-pull --no-repair --allow-unreleased (its installers build their release builds)"
    klug "$OLD" "$SL/setup-old.log" setup "${ps[@]}" --no-pull --no-repair --allow-unreleased
    rc=$?
    grep -E '^==>|^  ok:|failed|^klug setup|stopped|created' "$SL/setup-old.log" | show
    eq "$SCEN: the tag's klug setup exit" "$rc" 0
    echo "       ($((SECONDS - t0))s)"
    for p in "${ps[@]}"; do
        check "$SCEN: $p installed by the tag's installer into data/$p" bash -c "[[ -d '$NEWD/$p' && -x '$(bins_of "$p" | cut -d' ' -f1)' ]]"
    done
    if [[ " ${ps[*]} " == *" issei "* ]]; then
        printf '%s\n\nIt should open from data/issei.\n' "$STORY_TITLE" >"$R/story.txt"
        if "$B/issei" story add UPD-1 --from-file "$R/story.txt" >"$SL/issei-story.log" 2>&1; then ok "issei: story UPD-1 in data/issei"; else tail -10 "$SL/issei-story.log" | show; bad "issei: story add"; fi
    fi
    if [[ " ${ps[*]} " == *" kludge "* ]]; then
        if "$B/kludge" http import --curl "curl -X POST https://example.invalid/api/v1/items -d '{\"a\":1}'" \
            --collection upd </dev/null >"$SL/kludge-import.log" 2>&1 \
            && "$B/kludge" server start </dev/null >>"$SL/kludge-import.log" 2>&1 \
            && wait_until 15 test -S "$XDG_RUNTIME_DIR/kludge/server.sock"; then
            ok "kludge: collection upd; a server on the scratch socket"
        else tail -20 "$SL/kludge-import.log" | show; bad "kludge: collection or server"; fi
    fi
    if [[ " ${ps[*]} " == *" ermine "* ]]; then
        local e="$NEWD/ermine"
        mkdir -p "$e/sessions"
        printf '# update-e2e marker\n[tabs]\nshow = "always"\n' >>"$e/config.toml"
        printf 'current = 0\n\n[[tabs]]\nurl = "https://example.com/kept"\ntitle = "kept"\n' >"$e/sessions/keep.toml"
        if "$B/ermine" store unlock >"$SL/ermine-unlock.log" 2>&1 && [[ -s "$e/store.db" ]]; then
            ok "ermine: a store holding session keep in data/ermine (no Ermine running)"
        else tail -10 "$SL/ermine-unlock.log" | show; bad "ermine: store unlock"; fi
    fi
    if [[ " ${ps[*]} " == *" yoink "* ]]; then
        printf 'name,url,username,password,note\ngithub,https://github.com,pat,s3cret-test,\n' >"$R/logins.csv"
        if with_password "$B/yoink" init >"$SL/yoink-init.log" 2>&1 \
            && "$B/yoink" import "$R/logins.csv" </dev/null >>"$SL/yoink-init.log" 2>&1 \
            && [[ -f "$NEWD/yoink/vault.db" ]]; then
            ok "yoink: a vault with an imported login in data/yoink"
        else tail -20 "$SL/yoink-init.log" | show; bad "yoink: init or import"; fi
        rm -f "$R/logins.csv"
    fi
    if [[ " ${ps[*]} " == *" tatami "* ]]; then
        local c="$NEWD/tatami/config" s="$NEWD/tatami/state"
        mkdir -p "$c/keymaps" "$s/profiles" "$s/desks" "$s/log"
        [[ -s "$c/config.toml" ]] || "$B/tatami" config-template >"$c/config.toml"
        printf '\n[keys]\npreset = "mine"\n' >>"$c/config.toml"
        printf 'extends = "tatami"\n[binds]\n"alt+z" = "fullscreen"\n' >"$c/keymaps/mine.toml"
        printf '%s\n' "$TATAMI_STATE" >"$s/state.json"
        printf '%s\n' "$TATAMI_STATE" >"$s/profiles/work.json"
        chmod -R go-rwx "$NEWD/tatami"
        cp "$s/state.json" "$R/orig/tatami-state.json"
        cp "$s/profiles/work.json" "$R/orig/tatami-work.json"
        ok "tatami: config.toml with keymap mine, state.json, profile work in data/tatami (no tatamid: the X session's window manager)"
    fi
    if [[ " ${ps[*]} " == *" ply "* ]]; then
        [[ -S "$XDG_RUNTIME_DIR/ply/sock" ]] || { nohup "$B/plyd" >"$R/plyd.log" 2>&1 & }
        if wait_until 10 test -S "$XDG_RUNTIME_DIR/ply/sock"; then
            "$B/ply" run upd --new --no-window --split right -- /bin/sleep 1 >/dev/null 2>&1
            sleep 1.5
            PLYD_PID="$(pid_of_exe "$B/plyd")"
            "$B/ply" send upd "printf 'PLY%s\\n' ONE > $R/o1" >/dev/null 2>&1
            if wait_until 15 has_line "$R/o1" PLYONE; then
                SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
                ok "ply: plyd $PLYD_PID serves shell $SHELL_PID in session upd from data/ply"
            else
                bad "ply: the shell in session upd did not answer"
            fi
        else
            tail -20 "$R/plyd.log" | show; bad "ply: the scratch plyd did not start"
        fi
        ln -s "$NEWD/ply" "$HOME/.ply"
        check "ply: ~/.ply -> data/ply (megabox's shape)" test -L "$HOME/.ply"
    fi
    if [[ " ${ps[*]} " == *" pluck "* ]]; then
        pluck_up || "$B/pluck" daemon start >"$SL/pluck-start.log" 2>&1
        wait_until 15 pluck_up
        printf 'update-item-one' | "$B/pluck" copy >/dev/null 2>&1
        printf 'update-item-two' | "$B/pluck" copy >/dev/null 2>&1
        printf 'update-item-three' | "$B/pluck" copy >/dev/null 2>&1
        "$B/pluck" pin 2 >/dev/null 2>&1
        out="$("$B/pluck" ls 2>&1)"
        if grep -q update-item-two <<<"$out"; then ok "pluck: 3 items (1 pinned) in data/pluck"; else printf '%s\n' "$out" | head -5 | show; bad "pluck: history"; fi
    fi
    for p in "${ps[@]}"; do bin_sig "$p" >"$R/orig/$p.bins"; done
}

account_of_store() {   # the Secret Service account a product's own status names
    case "$1" in
        issei) pyjson account <<<"$("$B/issei" store where --json 2>&1)" ;;
        kludge) "$B/kludge" db list </dev/null 2>&1 | sed -n 's/^store: encrypted (.*key: Secret Service dev.dhishumb.kludge\/\(db-key-[0-9a-f]*\)).*/\1/p' | head -1 ;;
        ermine) pyjson account <<<"$("$B/ermine" store status --json 2>&1)" ;;
        yoink) pyjson account <<<"$("$B/yoink" store status --json </dev/null 2>&1)" ;;
        ply) pyjson account <<<"$("$B/ply" store status --json 2>&1)" ;;
        pluck) pyjson store.account <<<"$("$B/pluck" doctor --json 2>&1)" ;;
    esac
}

reads_back() {   # reads_back <product>: its data through its own commands, from data/<t>
    local p="$1" d="$NEWD/$1" out acct
    case "$p" in
        issei)
            eq "issei: store where root" "$(pyjson root <<<"$("$B/issei" store where --json 2>&1)")" "$d"
            if "$B/issei" story show UPD-1 2>&1 | grep -q "$STORY_TITLE"; then ok "issei: story show UPD-1"; else bad "issei: story UPD-1 unreadable"; fi ;;
        kludge)
            eq "kludge: the server's store folder" "$(dirname "$(pyjson store.path <<<"$("$B/kludge" server status --json </dev/null 2>&1)")")" "$d"
            if "$B/kludge" http ls --json </dev/null 2>&1 | grep -q '"collection": "upd"'; then ok "kludge: http ls --json lists collection upd"; else bad "kludge: collection upd unreadable"; fi ;;
        ermine)
            out="$("$B/ermine" store status --json 2>&1)"
            eq "ermine: store status store" "$(pyjson store <<<"$out")" "$d/store.db"
            eq "ermine: store status sessions" "$(pyjson sessions <<<"$out")" 1
            check "ermine: config.toml kept" grep -q 'update-e2e marker' "$d/config.toml" ;;
        yoink)
            eq "yoink: yoink path" "$("$B/yoink" path </dev/null 2>/dev/null | head -1)" "$d/vault.db"
            if "$B/yoink" ls --json </dev/null 2>&1 | grep -q '"title":"github"'; then ok "yoink: ls --json lists the login"; else bad "yoink: the vault did not open or list"; fi ;;
        tatami)
            out="$("$B/tatami" paths 2>&1)"
            eq "tatami paths: config" "$(sed -n 's/^config  *//p' <<<"$out")" "$d/config/config.toml"
            eq "tatami paths: state" "$(sed -n 's/^state  *//p' <<<"$out")" "$d/state"
            [[ "$("$B/tatami" keymap mine 2>/dev/null | grep -c 'alt+z')" -ge 1 ]] && ok "tatami: keymap mine loads (alt+z)" || bad "tatami: keymap mine not found"
            check "tatami: state.json unchanged" cmp -s "$R/orig/tatami-state.json" "$d/state/state.json"
            check "tatami: profile work unchanged" cmp -s "$R/orig/tatami-work.json" "$d/state/profiles/work.json" ;;
        ply)
            out="$("$B/ply" store status --json 2>&1)"
            eq "ply: store status state" "$(pyjson state <<<"$out")" open
            eq "ply: the store's folder" "$(dirname "$(pyjson db <<<"$out")")" "$d"
            if "$B/ply" ls --json 2>&1 | grep -q '"name":"upd"'; then ok "ply: ply ls --json lists session upd"; else bad "ply: session upd missing"; fi ;;
        pluck)
            out="$("$B/pluck" doctor --json 2>&1)"
            eq "pluck: doctor data_dir" "$(pyjson data_dir <<<"$out")" "$d"
            eq "pluck: the daemon's store is open" "$(pyjson daemon.store_open <<<"$out")" true
            eq "pluck: pinned items" "$(pyjson daemon.pinned <<<"$out")" 1
            out="$("$B/pluck" ls 2>&1)"
            if grep -q update-item-one <<<"$out" && grep -q update-item-three <<<"$out"; then ok "pluck: pluck ls lists the items"; else bad "pluck: history missing"; fi ;;
    esac
    if [[ "$p" != tatami ]]; then
        acct="$(account_of_store "$p")"
        if [[ "$acct" == db-key-* && -n "$(key_of "$p" "$acct")" ]]; then ok "$p: its key is in the scratch Secret Service ($acct)"; else bad "$p: no key in the Secret Service for '$acct'"; fi
    fi
}

on_new_build() {
    if diff <(bin_sig "$1") "$R/orig/$1.bins" >/dev/null; then bad "$1: still the tag's binaries"; else ok "$1: on this checkout's build"; fi
}

ply_alive() {   # ply_alive <marker>: the shell from before answers, under the same plyd
    kill -0 "$PLYD_PID" 2>/dev/null && ok "ply: plyd $PLYD_PID is the same process" || bad "ply: plyd $PLYD_PID is gone"
    eq "ply: plyd's executable" "$(exe_of "$PLYD_PID")" "$B/plyd"
    [[ "$(ppid_of "$SHELL_PID")" == "$PLYD_PID" ]] && ok "ply: shell $SHELL_PID is alive under it" || bad "ply: shell $SHELL_PID did not survive"
    rm -f "$R/o-$1"
    "$B/ply" send upd "printf 'PLY%s\\n' $1 > $R/o-$1" >/dev/null 2>&1
    if wait_until 15 has_line "$R/o-$1" "PLY$1"; then ok "ply: shell $SHELL_PID ran a command typed by the installed ply (PLY$1)"; else bad "ply: shell $SHELL_PID did not run a command"; fi
}

no_old_folders() {
    local d
    for d in "${OLD_FOLDERS[@]}"; do check "no ~/$d" test ! -e "$HOME/$d"; done
    [[ -L "$HOME/.ply" && "$(readlink "$HOME/.ply")" == "$NEWD/ply" ]] && ok "ply: ~/.ply is still the symlink to data/ply" || bad "ply: ~/.ply is not the symlink to data/ply"
}

home_state() {
    (cd "$HOME" && find . -path ./.klugutils/data -prune -o -path ./.klugutils/logs -prune -o -path ./.cache -prune -o -print | LC_ALL=C sort)
    local p
    for p in "${SEL[@]}"; do bin_sig "$p"; done
    stat -c '%Y %s' "$KLUG_HOME/registry.db" 2>/dev/null
}

end_scenario() {
    step "$SCEN: stop its daemons"
    stop_daemons
    local left
    left="$(procs_of "$R")"
    if [[ -z "$left" ]]; then ok "no process of $R is left"; else printf '%s\n' "$left" | show; bad "processes of $R still run"; fi
}

# --- scenario A ------------------------------------------------------------------------
if [[ "$E2E_SCENARIO" != b ]]; then
    SCEN="A"
    enter_scratch a
    before_state "${SEL[@]}"

    step "A: this checkout's ./klug update --no-pull --allow-unreleased (KLUG_RESTART=yes)"
    t0=$SECONDS
    klug "$NEW" "$SL/update.log" update --no-pull --allow-unreleased
    rc=$?
    grep -E '^==>|^  ok:|waiting|failed|^klug update|stopped|needs you|repaired|left alone|same pid' "$SL/update.log" | show
    eq "A: klug update exit" "$rc" 0
    echo "       ($((SECONDS - t0))s)"
    check "A: klug update: done" grep -q '^klug update: done' "$SL/update.log"
    check "A: no product left alone" bash -c "! grep -q 'left alone' '$SL/update.log'"

    step "A: every product on this checkout's build, its data read back from data/<t>"
    (cd "$NEW" && ./klug status --json) </dev/null >"$SL/status.json" 2>/dev/null
    for p in "${SEL[@]}"; do
        on_new_build "$p"
        eq "$p: klug status" "$(python3 -I -c 'import json, sys
print(next((r["state"] + " " + str(r["changed"]).lower() for r in json.load(open(sys.argv[1])) if r["tenant"] == sys.argv[2]), ""))' "$SL/status.json" "$p" 2>/dev/null)" "ok false"
        reads_back "$p"
    done
    ply_alive AFTER

    # Earwig is macOS only (klug.toml platforms): on Linux it is "not here",
    # never selected, and nothing of it is installed.
    step "A: earwig is not for Linux: not here, not selected, not installed"
    eq "earwig: klug status (state selected installed)" "$(python3 -I -c 'import json, sys
print(next((r["state"] + " " + str(r["selected"]).lower() + " " + str(r["installed"]) for r in json.load(open(sys.argv[1])) if r["tenant"] == "earwig"), ""))' "$SL/status.json" 2>/dev/null)" "not here false None"
    check "A: no earwig binary" test ! -e "$HOME/.local/bin/earwig"

    step "A: no old folder anywhere in the scratch HOME"
    no_old_folders

    step "A: ./klug check"
    klug "$NEW" "$SL/check.log" check
    rc=$?
    show <"$SL/check.log"
    eq "A: klug check exit" "$rc" 0

    step "A: a second ./klug update changes nothing"
    sigs="$(for p in "${SEL[@]}"; do bin_sig "$p"; done)"
    klug "$NEW" "$SL/update2.log" update --no-pull --allow-unreleased
    rc=$?
    eq "A: the second klug update exit" "$rc" 0
    check "A: it says nothing to do" grep -q 'klug update: nothing to do' "$SL/update2.log"
    eq "A: the binaries" "$(for p in "${SEL[@]}"; do bin_sig "$p"; done)" "$sigs"
    ply_alive AGAIN

    step "A: ./klug migrate refuses and changes nothing"
    before="$(home_state)"
    out="$(cd "$NEW" && ./klug migrate </dev/null 2>&1)"
    rc=$?
    eq "A: klug migrate exit" "$rc" 1
    eq "A: klug migrate says" "$out" "$ENDED"
    if [[ "$(home_state)" == "$before" ]]; then ok "A: the scratch HOME (outside data/) and every binary unchanged"; else diff <(printf '%s\n' "$before") <(home_state) | show; bad "A: klug migrate changed something"; fi
    end_scenario
fi

# --- scenario B ------------------------------------------------------------------------
if [[ "$E2E_SCENARIO" != a ]]; then
    SCEN="B"
    enter_scratch b
    SEL=(issei kludge yoink)
    before_state issei yoink kludge
    stop_daemons
    step "B: issei and yoink never moved: their files back in their old folders, no data/<t>"
    for p in issei yoink; do
        case "$p" in issei) old="$HOME/.config/issei" ;; yoink) old="$HOME/.yoink" ;; esac
        mkdir -p "$(dirname "$old")"
        if mv "$NEWD/$p" "$old"; then ok "$p: data/$p is now ${old#"$HOME"/}"; else bad "$p: could not move data/$p back"; fi
        (cd "$old" && find . | LC_ALL=C sort) >"$R/orig/$p.tree"
    done

    step "B: this checkout's ./klug update --no-pull --allow-unreleased"
    klug "$NEW" "$SL/update.log" update --no-pull --allow-unreleased
    rc=$?
    grep -E '^==>|^  ok:|failed|^klug update|left alone|needs you|not run' "$SL/update.log" | show
    eq "B: klug update exit" "$rc" 0
    for p in issei yoink; do
        check "B: $p: left alone with the pointer" grep -qF "needs you: $p: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main." "$SL/update.log"
        check "B: $p: not run" grep -qE "^  $p +not run: its files are still in " "$SL/update.log"
        if diff <(bin_sig "$p") "$R/orig/$p.bins" >/dev/null; then ok "B: $p: nothing installed (the tag's binaries)"; else bad "B: $p: its binaries changed"; fi
        check "B: $p: no data/$p" test ! -e "$NEWD/$p"
        case "$p" in issei) old="$HOME/.config/issei" ;; yoink) old="$HOME/.yoink" ;; esac
        eq "B: $p: ${old#"$HOME"/} as it was" "$(cd "$old" && find . | LC_ALL=C sort | sha256sum | cut -c1-12)" "$(sha256sum <"$R/orig/$p.tree" | cut -c1-12)"
    done
    on_new_build kludge
    reads_back kludge
    klug "$NEW" "$SL/check.log" check
    rc=$?
    eq "B: klug check exit (the old folders named)" "$rc" 1
    for p in issei yoink; do
        check "B: klug check: $p's fix is the pointer" grep -qF "fix: $p: moving files from the old folder ended with klugutils tag last-migrate." "$SL/check.log"
    done
    end_scenario
fi
