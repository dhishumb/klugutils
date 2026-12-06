#!/usr/bin/env bash
# Scratch-HOME rehearsal of scripts/install.sh --upgrade's restart rule
# (8.11.1): the install never fails for want of an answer, and a running
# server is restarted only when that loses nothing or is agreed.
#
#   scripts/test-upgrade-restart.sh [<kludge binary>]
#
# The binary (default target/debug/kludge, `cargo build -p kludge-core
# --bin kludge` first) must be a debug build of this checkout: the store
# is keyed with the test key (KLUDGE_TEST_DB_KEY), never the Keychain or
# the Secret Service. Each case installs it over itself with
# `KLUDGE_BIN=<it> install.sh --upgrade` in a scratch HOME (KLUG_SCRATCH=1:
# an ad-hoc signature, no certificate) on a scratch XDG_RUNTIME_DIR, with
# a scratch server holding a detached session (a client started in a pty,
# then killed), and checks the exit code, whether the server's pid changed,
# and the lines:
#
#   1. under klug (KLUG=1), no terminal: exit 0, binary installed, the
#      server left running, "restart owed (klug asks once ...)";
#   2. under klug at a terminal (a pty): no question, the same;
#   3. by hand, no terminal: exit 0, the server left running, "restart owed
#      (no terminal to ask ...)";
#   4. by hand at a terminal, answering n: asked once, exit 0, left running;
#   5. by hand at a terminal, answering y: restarted (new pid, answers);
#   6. --yes, no terminal: restarted;
#   7. under klug, a server with no session: restarted (nothing is lost);
#   8. no server running: none runs after (the checked one stopped again);
#   9. no store yet (KLUDGE_DB_PATH somewhere empty) and a server with a
#      session, under klug: left running, restart owed;
#  10. the same by hand with --yes: a server runs after, on the new binary.
#
# The user's server, store, sockets and Keychain are never touched: every
# command runs with the scratch HOME, KLUG_HOME and XDG_RUNTIME_DIR, the
# binary by its scratch path. Teardown (always): the scratch server
# stopped through its own command, then no process under the scratch root
# is left (checked), the root removed.
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL="$REPO_ROOT/scripts/install.sh"
SRC_BIN="${1:-$REPO_ROOT/target/debug/kludge}"
[[ -x "$SRC_BIN" ]] || { echo "no kludge binary at $SRC_BIN (cargo build -p kludge-core --bin kludge)" >&2; exit 2; }
SRC_BIN="$(cd "$(dirname "$SRC_BIN")" && pwd)/$(basename "$SRC_BIN")"

pass() { printf '\033[32m✓\033[0m %s\n' "$*"; }
FAILED=0
fail() { printf '\033[31m✗ %s\033[0m\n' "$*" >&2; FAILED=1; }

# Short: the socket path stays under 104 bytes.
T="$(mktemp -d "${TMPDIR:-/tmp}/kur.XXXXXX")"
T="$(cd -P "$T" && pwd)"
H="$T/h"
BIN="$H/.local/bin/kludge"
unset KLUDGE_DB_PATH KLUDGE_CONFIG_PATH KLUDGE_DEBUG_CONFIG KLUDGE_RULES_PATH KLUDGE_FEATURES \
    PREFIX BIN_DIR SKIP_BUILD KLUG_GUARD_ONLY KLUG KLUDGE_SKIP_SERVER_STOP
export HOME="$H" KLUG_HOME="$H/.klugutils" XDG_RUNTIME_DIR="$T/r" KLUG_SCRATCH=1
export KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121
export KLUDGE_BIN="$SRC_BIN"
mkdir -p "$H/.local/bin" "$T/r" "$KLUG_HOME/data/kludge"
DATA="$KLUG_HOME/data/kludge"

# A pty driver: runs argv in a pty (120x40), answers $PTY_ANSWER when the
# output shows "restart now?", or with --hold N keeps the program N
# seconds and then kills it (a client that leaves its session detached).
cat >"$T/drive_pty.py" <<'PY'
import os, pty, sys, time, select, signal, fcntl, termios, struct
hold = None
args = sys.argv[1:]
if args[0] == "--hold":
    hold = float(args[1]); args = args[2:]
