#!/usr/bin/env bash
# migrate-e2e-linux.sh: the Linux rehearsal of `klug migrate` (docs/plans/
# linux-wave-1.md, Design 9). scripts/migrate-e2e.sh hands over to it on
# Linux. Built for megabox (Arch, X11): it starts from what megabox runs and
# ends where `klug migrate` and `klug install` leave it, on the real
# installers and release builds, in a scratch world:
#
#   scripts/migrate-e2e-linux.sh [--scenario a|b|both] [--log-dir DIR]
#                                [--keep-build] [--no-ermine]
#                                [--old-ply DIR] [--old-kludge BIN] [--cache DIR]
#                                [--ort FILE] [--shell PATH]
#
# --scenario  a: megabox's state, migrated and updated to this checkout;
#             b: Ply's daemon can't switch builds in place (its version
#             file says 1.9.0): Ply waits (exit 75), Kludge still moves,
#             then plyd is restarted and a second migrate moves Ply;
#             both (the default)
# --log-dir   keep every klug and installer log there (default: inside the
#             scratch root, removed at the end)
# --keep-build  keep each product's target/, dist/ and bundle/ (iterating)
# --no-ermine leave Ermine out (its CEF build is the heaviest)
# --old-ply   release builds of Ply 2.1.0 (commit 9d236b4d): ply, plyd,
#             ply-ai (default ~/scratch/kw-ply/ply-2.1.0/target/release)
# --old-kludge  a release build of Kludge 5.5.0 (commit 4871102b)
#             (default ~/scratch/kw-kludge/target550/release/kludge)
# --cache     where the Yoink 1.2.0 build (made from tag yoink-v1.2.0 when
#             missing) and the CEF download are kept between runs
#             (default ~/scratch/kw-klug-cache)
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
# In the capped container (no host home, display or bus is mounted; old
# builds and the cache read-only under /ro):
#   src/scripts/linux-container.sh run --vendor vendor --cache cache \
#       --ro ~/scratch/kw-ply --ro ~/scratch/kw-kludge --ro ~/scratch/kw-klug-cache src -- \
#       env E2E_LIVE_PIDS=1 CARGO_BUILD_JOBS=6 bash scripts/migrate-e2e-linux.sh \
#       --old-ply /ro/kw-ply/ply-2.1.0/target/release \
#       --old-kludge /ro/kw-kludge/target550/release/kludge \
#       --cache /ro/kw-klug-cache --ort /cache/ort.tgz --shell /usr/bin/bash --log-dir /cache/LOGS
# The checkout must be a git work tree (klug reads HEAD's tree of each
# product): ship a shallow clone's .git with the packed tree.
#
# The world:
#   - a scratch root /tmp/kmel.XXXXXX; per scenario its own HOME,
#     XDG_RUNTIME_DIR and KLUG_HOME (~/.klugutils in that HOME), and
#     KLUG_SCRATCH=1; PATH has the scratch ~/.local/bin, cargo and /usr/bin,
#     never the real ~/.local/bin or ~/.cargo/bin;
#   - its own D-Bus session bus (dbus-run-session) with its own
#     gnome-keyring-daemon, unlocked by a test password, which owns
#     org.freedesktop.secrets before anything asks: the store keys of
#     Kludge, Issei, Yoink and Pluck (release builds) go there, each under
#     a scratch account db-key-<hash>;
#   - Ply and Ermine move from debug builds on test keys (PLY_BIN,
#     ERMINE_BUNDLE + ERMINE_TEST_KEY), as in the macOS rehearsal: their
#     --migrate refuses to move a scratch store whose key is under a hashed
#     account (the move changes the hash). The real ~/.ply and ~/.ermine
#     are under db-key, which moves;
#   - Xvfb on the first free display from :80, never :0.
#
# Scenario A, megabox as it is (2026-11-24):
#   1. Ply 2.1.0 (its binaries and .plyd.version, as its installer left
#      them), its plyd holding a zsh for a 2.1.0 window on Xvfb; Kludge
#      5.5.0 with a plaintext store it made (two requests, a server started
#      and stopped) and install.json; Ermine 3.5.0 installed by its own
#      installer over an old ~/.ermine/cache; Yoink 1.2.0 in ~/.cargo/bin
#      with an empty data/yoink; once klug.toml has Tatami on Linux, Tatami
#      1.3.6 copied from --old-tatami (default ~/.local/bin; never run)
#      with a ~/.config/tatami, else Tatami is a fresh install; `klug
#      adopt` records Ermine (as klug's run 1 did); no Issei, no Pluck;
#   2. `klug plan migrate` (the session line, the Secret Service, plyd
#      running), then `klug migrate --allow-untagged`;
#   3. `klug install issei pluck` (fresh, into data/<t>; Pluck only once
#      klug.toml has it on Linux), `klug update` (nothing left), `klug
#      status`;
#   4. each product read back from data/<t>, its key in the scratch Secret
#      Service; Ply's plyd the same process on the new build with its
#      shell alive; `klug verify`;
#   5. the old shell exits and `klug update` removes the ~/.ply symlink;
#   6. `klug cleanup --dry-run`, `klug cleanup --all`, `klug verify`, then
#      the daemons stopped.
# Scenario B: Ply waits, Kludge moves, the run exits 0 and cleanup waits;
# plyd restarted (kill -TERM, as Ply's message says) on the installed
# build, with a new shell; `klug migrate` again switches it in place, moves
# Ply and cleans up.
#
# At the end: every daemon of the scratch root stopped through its own
# command; no process whose environment names the scratch root is left
# (checked through /proc); the user's live processes (E2E_LIVE_PIDS,
# default megabox's plyd 3774 and gnome-keyring 2099436) have the same pid,
# start time and command line; the user's ~/.kludge, ~/.ermine,
# ~/.klugutils, keyrings and installed binaries are unchanged (listed
# before and after). Never a bare ply, never sudo, nothing installed into
# the real home.
set -uo pipefail