answer = os.environ.get("PTY_ANSWER", "")
log = open(os.environ["PTY_LOG"], "wb")
pid, fd = pty.fork()
if pid == 0:
    os.execvp(args[0], args)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
buf = b""; asked = 0; start = time.time()
while True:
    if hold is not None and time.time() - start > hold:
        os.kill(pid, signal.SIGKILL); os.waitpid(pid, 0); sys.exit(0)
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try:
            data = os.read(fd, 65536)
        except OSError:
            break
        if not data:
            break
        log.write(data); log.flush(); buf += data
        if b"restart now?" in buf and asked == 0:
            asked = 1
            os.write(fd, (answer + "\n").encode())
    else:
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            sys.exit(os.waitstatus_to_exitcode(status))
_, status = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(status))
PY

server_pid() {   # the scratch server's pid from its server.json, else empty
    sed -n 's/.*"pid":[[:space:]]*\([0-9]*\).*/\1/p' "$T/r/kludge/server.json" 2>/dev/null
}
server_up() { "$BIN" server status --json </dev/null >/dev/null 2>&1; }

cleanup() {
    [[ -x "$BIN" ]] && "$BIN" server stop </dev/null >/dev/null 2>&1
    local left
    left="$(pgrep -f "$T/" 2>/dev/null || true)"
    if [[ -n "$left" ]]; then
        printf 'left running under %s: %s\n' "$T" "$left" >&2
        FAILED=1
    else
        pass "teardown: no process under the scratch root"
    fi
    if [[ -n "${KEEP_SCRATCH:-}" ]]; then echo "kept $T"; else rm -rf "$T"; fi
}
trap cleanup EXIT

# The scratch server with one detached session: start, attach a client
# in a pty for a few seconds, kill it.
server_with_session() {
    "$BIN" server stop </dev/null >/dev/null 2>&1
    "$BIN" server start </dev/null >"$T/start.log" 2>&1 || { cat "$T/start.log"; fail "the scratch server did not start"; return 1; }
    (cd "$T" && PTY_LOG="$T/client.log" python3 -I "$T/drive_pty.py" --hold 4 "$BIN" >/dev/null 2>&1)
    for _ in $(seq 1 30); do
        "$BIN" --list </dev/null 2>/dev/null | grep -q detached && return 0
        sleep 0.2
    done
    "$BIN" --list </dev/null >&2
    fail "no detached session on the scratch server"
    return 1
}
server_no_session() {
    "$BIN" server stop </dev/null >/dev/null 2>&1
    "$BIN" server start </dev/null >"$T/start.log" 2>&1 || { cat "$T/start.log"; fail "the scratch server did not start"; return 1; }
    "$BIN" --list </dev/null 2>/dev/null | grep -qx "no kludge sessions running" || fail "the scratch server already has a session"
}

# install <out-file> [env NAME=V...] -- args: the installer, stdin /dev/null.
install_nontty() {
    local out="$1"; shift
    env "$@" bash "$INSTALL" --upgrade </dev/null >"$out" 2>&1
}
install_pty() {   # install_pty <out-file> <answer> [NAME=V...]
    local out="$1" answer="$2"; shift 2
    env PTY_ANSWER="$answer" PTY_LOG="$out" "$@" python3 -I "$T/drive_pty.py" bash "$INSTALL" --upgrade >/dev/null 2>&1
}

expect() {   # expect <label> <code> <want-code> <out> <pid-before> same|new|none [grep-lines...]
    local label="$1" code="$2" want="$3" out="$4" before="$5" how="$6" after
    shift 6
    after="$(server_pid)"
    local ok=1
    [[ "$code" == "$want" ]] || { fail "$label: exit $code, wanted $want"; ok=0; }
    case "$how" in
        same) if [[ -n "$after" && "$after" == "$before" ]] && server_up; then :; else fail "$label: the server (pid $before) is not the one running ($after)"; ok=0; fi ;;
        new)  if [[ -n "$after" && "$after" != "$before" ]] && server_up; then :; else fail "$label: no new server (before $before, after ${after:-none})"; ok=0; fi ;;
        none) server_up && { fail "$label: a server runs after (pid $after)"; ok=0; } ;;
    esac
    local line
    for line in "$@"; do
        if [[ "$line" == !* ]]; then
            grep -qF -- "${line#!}" "$out" && { fail "$label: printed '${line#!}'"; ok=0; }
        else
            grep -qF -- "$line" "$out" || { fail "$label: no line '$line'"; ok=0; }
        fi
    done
    [[ "$("$BIN" --version 2>/dev/null | awk '{print $NF}')" == "$("$SRC_BIN" --version | awk '{print $NF}')" ]] \
        || { fail "$label: the installed binary is not the new one"; ok=0; }
    if (( ok )); then pass "$label"; else sed 's/^/    | /' "$out" >&2; fi
}

OWED_KLUG="restart owed (klug asks once at the end of its run)"
OWED_NOTTY="restart owed (no terminal to ask; --yes restarts without asking)"
OWED_NO="restart owed (you said no)"

# The first install (no store, no server), then a store.
install_nontty "$T/first.log" || { cat "$T/first.log"; fail "the first install failed"; exit 1; }
"$BIN" server start </dev/null >/dev/null 2>&1 && "$BIN" server stop </dev/null >/dev/null 2>&1
[[ -s "$DATA/kludge.db" ]] || { fail "no scratch store after the first start"; exit 1; }
pass "setup: installed in the scratch HOME; a scratch store at $DATA/kludge.db"

server_with_session && { p="$(server_pid)"; install_nontty "$T/1.log" KLUG=1; expect "1. klug, no terminal: installed, the server left running, restart owed" $? 0 "$T/1.log" "$p" same "$OWED_KLUG" "!restart now?"; }
server_with_session && { p="$(server_pid)"; install_pty "$T/2.log" y KLUG=1; expect "2. klug at a terminal: no question, the server left running" $? 0 "$T/2.log" "$p" same "$OWED_KLUG" "!restart now?"; }
server_with_session && { p="$(server_pid)"; install_nontty "$T/3.log"; expect "3. by hand, no terminal: installed, the server left running, restart owed" $? 0 "$T/3.log" "$p" same "$OWED_NOTTY" "kludge server restart"; }
server_with_session && { p="$(server_pid)"; install_pty "$T/4.log" n; expect "4. by hand at a terminal, n: asked once, installed, left running" $? 0 "$T/4.log" "$p" same "restart now?" "$OWED_NO"; }
server_with_session && { p="$(server_pid)"; install_pty "$T/5.log" y; expect "5. by hand at a terminal, y: restarted on the new binary" $? 0 "$T/5.log" "$p" new "restart now?" "7. the new server answers" "!restart owed"; }
server_with_session && { p="$(server_pid)"; env bash "$INSTALL" --upgrade --yes </dev/null >"$T/6.log" 2>&1; expect "6. --yes, no terminal: restarted" $? 0 "$T/6.log" "$p" new "7. the new server answers" "!restart now?"; }
server_no_session && { p="$(server_pid)"; install_nontty "$T/7.log" KLUG=1; expect "7. klug, a server with no session: restarted without a question" $? 0 "$T/7.log" "$p" new "7. the new server answers" "!restart now?" "!restart owed"; }
"$BIN" server stop </dev/null >/dev/null 2>&1
{ install_nontty "$T/8.log" KLUG=1; expect "8. no server running: none runs after" $? 0 "$T/8.log" "" none "stopped the checked server again"; }

# No store yet: KLUDGE_DB_PATH names a folder with nothing in it.
mkdir -p "$T/e"
server_with_session && { p="$(server_pid)"; install_nontty "$T/9.log" KLUG=1 KLUDGE_DB_PATH="$T/e/kludge.db"; expect "9. no store, klug, a session: left running, restart owed" $? 0 "$T/9.log" "$p" same "$OWED_KLUG"; }
server_with_session && { p="$(server_pid)"; env KLUDGE_DB_PATH="$T/e/kludge.db" bash "$INSTALL" --upgrade --yes </dev/null >"$T/10.log" 2>&1; expect "10. no store, --yes: a server runs after, on the new binary" $? 0 "$T/10.log" "$p" new "restarted the kludge server on the new binary"; }

echo
if (( FAILED )); then
    printf '\033[31m✗ kludge: the upgrade restart rule failed (above)\033[0m\n' >&2
    exit 1
fi
pass "kludge: the upgrade restart rule holds"