WT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
SELF="$WT/scripts/migrate-e2e-linux.sh"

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
    OLD_PLY="$REAL_HOME/scratch/kw-ply/ply-2.1.0/target/release"
    OLD_KLUDGE="$REAL_HOME/scratch/kw-kludge/target550/release/kludge"
    CACHE="$REAL_HOME/scratch/kw-klug-cache"
    OLD_TATAMI="$REAL_HOME/.local/bin"
    ORT="" SHELL_BIN=/usr/bin/zsh
    while (($#)); do
        case "$1" in
            --scenario) SCENARIO="${2:-}"; shift ;;
            --log-dir) LOG_DIR="${2:-}"; shift ;;
            --keep-build) KEEP_BUILD_DIRS=1 ;;
            --no-ermine) NO_ERMINE=1 ;;
            --old-ply) OLD_PLY="${2:-}"; shift ;;
            --old-kludge) OLD_KLUDGE="${2:-}"; shift ;;
            --cache) CACHE="${2:-}"; shift ;;
            --old-tatami) OLD_TATAMI="${2:-}"; shift ;;
            --ort) ORT="${2:-}"; shift ;;
            --shell) SHELL_BIN="${2:-}"; shift ;;
            -h|--help) awk 'NR > 1 && /^set -uo/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
            *) echo "migrate-e2e-linux: unknown argument $1 (see --help)" >&2; exit 2 ;;
        esac
        shift
    done
    case "$SCENARIO" in a|b|both) ;; *) echo "migrate-e2e-linux: --scenario a|b|both" >&2; exit 2 ;; esac
    [[ "$(uname -s)" == Linux ]] || { echo "migrate-e2e-linux: Linux only" >&2; exit 2; }
    for t in dbus-run-session gnome-keyring-daemon secret-tool Xvfb python3 "$SHELL_BIN" git getent; do
        command -v "$t" >/dev/null || { echo "migrate-e2e-linux: needs $t" >&2; exit 2; }
    done
    if [[ -n "$ORT" ]]; then
        [[ -f "$ORT" ]] || { echo "migrate-e2e-linux: no $ORT (--ort)" >&2; exit 2; }
        [[ "$(sha256sum <"$ORT" | cut -d' ' -f1)" == f88a8c1e4b4813a1cfa79af3f35b23addf2f0f36e66c5cd7c88103cb9b30509d ]] \
            || { echo "migrate-e2e-linux: $ORT is not ONNX Runtime 1.20.0 static x86_64-unknown-linux-gnu (ort-sys 2.0.0-rc.9's dist.txt)" >&2; exit 2; }
    fi
    REAL_CARGO_HOME="${CARGO_HOME:-$REAL_HOME/.cargo}"
    REAL_RUSTUP_HOME="${RUSTUP_HOME:-$REAL_HOME/.rustup}"
    # cargo from ~/.cargo/bin (rustup's installer) or /usr/bin (Arch's rustup).
    [[ -x "$REAL_CARGO_HOME/bin/cargo" ]] || command -v cargo >/dev/null || { echo "migrate-e2e-linux: no cargo" >&2; exit 2; }
    for b in ply plyd ply-ai; do
        [[ -x "$OLD_PLY/$b" ]] || { echo "migrate-e2e-linux: no $OLD_PLY/$b (--old-ply)" >&2; exit 2; }
    done
    [[ "$("$OLD_PLY/plyd" --version | head -1)" == "plyd 2.1.0" ]] || { echo "migrate-e2e-linux: $OLD_PLY/plyd is not 2.1.0" >&2; exit 2; }
    [[ -x "$OLD_KLUDGE" && "$("$OLD_KLUDGE" --version 2>&1)" == *" 5.5.0"* ]] || { echo "migrate-e2e-linux: $OLD_KLUDGE is not Kludge 5.5.0 (--old-kludge)" >&2; exit 2; }

    echo "migrate-e2e-linux: scenario $SCENARIO; old Ply $OLD_PLY, old Kludge $OLD_KLUDGE; cache $CACHE"

    # Yoink 1.2.0, built once from its tag.
    OLD_YOINK="$CACHE/yoink-1.2.0/yoink"
    if [[ ! -x "$OLD_YOINK" ]]; then
        step "build Yoink 1.2.0 from tag yoink-v1.2.0 (once, into $CACHE)"
        src="$CACHE/yoink-src"
        rm -rf "$src" && mkdir -p "$src" "$CACHE/yoink-1.2.0"
        if git -C "$WT" archive yoink-v1.2.0 products/yoink shared | tar -x -C "$src" \
            && (cd "$src/products/yoink" && PATH="$REAL_CARGO_HOME/bin:$PATH" cargo build --release --locked -p yoink-desktop) >"$CACHE/yoink-build.log" 2>&1 \
            && cp "$src/products/yoink/target/release/yoink" "$OLD_YOINK"; then
            echo "  ok   yoink $("$OLD_YOINK" --version)"
        else
            tail -20 "$CACHE/yoink-build.log"; echo "migrate-e2e-linux: Yoink 1.2.0 did not build" >&2; exit 1
        fi
        rm -rf "$src"
    fi
    [[ "$("$OLD_YOINK" --version 2>&1)" == *"1.2.0"* ]] || { echo "migrate-e2e-linux: $OLD_YOINK is not 1.2.0" >&2; exit 2; }
    mkdir -p "$CACHE/cef"

    # The user's live processes and real folders, before.
    read -r -a LIVE_PIDS <<<"${E2E_LIVE_PIDS:-3774 2099436}"
    live_now() { local p; for p in "${LIVE_PIDS[@]}"; do ps -o pid=,lstart=,args= -p "$p" 2>/dev/null || echo "$p (not running)"; done; }
    user_state() {
        local d f
        for d in .kludge .ermine .klugutils .local/share/keyrings .config/dhishumb .config/tatami .local/state/tatami; do
            [[ -e "$REAL_HOME/$d" ]] && (cd "$REAL_HOME" && find "$d" -printf '%M %s %T@ %p\n' 2>/dev/null | sort -k4) || echo "no ~/$d"
        done
        for f in .local/bin/ply .local/bin/plyd .local/bin/ply-ai .local/bin/kludge .local/bin/.plyd.version .local/bin/ermine .cargo/bin/yoink .local/bin/issei .local/bin/pluck .local/bin/yoink .local/bin/tatami .local/bin/tatamid .config/systemd/user/pluck.service; do
            if [[ -e "$REAL_HOME/$f" ]]; then echo "$f $(sha256sum <"$REAL_HOME/$f" | cut -c1-16) $(stat -c %Y "$REAL_HOME/$f")"; else echo "$f absent"; fi
        done
    }
    LIVE_BEFORE="$(live_now)"
    USER_BEFORE="$(user_state)"
    printf "the user's live processes:\n"; printf '%s\n' "$LIVE_BEFORE" | show

    T="$(mktemp -d /tmp/kmel.XXXXXX)" || exit 1
    T="$(cd -P "$T" && pwd)"
    case "$T" in /tmp/kmel.*) ;; *) echo "migrate-e2e-linux: odd scratch root $T" >&2; rm -rf "$T"; exit 2 ;; esac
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
        E2E_NO_ERMINE="$NO_ERMINE" E2E_OLD_PLY="$OLD_PLY" E2E_OLD_KLUDGE="$OLD_KLUDGE" E2E_OLD_YOINK="$OLD_YOINK" \
        E2E_REAL_HOME="$REAL_HOME" E2E_OLD_TATAMI="$OLD_TATAMI" E2E_CACHE="$CACHE" \
        E2E_ORT="$ORT" E2E_SHELL="$SHELL_BIN" E2E_JOBS="${CARGO_BUILD_JOBS:-16}" \
        dbus-run-session -- bash "$SELF"
    rc=$?
    # The inner run's counts.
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
        ok "the user's ~/.kludge, ~/.ermine, ~/.klugutils, keyrings and installed binaries: unchanged ($(wc -l <<<"$USER_BEFORE") entries)"
    else
        diff <(printf '%s\n' "$USER_BEFORE") <(printf '%s\n' "$USER_AFTER") | show
        bad "the user's folders or binaries changed"
    fi
    rm -rf "$T"
    [[ -n "$LOG_DIR" ]] && echo "  logs kept in $LOG_DIR"
    printf '\nmigrate-e2e-linux: %d passed, %d failed (scenario %s)\n' "$PASSED" "$FAILED" "$SCENARIO"
    for f in ${FAILS[@]+"${FAILS[@]}"}; do printf '  FAILED %s\n' "$f"; done
    ((FAILED == 0 && rc == 0))
    exit $?
fi

# =============================================================================
# Inside: a private session bus, a scratch keyring, Xvfb, the scenarios.
# =============================================================================
T="$E2E_T"
LOGS="$E2E_LOGS"
CACHE="$E2E_CACHE"
WT="$E2E_WT"
P="$E2E_WT/products"
START=$(date +%s)
STARTED=()   # pids this run started directly (Xvfb, keyring, windows)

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

stop_daemons() {   # the scenario's own daemons, through their own commands
    local b="$HOME/.local/bin" p
    [[ -x "$b/pluck" ]] && "$b/pluck" daemon stop >/dev/null 2>&1
    [[ -x "$b/kludge" ]] && "$b/kludge" server stop </dev/null >/dev/null 2>&1
    [[ -x "$b/ply" && -S "$XDG_RUNTIME_DIR/ply/sock" ]] && "$b/ply" daemon stop --force >/dev/null 2>&1
    for p in ${WINDOWS[@]+"${WINDOWS[@]}"}; do kill -TERM "$p" 2>/dev/null; done
    WINDOWS=()
    # Windows Ply's installer opened in place of the old ones (3.14.1: a
    # 2.1.0 window can't follow plyd, so it is relaunched on its display):
    # this scenario's own `ply` processes, by pid.
    while read -r p _; do
        [[ -n "$p" ]] && kill -TERM "$p" 2>/dev/null
    done < <(procs_of "$R" | awk -v b="$b/ply" '$2 == b')
    for _ in $(seq 1 100); do [[ -z "$(procs_of "$R")" ]] && break; sleep 0.1; done
    return 0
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
# Wait for it to own the name before anything asks for it: a request
# before that would make the bus start a second, locked keyring (D-Bus
# activation).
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

export KLUG_SCRATCH=1 KEEP_BUILD=1 SHELL="$E2E_SHELL" CARGO_BUILD_JOBS="$E2E_JOBS"

# Ply, like Ermine below: a scratch state's key is under a hashed account,
# which its --migrate refuses to strand; a debug build keeps scratch keys in
# a test keystore in the folder and re-files them after the move (the
# macOS rehearsal's way). So Ply's installer gets a debug build (PLY_BIN);
# the switch of the running 2.1.0 plyd is the same code either way, and
# Ply's own scripts/test-adopt-old.sh proves the release build's upgrade
# with the key in the Secret Service. The real ~/.ply's account is db-key.
step "debug builds for the products whose scratch move needs a test key"
t0=$SECONDS
if (cd "$P/ply" && cargo build --locked --workspace) >"$LOGS/build-ply-debug.log" 2>&1 \
    && [[ -x "$P/ply/target/debug/plyd" ]]; then
    ok "ply: cargo build --locked --workspace (debug, $((SECONDS - t0))s)"
else
    tail -20 "$LOGS/build-ply-debug.log" | show; bad "ply: the debug build"; exit 1
fi
export PLY_BIN="$P/ply/target/debug"
WINDOWS=()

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

klug() {   # klug <log> <args...>: ./klug in the worktree, the scratch environment
    local log="$1"
    shift
    (cd "$E2E_WT" && ./klug "$@") </dev/null >"$log" 2>&1
}
has_line() { [[ -f "$1" ]] && grep -qx "$2" "$1"; }
ppid_of() { ps -o ppid= -p "$1" 2>/dev/null | tr -d ' '; }
exe_of() { readlink "/proc/$1/exe" 2>/dev/null; }
is_plain() { [[ "$(head -c 15 "$1" 2>/dev/null | tr -d '\0')" == "SQLite format 3" ]]; }
ver() { "$1" --version 2>&1 | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -1; }   # the first x.y.z, as klug reads it
key_of() { secret-tool lookup service "dev.dhishumb.$1" username "$2" 2>/dev/null; }

# --- the old layout: megabox's -------------------------------------------------------
old_ply() {   # old_ply [plyd version file]: Ply 2.1.0 as its installer left megabox
    cp "$E2E_OLD_PLY/ply" "$E2E_OLD_PLY/plyd" "$E2E_OLD_PLY/ply-ai" "$B/"
    start_old_ply "$@"
}

start_old_ply() {   # its plyd, a window on Xvfb, one zsh
    printf '%s\n' "${1:-2.1.0}" >"$B/.plyd.version"
    nohup "$B/plyd" >"$R/plyd.log" 2>&1 &
    PLYD_PID=$!
    if ! wait_until 10 test -S "$XDG_RUNTIME_DIR/ply/sock"; then
        tail -20 "$R/plyd.log" | show; bad "ply: the 2.1.0 plyd did not start"; return 1
    fi
    nohup "$B/ply" -f attach live >"$R/window.log" 2>&1 &
    WINDOWS+=("$!")
    if ! wait_until 20 bash -c "pgrep -P $PLYD_PID >/dev/null"; then
        tail -20 "$R/window.log" | show; bad "ply: no shell under plyd $PLYD_PID"; return 1
    fi
    SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
    "$B/ply" send live "printf 'PLY%s\\n' ONE > $R/o1" >/dev/null 2>&1
    if wait_until 15 has_line "$R/o1" PLYONE && [[ -f "$HOME/.ply/state.redb" ]]; then
        ok "ply: plyd 2.1.0 (pid $PLYD_PID) holds zsh $SHELL_PID for a 2.1.0 window on $DISPLAY; ~/.ply/state.redb; .plyd.version ${1:-2.1.0}"
    else
        bad "ply: the zsh under the 2.1.0 plyd did not answer"
    fi
}

old_kludge() {   # Kludge 5.5.0 with a plaintext store it made, no server running
    local log="$SL/kludge-old.log"
    cp "$E2E_OLD_KLUDGE" "$B/kludge"
    ln -sfn kludge "$B/kl"
    mkdir -p "$HOME/.kludge"
    printf '{"checkout": "%s", "installed_at": "2026-10-19T02:33:31Z"}\n' "$HOME/source/rust/kludge" >"$HOME/.kludge/install.json"
    if "$B/kludge" http import --curl "curl -X POST https://example.invalid/api/v1/items -d '{\"a\":1}'" </dev/null >"$log" 2>&1 \
        && "$B/kludge" http import --curl "curl https://example.invalid/api/v1/health" </dev/null >>"$log" 2>&1 \
        && "$B/kludge" server start </dev/null >>"$log" 2>&1 \
        && "$B/kludge" server stop </dev/null >>"$log" 2>&1 \
        && is_plain "$HOME/.kludge/kludge.db"; then
        ok "kludge: 5.5.0 with a plaintext ~/.kludge/kludge.db (two requests), install.json, no server running"
    else
        tail -20 "$log" | show; bad "kludge: the 5.5.0 store"
    fi
}

# Ermine: a scratch store's key is filed under a hashed account
# (db-key-<hash of the folder>), so a release Ermine refuses to move one
# (its --migrate step 2); only a debug build on ERMINE_TEST_KEY keeps the
# key across the move, as in the macOS rehearsal. So Ermine's installers get
# a debug bundle, built once, kept out of bundle/ (klug's preflight builds
# its release bundle there). The real ~/.ermine is the real account, db-key.
ermine_debug_bundle() {
    [[ -x "$T/ermine-bundle/ermine" ]] && return 0
    local t0=$SECONDS
    if (cd "$P/ermine" && cargo xtask bundle) >"$LOGS/build-ermine-debug.log" 2>&1 \
        && rm -rf "$T/ermine-bundle" && mv "$P/ermine/bundle" "$T/ermine-bundle" && [[ -x "$T/ermine-bundle/ermine" ]]; then
        ok "ermine: a debug bundle for the scratch stores ($((SECONDS - t0))s), at $T/ermine-bundle"
    else
        tail -20 "$LOGS/build-ermine-debug.log" | show; bad "ermine: the debug bundle"; return 1
    fi
}

old_ermine() {   # Ermine 3.5.0 (its tag, not this checkout) installed by its own installer over an old cache
    ermine_debug_bundle || return 1
    export ERMINE_TEST_KEY=1f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a7988
    # The starting point is megabox's 3.5.0: a debug bundle built once from
    # tag ermine-v3.5.0 into the cache, installed by that tag's installer.
    local old_src="$CACHE/ermine-3.5.0-src" old_bundle="$CACHE/ermine-3.5.0-bundle" t0=$SECONDS
    if [[ ! -x "$old_bundle/ermine" ]]; then
        rm -rf "$old_src" "$old_bundle" && mkdir -p "$old_src"
        if git -C "$WT" archive ermine-v3.5.0 products/ermine shared | tar -x -C "$old_src" \
            && (cd "$old_src/products/ermine" && cargo xtask bundle) >"$LOGS/build-ermine-3.5.0.log" 2>&1 \
            && mv "$old_src/products/ermine/bundle" "$old_bundle" && [[ -x "$old_bundle/ermine" ]]; then
            ok "ermine: a 3.5.0 debug bundle from tag ermine-v3.5.0 ($((SECONDS - t0))s), cached"
        else
            tail -20 "$LOGS/build-ermine-3.5.0.log" | show; bad "ermine: the 3.5.0 bundle from its tag"; return 1
        fi
    elif [[ ! -d "$old_src/products/ermine/scripts" ]]; then
        rm -rf "$old_src" && mkdir -p "$old_src" && git -C "$WT" archive ermine-v3.5.0 products/ermine shared | tar -x -C "$old_src"
    fi
    mkdir -p "$HOME/.ermine/cache/Default"
    printf 'old cache\n' >"$HOME/.ermine/cache/Default/marker"
    chmod 700 "$HOME/.ermine"
    t0=$SECONDS
    if (cd "$old_src/products/ermine" && ERMINE_BUNDLE="$old_bundle" ./scripts/install.sh) </dev/null >"$SL/ermine-install0.log" 2>&1 \
        && [[ "$("$B/ermine" --version 2>&1)" == *3.5.0* ]]; then
        export ERMINE_BUNDLE="$T/ermine-bundle"   # klug's migrate moves it onto this checkout's build
        ok "ermine: 3.5.0 (debug bundle, ERMINE_TEST_KEY) installed by its installer ($((SECONDS - t0))s), ~/.ermine/cache from before"
    else
        export ERMINE_BUNDLE="$T/ermine-bundle"
        tail -25 "$SL/ermine-install0.log" | show; bad "ermine: the 3.5.0 install"
    fi
}

old_tatami() {   # Tatami 1.3.6 as megabox has it: two binaries by hand, ~/.config/tatami, not running
    cp "$E2E_OLD_TATAMI/tatami" "$E2E_OLD_TATAMI/tatamid" "$B/"
    mkdir -p "$HOME/.config/tatami"
    "$B/tatami" config-template >"$HOME/.config/tatami/config.toml" 2>/dev/null || : >"$HOME/.config/tatami/config.toml"
    printf '#!/bin/sh\necho scratch\n' >"$HOME/.config/tatami/sysinfo.sh"
    chmod 700 "$HOME/.config/tatami" "$HOME/.config/tatami/sysinfo.sh"
    chmod 600 "$HOME/.config/tatami/config.toml"
    cp "$HOME/.config/tatami/config.toml" "$R/orig/tatami-config.toml"
    eq "tatami: 1.3.6 by hand, ~/.config/tatami, no tatamid running" "$(ver "$B/tatami")" "1.3.6"
}

reads_tatami() {
    eq "tatami: installed" "$(ver "$B/tatami")" "$(pin tatami)"
    if [[ "$TATAMI" == old ]]; then
        check "tatami: ~/.config/tatami moved to data/tatami/config" cmp -s "$R/orig/tatami-config.toml" "$NEWD/tatami/config/config.toml"
        check "tatami: ~/.config/tatami is gone" test ! -e "$HOME/.config/tatami"
    else
        check "tatami: data/tatami is its folder" test -d "$NEWD/tatami"
    fi
}

old_yoink() {   # Yoink 1.2.0 in ~/.cargo/bin, data/yoink made by klug's run 1
    cp "$E2E_OLD_YOINK" "$HOME/.cargo/bin/yoink"
    mkdir -p "$NEWD/yoink"
    chmod 755 "$KLUG_HOME" "$NEWD"
    chmod 700 "$NEWD/yoink"
    eq "yoink: ~/.cargo/bin/yoink --version" "$(ver "$HOME/.cargo/bin/yoink")" "1.2.0"
}

# --- reading back --------------------------------------------------------------------
ply_alive() {   # ply_alive <marker>: the zsh from before answers, under the same plyd
    kill -0 "$PLYD_PID" 2>/dev/null && ok "ply: plyd $PLYD_PID is the same process" || bad "ply: plyd $PLYD_PID is gone"
    [[ "$(ppid_of "$SHELL_PID")" == "$PLYD_PID" ]] && ok "ply: zsh $SHELL_PID is alive under it" || bad "ply: zsh $SHELL_PID did not survive"
    rm -f "$R/o-$1"
    "$B/ply" send live "printf 'PLY%s\\n' $1 > $R/o-$1" >/dev/null 2>&1
    if wait_until 15 has_line "$R/o-$1" "PLY$1"; then ok "ply: zsh $SHELL_PID ran a command typed by the installed ply (PLY$1)"; else bad "ply: zsh $SHELL_PID did not run a command"; fi
}

reads_ply() {
    local out acct
    eq "ply: plyd's executable" "$(exe_of "$PLYD_PID")" "$B/plyd"
    eq "ply: installed plyd" "$("$B/plyd" --version | head -1)" "plyd $PIN_PLY"
    out="$("$B/ply" store status --json 2>&1)"
    eq "ply: store status state" "$(pyjson state <<<"$out")" open
    eq "ply: store status keystore (a debug build on a scratch state)" "$(pyjson keystore <<<"$out")" test
    eq "ply: the store's folder" "$(dirname "$(pyjson db <<<"$out")")" "$NEWD/ply"
    acct="$(pyjson account <<<"$out")"
    if [[ "$acct" == db-key-* ]]; then ok "ply: a scratch account ($acct), re-filed for the new folder"; else bad "ply: account '$acct'"; fi
    check "ply: state.redb was migrated into state.db" bash -c "[[ ! -e '$NEWD/ply/state.redb' && -s '$NEWD/ply/state.db' ]]"
    [[ "$("$B/ply" ls --json 2>&1)" == *'"name":"live"'* ]] && ok "ply: ply ls --json lists session live" || bad "ply: session live is missing"
}

reads_kludge() {
    local out acct
    eq "kludge: installed" "$(ver "$B/kludge")" "$PIN_KLUDGE"
    if [[ -s "$NEWD/kludge/kludge.db" ]] && ! is_plain "$NEWD/kludge/kludge.db"; then
        ok "kludge: the store in data/kludge is encrypted (not plaintext SQLite)"
    else
        bad "kludge: data/kludge/kludge.db is missing or plaintext"
    fi
    out="$("$B/kludge" db list </dev/null 2>&1)"
    acct="$(sed -n 's/^store: encrypted (.*key: Secret Service dev.dhishumb.kludge\/\(db-key-[0-9a-f]*\)).*/\1/p' <<<"$out" | head -1)"
    if [[ -n "$acct" && "$(key_of kludge "$acct")" =~ ^[0-9a-f]{64}$ ]]; then ok "kludge: its key was minted into the scratch Secret Service ($acct)"; else printf '%s\n' "$out" | head -3 | show; bad "kludge: no key in the Secret Service"; fi
    out="$("$B/kludge" http ls --json </dev/null 2>&1)"
    if grep -q 'example.invalid/api/v1/items' <<<"$out" && grep -q 'example.invalid/api/v1/health' <<<"$out"; then ok "kludge: both 5.5.0 requests read back (http ls --json)"; else printf '%s\n' "$out" | head -5 | show; bad "kludge: the 5.5.0 requests did not read back"; fi
}

reads_ermine() {
    local out
    eq "ermine: installed" "$(ver "$B/ermine")" "$PIN_ERMINE"
    check "ermine: the old cache moved to data/ermine" test -f "$NEWD/ermine/cache/Default/marker"
    out="$("$B/ermine" store status --json 2>&1)"
    printf '%s\n' "$out" | head -3 | show
    eq "ermine: store status store" "$(pyjson store <<<"$out")" "$NEWD/ermine/store.db"
}

reads_yoink() {
    local out
    eq "yoink: installed" "$(ver "$B/yoink")" "$PIN_YOINK"
    check "yoink: 1.2.0's ~/.cargo/bin/yoink is gone" test ! -e "$HOME/.cargo/bin/yoink"
    eq "yoink: yoink path" "$("$B/yoink" path </dev/null 2>/dev/null | head -1)" "$NEWD/yoink/vault.db"
}

reads_issei() {
    local out acct
    out="$("$B/issei" store where --json 2>&1)"
    eq "issei: store where root" "$(pyjson root <<<"$out")" "$NEWD/issei"
    printf 'Linux rehearsal\n\nIt should open from data/issei.\n' >"$R/story.txt"
    "$B/issei" story add LIN-1 --from-file "$R/story.txt" >"$SL/issei-story.log" 2>&1
    if "$B/issei" story show LIN-1 2>&1 | grep -q 'Linux rehearsal'; then ok "issei: story LIN-1 written and read back"; else tail -5 "$SL/issei-story.log" | show; bad "issei: story round trip"; fi
    acct="$(pyjson account <<<"$("$B/issei" store where --json 2>&1)")"
    if [[ "$acct" == db-key-* && "$(key_of issei "$acct")" =~ ^[0-9a-f]{64}$ ]]; then ok "issei: its key is in the scratch Secret Service ($acct)"; else bad "issei: no key for '$acct'"; fi
}

reads_pluck() {
    local out
    eq "pluck: installed" "$(ver "$B/pluck")" "$PIN_PLUCK"
    check "pluck: the systemd user unit was written (no systemctl in scratch)" test -f "$HOME/.config/systemd/user/pluck.service"
    printf 'linux-item-one' | "$B/pluck" copy >/dev/null 2>&1
    printf 'linux-item-two' | "$B/pluck" copy >/dev/null 2>&1
    out="$("$B/pluck" doctor --json 2>&1)"
    eq "pluck: doctor data_dir" "$(pyjson data_dir <<<"$out")" "$NEWD/pluck"
    eq "pluck: the daemon's store is open" "$(pyjson daemon.store_open <<<"$out")" true
    out="$("$B/pluck" ls 2>&1)"
    if grep -q linux-item-one <<<"$out" && grep -q linux-item-two <<<"$out"; then ok "pluck: pluck ls lists both items"; else printf '%s\n' "$out" | head -5 | show; bad "pluck: history"; fi
}

pin() { sed -n "/^\[tenant\.$1\]/,/^\[/{s/^tag = \"v\(.*\)\"/\1/p}" "$E2E_WT/klug.toml" | head -1; }
PIN_PLY="$(pin ply)" PIN_KLUDGE="$(pin kludge)" PIN_ERMINE="$(pin ermine)" PIN_YOINK="$(pin yoink)" PIN_ISSEI="$(pin issei)" PIN_PLUCK="$(pin pluck)"
on_linux() { sed -n "/^\[tenant\.$1\]/,/^\[/p" "$E2E_WT/klug.toml" | grep -q '^platforms = .*"linux"'; }
FRESH=(issei)
on_linux pluck && FRESH+=(pluck)
# Tatami on Linux (1.6.0 on): an upgrade from the hand-installed 1.3.6 when
# its binaries are at --old-tatami (megabox: ~/.local/bin, copied, never
# run there), else a fresh install.
TATAMI=""
if on_linux tatami; then
    if [[ "$("$E2E_OLD_TATAMI/tatami" --version 2>/dev/null)" == "tatami 1.3.6"* && -x "$E2E_OLD_TATAMI/tatamid" ]]; then
        TATAMI=old
    else
        TATAMI=fresh
        FRESH+=(tatami)
    fi
fi
echo "pins: ply $PIN_PLY, kludge $PIN_KLUDGE, ermine $PIN_ERMINE, yoink $PIN_YOINK, issei $PIN_ISSEI, pluck $PIN_PLUCK; fresh installs: ${FRESH[*]}"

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
    step "A: megabox's state (Ply 2.1.0, Kludge 5.5.0, Ermine 3.5.0, Yoink 1.2.0; no Issei, no Pluck)"
    old_ply
    old_kludge
    [[ "$E2E_NO_ERMINE" == 1 ]] || old_ermine
    old_yoink
    [[ "$TATAMI" == old ]] && old_tatami
    klug "$SL/adopt.log" adopt
    grep -E '^  ' "$SL/adopt.log" | show
    check "A: klug adopt points Ply below its pin at klug migrate" grep -q "ply: installed 2.1.0 is not the pin v$PIN_PLY; not adopted (\`klug migrate\` upgrades it and moves ~/.ply into" "$SL/adopt.log"
    check "A: klug adopt points Kludge below its pin at klug migrate" grep -q "kludge: installed 5.5.0 is not the pin v$PIN_KLUDGE; not adopted (\`klug migrate\` upgrades it and moves ~/.kludge into" "$SL/adopt.log"
    # Ermine 3.5.0 is adopted when it is the pin; below the pin, adopt points
    # at `klug migrate`, which upgrades it and moves ~/.ermine.
    [[ "$E2E_NO_ERMINE" == 1 ]] || check "A: klug adopt records Ermine 3.5.0, or points it at klug migrate below the pin" \
        grep -q -E "ermine: (adopted $PIN_ERMINE|installed 3\.5\.0 is not the pin .*klug migrate)" "$SL/adopt.log"

    step "A: klug status and plan migrate"
    klug "$SL/status0.log" status; show <"$SL/status0.log"
    klug "$SL/plan.log" plan migrate --allow-untagged
    show <"$SL/plan.log"
    check "plan: the session line names the scratch runtime dir, bus and display" \
        grep -qF "session: each installer gets XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS=$DBUS_SESSION_BUS_ADDRESS DISPLAY=$DISPLAY" "$SL/plan.log"
    check "plan: org.freedesktop.secrets is on the session bus" grep -q "secret service: org.freedesktop.secrets is on the session bus" "$SL/plan.log"
    check "plan: plyd $PLYD_PID is running" grep -qE "running now: .*plyd \(pid $PLYD_PID\)" "$SL/plan.log"
    check "plan: no code signing, no .app folder" bash -c "! grep -qE 'SIGN_IDENTITY|APP_DIR' '$SL/plan.log'"
    check "plan: ready" grep -q "klug plan migrate: ready" "$SL/plan.log"

    step "A: ./klug migrate --allow-untagged"
    t0=$SECONDS
    klug "$SL/migrate.log" migrate --allow-untagged
    rc=$?
    grep -E '^==>|^  ok:|waiting|failed|^klug migrate|cleanup|symlink|backup:|\.tar|removed|kept' "$SL/migrate.log" | show
    eq "A: klug migrate exit" "$rc" 0
    echo "       ($((SECONDS - t0))s)"
    for p in kludge ermine yoink ply $([[ "$TATAMI" == old ]] && echo tatami); do
        [[ "$p" == ermine && "$E2E_NO_ERMINE" == 1 ]] && continue
        check "A: $p ok" grep -q "^  ok: $p " "$SL/migrate.log"
    done
    for d in .kludge .ermine; do
        [[ "$d" == .ermine && "$E2E_NO_ERMINE" == 1 ]] && continue
        check "A: ~/$d is gone (moved, then the empty folder removed)" test ! -e "$HOME/$d"
    done
    if [[ -L "$HOME/.ply" && "$(readlink "$HOME/.ply")" == "$NEWD/ply" ]]; then ok "ply: ~/.ply is a symlink to data/ply (shells from before still use it)"; else bad "ply: ~/.ply is not a symlink to data/ply"; fi

    step "A: klug install ${FRESH[*]} (fresh, into data/<t>), then update and status"
    t0=$SECONDS
    klug "$SL/install.log" install "${FRESH[@]}"
    rc=$?
    grep -E '^==>|^  ok:|created|failed|^klug' "$SL/install.log" | show
    eq "A: klug install ${FRESH[*]} exit" "$rc" 0
    echo "       ($((SECONDS - t0))s)"
    for p in "${FRESH[@]}"; do check "A: $p installed" grep -q "^  ok: $p " "$SL/install.log"; done
    klug "$SL/update.log" update
    rc=$?
    show <"$SL/update.log"
    eq "A: klug update exit" "$rc" 0
    check "A: klug update: nothing to install" grep -q "nothing to install" "$SL/update.log"
    (cd "$E2E_WT" && ./klug status --json) </dev/null >"$SL/status.log" 2>/dev/null
    klug "$SL/status-text.log" status; show <"$SL/status-text.log"
    st="$(python3 -I -c 'import json, sys
print(" ".join(r["tenant"] + "=" + r["state"] for r in json.load(open(sys.argv[1]))))' "$SL/status.log")"
    want="ply=ok kludge=ok issei=ok tatami=not here ermine=ok yoink=ok pluck=ok"
    [[ -n "$TATAMI" ]] && want="${want/tatami=not here/tatami=ok}"
    [[ "$E2E_NO_ERMINE" == 1 ]] && want="${want/ermine=ok/ermine=never}"
    on_linux pluck || want="${want/pluck=ok/pluck=not here}"
    eq "A: klug status" "$st" "$want"

    step "A: every product reads its data from ~/.klugutils/data/<t>"
    ply_alive AFTER
    reads_ply
    reads_kludge
    [[ "$E2E_NO_ERMINE" == 1 ]] || reads_ermine
    reads_yoink
    reads_issei
    on_linux pluck && reads_pluck
    [[ -n "$TATAMI" ]] && reads_tatami
    klug "$SL/verify.log" verify
    rc=$?
    grep -E 'FAIL|verify ' "$SL/verify.log" | show
    eq "A: klug verify exit" "$rc" 0

    step "A: the old zsh exits; klug update removes ~/.ply"
    "$B/ply" send live "exit" >/dev/null 2>&1
    if wait_until 15 bash -c "! kill -0 $SHELL_PID 2>/dev/null"; then ok "ply: zsh $SHELL_PID exited"; else bad "ply: zsh $SHELL_PID did not exit"; fi
    klug "$SL/update-link.log" update
    grep -E 'symlink' "$SL/update-link.log" | show
    if grep -q 'removed the ~/.ply symlink' "$SL/update-link.log" && [[ ! -e "$HOME/.ply" && ! -L "$HOME/.ply" ]]; then
        ok "klug update: removed the ~/.ply symlink"
    else
        bad "the ~/.ply symlink is still there"
    fi

    # The cleanup a week on, while the daemons still run (as on the
    # user's machine: their sockets are part of the surface verify checks).
    step "A: klug cleanup (--dry-run, then --all), then verify"
    klug "$SL/cleanup-dry.log" cleanup --dry-run
    rc=$?
    grep -E '^  (remove|keep) |^to remove|left alone|nothing|Linux' "$SL/cleanup-dry.log" | show
    eq "A: klug cleanup --dry-run exit" "$rc" 0
    n_before="$(find "$KLUG_HOME/backups" -mindepth 1 -maxdepth 1 | wc -l)"
    (cd "$E2E_WT" && printf 'y\n' | ./klug cleanup --all) >"$SL/cleanup.log" 2>&1
    rc=$?
    grep -E 'removed|kept|could not|left alone|^klug cleanup' "$SL/cleanup.log" | show
    eq "A: klug cleanup --all exit" "$rc" 0
    check "A: the migrate backups ($n_before) are gone" test -z "$(find "$KLUG_HOME/backups" -mindepth 1 -maxdepth 1 2>/dev/null)"
    check "A: the data folders stay" test -d "$NEWD/ply" -a -d "$NEWD/kludge" -a -d "$NEWD/issei"
    klug "$SL/verify-after.log" verify
    rc=$?
    grep -E 'FAIL|verify ' "$SL/verify-after.log" | show
    eq "A: klug verify after cleanup exit" "$rc" 0
    end_scenario
fi

# --- scenario B ------------------------------------------------------------------------
if [[ "$E2E_SCENARIO" != a ]]; then
    SCEN="B"
    enter_scratch b
    step "B: Ply 2.1.0 whose daemon can't switch in place (.plyd.version 1.9.0), Kludge 5.5.0"
    old_ply 1.9.0
    old_kludge
    PLY_BINS="$(cd "$B" && sha256sum ply plyd ply-ai)"

    step "B: ./klug migrate --allow-untagged: Ply waits, Kludge moves"
    klug "$SL/migrate.log" migrate --allow-untagged
    rc=$?
    grep -E '^==>|^  ok:|waiting|holds|failed|^klug migrate|cleanup' "$SL/migrate.log" | show
    eq "B: klug migrate exit" "$rc" 0
    check "B: Ply's installer said what restarting would end" grep -q "plyd $PLYD_PID holds 1 shell; they end when it restarts" "$SL/migrate.log"
    check "B: klug reports Ply as waiting (exit 75)" grep -q "waiting: ply: its installer changed nothing and asks to be run again later (exit 75" "$SL/migrate.log"
    check "B: Kludge moved all the same" grep -q "^  ok: kludge $PIN_KLUDGE" "$SL/migrate.log"
    check "B: cleanup waits for Ply" grep -q "cleanup waits: ply still in the old layout" "$SL/migrate.log"
    check "B: the summary names both" grep -q "klug migrate: moved kludge; waiting: ply" "$SL/migrate.log"
    check "B: ~/.ply is the old folder, no data/ply" bash -c "[[ -d '$HOME/.ply' && ! -L '$HOME/.ply' && ! -e '$NEWD/ply' ]]"
    eq "B: Ply's binaries unchanged" "$(cd "$B" && sha256sum ply plyd ply-ai)" "$PLY_BINS"
    ply_alive WAITED
    klug "$SL/status.log" status
    show <"$SL/status.log"
    check "B: klug status shows ply waiting" grep -qE '^ply +yes +2\.1\.0 .* waiting$' "$SL/status.log"
    reads_kludge

    step "B: plyd restarted when ready (kill -TERM, as Ply said), then klug migrate again"
    kill -TERM "$PLYD_PID"
    wait_until 10 bash -c "! kill -0 $PLYD_PID 2>/dev/null" && ok "plyd $PLYD_PID stopped" || bad "plyd $PLYD_PID did not stop"
    for p in ${WINDOWS[@]+"${WINDOWS[@]}"}; do kill -TERM "$p" 2>/dev/null; done
    WINDOWS=()
    # The restart brings plyd up on the installed build, which can switch
    # in place (the 1.9.0 above stood for a daemon too old to).
    start_old_ply 2.1.0
    klug "$SL/migrate2.log" migrate --allow-untagged
    rc=$?
    grep -E '^==>|^  ok:|skipped|waiting|failed|^klug migrate|cleanup|symlink|same pid' "$SL/migrate2.log" | show
    eq "B: the second klug migrate exit" "$rc" 0
    check "B: Ply moved this time" grep -q "^  ok: ply $PIN_PLY" "$SL/migrate2.log"
    check "B: its new plyd switched in place" grep -q "daemon is now plyd $PIN_PLY, same pid" "$SL/migrate2.log"
    check "B: Kludge skipped (already migrated)" grep -q "kludge  *$PIN_KLUDGE  *in .*current: skipped" "$SL/migrate2.log"
    check "B: done, cleanup ran" grep -q "^klug migrate: done" "$SL/migrate2.log"
    check "B: ~/.ply is a symlink to data/ply while the shell from before runs" bash -c "[[ -L '$HOME/.ply' && -s '$NEWD/ply/state.db' ]]"
    ply_alive MOVED
    klug "$SL/status2.log" status
    check "B: klug status shows ply ok" grep -qE "^ply +yes +$PIN_PLY .* ok$" "$SL/status2.log"
    end_scenario
fi
