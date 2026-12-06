#!/usr/bin/env bash
# The Linux proof of the Secret Service key store and of the upgrade from
# a plaintext store (8.10.0; klugutils docs/plans/linux-wave-1.md, Design
# 2). Linux only. Everything happens under one scratch dir, inside a D-Bus
# session bus of its own (dbus-run-session) with a gnome-keyring-daemon of
# its own, unlocked with a test password: the user's bus, keyring, HOME,
# ~/.kludge, ~/.klugutils and running servers are never reached. Each
# check has its own scratch HOME; the password database's home is not any
# of them, so every key's account is `db-key-<hash>`, never `db-key`.
#
#   ./scripts/secret-service-proof.sh --old <kludge 5.5.0> [--new <kludge>] [--debug <kludge>] [--scratch <dir>]
#
#   --old    a build of the release the box runs today (kludge-v5.5.0: a
#            plaintext store, no key anywhere)
#   --new    this checkout's build, the one install.sh installs (default
#            target/release/kludge; it must report the workspace version)
#   --debug  a debug build of this checkout (default target/debug/kludge):
#            only to make the unopenable store of check 6, under a random
#            KLUDGE_TEST_DB_KEY the keyring never holds
#   --scratch  where (default: a new dir under /tmp, removed at the end
#            unless KEEP_SCRATCH=1)
#
# The checks:
#   1. round trip: a store made by --new, its key in the scratch Secret
#      Service (secret-tool: 64 hex digits under the store's account); a
#      second process reads what the first wrote; a server started (the
#      key handed over) answers from the same store, stopped, and the
#      store reopens;
#   2. no Secret Service - no session bus, then a bus with no
#      org.freedesktop.secrets on it: `db list` exits 1 with the pinned
#      line, and the data dir stays empty; a fresh `install.sh` with none
#      stops with nothing installed and no key or store made;
#   3. `install.sh --upgrade` over 5.5.0 (its binary installed, a store it
#      made, a row only in the write-ahead log; its folder moved to
#      ~/.klugutils/data/kludge with ~/.kludge a symlink to it, as megabox
#      has it): exit 0; the store encrypted, its key minted into the Secret
#      Service, every 5.5.0 row and the WAL-only row read by the new build,
#      the backup kludge.db.pre-<version> encrypted, the plaintext rollback
#      copy gone;
#   4. moving ~/.kludge ended with klugutils tag last-migrate: `--migrate`
#      over 5.5.0 exits 1 with the pointer line, the store and the binary
#      unchanged; `--upgrade` with a real ~/.kludge and no data dir does
#      the same;
#   5. a failed first upgrade (KLUDGE_INSTALL_TEST_FAIL_POSTCHECK=1): exit
#      1, the plaintext back byte for byte, the 5.5.0 binary back;
#   6. an unopenable store (encrypted under a key the keyring does not
#      hold): `--upgrade` stops at step 3 with the pinned line, the store,
#      the binary and the keyring unchanged, no backup; `--migrate`
#      refuses with the pointer line, nothing changed.
# At the end every server it started is stopped and no process of the
# scratch dir is left (checked). Exit 0 when every check passes.

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SELF="$REPO_ROOT/scripts/secret-service-proof.sh"
SERVICE="dev.dhishumb.kludge"
UNLOCK_WITH="kludge-secret-service-proof"
NO_SS_LINE="kludge: no Secret Service (start gnome-keyring); the store stays closed"

OLD="" NEW="$REPO_ROOT/target/release/kludge" DEBUG="$REPO_ROOT/target/debug/kludge" SCRATCH=""
while (( $# > 0 )); do
    case "$1" in
        --old) OLD="$2"; shift 2 ;;
        --new) NEW="$2"; shift 2 ;;
        --debug) DEBUG="$2"; shift 2 ;;
        --scratch) SCRATCH="$2"; shift 2 ;;
        -h|--help) awk 'NR > 1 && /^$/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown argument: $1 (see --help)" >&2; exit 2 ;;
    esac
done

# --- outside: check, make the scratch dir, re-run inside a private bus ----
if [[ -z "${KLUDGE_SS_PROOF_INNER:-}" ]]; then
    [[ "$(uname -s)" == "Linux" ]] || { echo "Linux only" >&2; exit 2; }
    for t in dbus-run-session gnome-keyring-daemon secret-tool python3 sha256sum; do
        command -v "$t" >/dev/null || { echo "needs $t" >&2; exit 2; }
    done
    for b in "$OLD" "$NEW" "$DEBUG"; do
        [[ -n "$b" && -x "$b" ]] || { echo "not an executable: '$b' (see --help)" >&2; exit 2; }
    done
    OLD="$(cd "$(dirname "$OLD")" && pwd)/$(basename "$OLD")"
    NEW="$(cd "$(dirname "$NEW")" && pwd)/$(basename "$NEW")"
    DEBUG="$(cd "$(dirname "$DEBUG")" && pwd)/$(basename "$DEBUG")"
    if [[ -z "$SCRATCH" ]]; then
        SCRATCH="$(mktemp -d /tmp/kludge-ss-proof.XXXXXX)"
    fi
    mkdir -p "$SCRATCH"/{home,run,data,config,tmp}
    chmod 700 "$SCRATCH" "$SCRATCH/run"
    SCRATCH="$(cd "$SCRATCH" && pwd -P)"
    # The keyring's own files and socket live in the scratch dir.
    env -u DISPLAY -u WAYLAND_DISPLAY -u GNOME_KEYRING_CONTROL -u SSH_AUTH_SOCK \
        -u KLUDGE_DB_PATH -u KLUDGE_TEST_DB_KEY -u KLUG_HOME -u DHISHUMB_RECOVERY_PUB \
        HOME="$SCRATCH/home" XDG_RUNTIME_DIR="$SCRATCH/run" \
        XDG_DATA_HOME="$SCRATCH/data" XDG_CONFIG_HOME="$SCRATCH/config" \
        TMPDIR="$SCRATCH/tmp" KLUDGE_SS_PROOF_INNER=1 \
        dbus-run-session -- bash "$SELF" --old "$OLD" --new "$NEW" --debug "$DEBUG" --scratch "$SCRATCH"
    rc=$?
    # The bus is gone; so must be everything that ran on it.
    left="$(for p in /proc/[0-9]*; do
        envs="$({ tr '\0' '\n' <"$p/environ"; } 2>/dev/null)" || continue
        if grep -qxF "XDG_RUNTIME_DIR=$SCRATCH/run" <<<"$envs" || grep -q "^HOME=$SCRATCH/" <<<"$envs"; then
            printf '%s %s\n' "${p#/proc/}" "$({ tr '\0' ' ' <"$p/cmdline"; } 2>/dev/null)"
        fi
    done)"
    if [[ -n "$left" ]]; then
        echo "FAIL  processes of the scratch dir are still running:" >&2
        printf '%s\n' "$left" >&2
        rc=1
    else
        echo "ok    no process of the scratch dir is left"
    fi
    if [[ "${KEEP_SCRATCH:-0}" == "1" ]]; then
        echo "kept: $SCRATCH"
    else
        rm -rf "$SCRATCH"
    fi
    exit "$rc"
fi

# --- inside the private bus ------------------------------------------------
FAILS=0
ok()   { printf 'ok    %s\n' "$*"; }
bad()  { printf 'FAIL  %s\n' "$*"; FAILS=$((FAILS + 1)); }
step() { printf '\n== %s\n' "$*"; }
check() { local what="$1"; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }
is_plain() { [[ "$(head -c 15 "$1" 2>/dev/null | tr -d '\0')" == "SQLite format 3" ]]; }
encrypted() { test -s "$1" && ! is_plain "$1"; }
LOGS="$SCRATCH/logs"
mkdir -p "$LOGS"

printf '%s' "$UNLOCK_WITH" | gnome-keyring-daemon --unlock --components=secrets >/dev/null
if ! secret-tool store --label="kludge proof probe" service kludge-proof-probe username probe <<<"probe" 2>"$LOGS/probe.err"; then
    bad "the scratch keyring takes an item ($(cat "$LOGS/probe.err"))"
    exit 1
fi
ok "a scratch Secret Service (gnome-keyring on a private bus) is up and unlocked"

# A scratch HOME for one check: its own runtime dir; no store override.
new_home() {
    local h="$SCRATCH/$1"
    mkdir -p "$h/run" "$h/.local/bin"
    chmod 700 "$h/run"
    printf '%s' "$h"
}

# Run "$@" as a kludge user whose HOME is $1 (no KLUDGE_DB_PATH unless
# the caller exports one).
as() {
    local h="$1"; shift
    env HOME="$h" XDG_RUNTIME_DIR="$h/run" DHISHUMB_RECOVERY_PUB= \
        PATH="$h/.local/bin:$PATH" "$@"
}

# The Secret Service item of an account: its value, or nothing.
item() { secret-tool lookup service "$SERVICE" username "$1" 2>/dev/null; }

# The account in `db list`'s store line.
account_of() { sed -n "s/^store: encrypted (.*key: Secret Service $SERVICE\/\(db-key-[0-9a-f]*\)).*/\1/p"; }

# 5.5.0 installed in $1, with a store it made: two curl requests, a server
# started and stopped, and (with $2 = wal) a row left only in the WAL.
install_old() {
    local h="$1" wal="${2:-}"
    cp "$OLD" "$h/.local/bin/kludge"
    ln -sfn kludge "$h/.local/bin/kl"
    mkdir -p "$h/.kludge"
    printf '{"checkout": "%s", "installed_at": "2026-10-19T02:33:31Z"}\n' "$SCRATCH/v5.5.0" >"$h/.kludge/install.json"
    as "$h" kludge http import --curl "curl -X POST https://example.invalid/api/v1/items -d '{\"a\":1}'" >"$LOGS/old-$(basename "$h").log" 2>&1 \
        && as "$h" kludge http import --curl "curl https://example.invalid/api/v1/health" >>"$LOGS/old-$(basename "$h").log" 2>&1 \
        && as "$h" kludge server start </dev/null >>"$LOGS/old-$(basename "$h").log" 2>&1 \
        && as "$h" kludge server stop >>"$LOGS/old-$(basename "$h").log" 2>&1 \
        || { bad "5.5.0 made its store in $h (see $LOGS)"; return 1; }
    if [[ "$wal" == "wal" ]]; then
        # A row only in the write-ahead log: written, never checkpointed
        # (the process ends without closing), as a crashed server leaves it.
        python3 -I - "$h/.kludge/kludge.db" <<'PY'
import os, sqlite3, sys
c = sqlite3.connect(sys.argv[1], isolation_level=None)
c.execute("PRAGMA journal_mode=WAL")
c.execute("PRAGMA wal_autocheckpoint=0")
c.execute("INSERT OR IGNORE INTO kv_tables(tbl) VALUES ('proof/wal')")
c.execute("INSERT OR REPLACE INTO kv(tbl, key, value) VALUES ('proof/wal', CAST('k1' AS BLOB), CAST('only-in-wal' AS BLOB))")
os._exit(0)
PY
        [[ -s "$h/.kludge/kludge.db-wal" ]] || { bad "a WAL holding a row"; return 1; }
    fi
    is_plain "$h/.kludge/kludge.db" || { bad "5.5.0's store is plaintext"; return 1; }
    # The migrated layout (megabox's): the folder in data/kludge, where
    # this build reads it, and ~/.kludge a symlink to it for 5.5.0. A real
    # ~/.kludge with no data dir stops install.sh before anything.
    mkdir -p "$h/.klugutils/data"
    mv "$h/.kludge" "$h/.klugutils/data/kludge" && ln -s "$h/.klugutils/data/kludge" "$h/.kludge" \
        || { bad "moved 5.5.0's folder to data/kludge"; return 1; }
    return 0
}

# What the new build reads from an upgraded store at HOME $1.
reads_old_data() {
    local h="$1" out
    out="$(as "$h" kludge http ls --json </dev/null 2>&1)"
    grep -q 'example.invalid/api/v1/items' <<<"$out" && grep -q 'example.invalid/api/v1/health' <<<"$out"
}

stop_server() { as "$1" "${2:-kludge}" server stop >/dev/null 2>&1 || true; }

# ---------------------------------------------------------------------------
step "1. the round trip"
H1="$(new_home round)"
mkdir -p "$H1/d"
export KLUDGE_DB_PATH="$H1/d/kludge.db"
out="$(as "$H1" "$NEW" db list </dev/null 2>&1)"; rc=$?
acct="$(account_of <<<"$out")"
check "db list made an encrypted store, keyed from the Secret Service (account ${acct:-none})" \
    test "$rc" -eq 0 -a -n "$acct" -a -s "$KLUDGE_DB_PATH"
check "the store is not plaintext" encrypted "$KLUDGE_DB_PATH"
key="$(item "$acct")"
check "the key is in the scratch Secret Service: 64 hex digits under $SERVICE/$acct" \
    bash -c "[[ '$key' =~ ^[0-9a-f]{64}$ ]]"
check "the account is hashed, never db-key" test "$acct" != "db-key"
as "$H1" "$NEW" http import --curl "curl https://example.invalid/round" --collection proof </dev/null >"$LOGS/round.log" 2>&1
check "a second process reads what the first wrote" \
    bash -c "$(declare -f as); as '$H1' '$NEW' http ls --json </dev/null 2>&1 | grep -q 'example.invalid/round'"
as "$H1" "$NEW" server start </dev/null >>"$LOGS/round.log" 2>&1
st="$(as "$H1" "$NEW" server status --json </dev/null 2>&1)"
check "a server starts on the handed key and answers from the same store" \
    grep -q "\"path\": *\"$KLUDGE_DB_PATH\"" <<<"$st"
as "$H1" "$NEW" server stop </dev/null >>"$LOGS/round.log" 2>&1
check "the server stopped" bash -c "! test -S '$H1/run/kludge/server.sock'"
out="$(as "$H1" "$NEW" db list </dev/null 2>&1)"
check "the store reopens with the same key" grep -q "^store: encrypted .*$acct" <<<"$out"
check "the key item is unchanged" test "$(item "$acct")" == "$key"
unset KLUDGE_DB_PATH

# ---------------------------------------------------------------------------
step "2. no Secret Service"
H2="$(new_home none)"
mkdir -p "$H2/d"
for how in nobus nosecrets; do
    if [[ "$how" == nobus ]]; then
        err="$(DBUS_SESSION_BUS_ADDRESS="unix:path=$SCRATCH/no-such-bus" KLUDGE_DB_PATH="$H2/d/kludge.db" \
            bash -c "$(declare -f as); as '$H2' '$NEW' db list" </dev/null 2>&1 >/dev/null)"; rc=$?
    else
        # A bus of its own that offers no Secret Service (no service dirs,
        # so gnome-keyring is not activated on it).
        cat >"$SCRATCH/bare-bus.conf" <<CONF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=$SCRATCH/run</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONF
        err="$(KLUDGE_DB_PATH="$H2/d/kludge.db" dbus-run-session --config-file="$SCRATCH/bare-bus.conf" -- \
            bash -c "$(declare -f as); as '$H2' '$NEW' db list" </dev/null 2>&1 >/dev/null)"; rc=$?
    fi
    check "$how: exit 1 with the pinned line" test "$rc" -eq 1 -a "$err" == "$NO_SS_LINE"
    [[ "$err" == "$NO_SS_LINE" ]] || printf '      got: %s\n' "$err"
    check "$how: the data dir stays empty (no store, no key file)" test -z "$(ls -A "$H2/d")"
done
H2B="$(new_home none-install)"
out="$(cd "$REPO_ROOT" && DBUS_SESSION_BUS_ADDRESS="unix:path=$SCRATCH/no-such-bus" \
    bash -c "$(declare -f as); as '$H2B' env KLUG_SCRATCH=1 PREFIX='$H2B/.local' KLUDGE_BIN='$NEW' ./scripts/install.sh --yes" </dev/null 2>&1)"; rc=$?
printf '%s\n' "$out" >"$LOGS/none-install.log"
check "a fresh install with no Secret Service stops (exit 1)" test "$rc" -eq 1
check "  and says so" grep -qF "$NO_SS_LINE" <<<"$out"
check "  nothing installed, no store" \
    bash -c "! test -e '$H2B/.local/bin/kludge' && ! test -e '$H2B/.kludge/kludge.db'"

# ---------------------------------------------------------------------------
step "3. install.sh --upgrade over 5.5.0"
H3="$(new_home upgrade)"
if install_old "$H3" wal; then
    ok "5.5.0 installed with a plaintext store, a server run, and a row only in the WAL"
    (cd "$REPO_ROOT" && as "$H3" env KLUG_SCRATCH=1 PREFIX="$H3/.local" KLUDGE_BIN="$NEW" \
        ./scripts/install.sh --upgrade --yes) </dev/null >"$LOGS/upgrade.log" 2>&1; rc=$?
    check "--upgrade exit 0" test "$rc" -eq 0
    db="$H3/.kludge/kludge.db"
    check "the store is encrypted" encrypted "$db"
    acct="$(as "$H3" kludge db list </dev/null 2>/dev/null | account_of)"
    check "its key was minted into the Secret Service (account ${acct:-none})" \
        bash -c "[[ \"\$(secret-tool lookup service $SERVICE username '${acct:-none}')\" =~ ^[0-9a-f]{64}$ ]]"
    check "the new binary is installed" bash -c "$(declare -f as); as '$H3' kludge --version | grep -q ' $(as "$H3" "$NEW" --version | awk '{print $NF}')\$'"
    check "every 5.5.0 request reads back" reads_old_data "$H3"
    check "the WAL-only row survived" \
        bash -c "$(declare -f as); as '$H3' kludge db get proof/wal k1 </dev/null 2>&1 | grep -q only-in-wal"
    bk="$(ls "$H3/.kludge"/kludge.db.pre-* 2>/dev/null | head -1)"
    check "a backup ${bk##*/} is there, encrypted" encrypted "$bk"
    check "no plaintext rollback copy is left" bash -c "! test -e '$db.rollback-6x'"
    grep -E '^(.)? *[0-9]+\. |^. [0-9]+\. |will encrypt|unlocked:|backup:' "$LOGS/upgrade.log" | sed 's/^/      /' | head -20
    stop_server "$H3"
fi

# ---------------------------------------------------------------------------
step "4. --migrate has ended"
POINTER="kludge: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."
H4="$(new_home migrate)"
if install_old "$H4"; then
    before="$(sha256sum <"$H4/.kludge/kludge.db")"
    out="$(cd "$REPO_ROOT" && as "$H4" env KLUG_SCRATCH=1 PREFIX="$H4/.local" KLUDGE_BIN="$NEW" \
        ./scripts/install.sh --migrate --yes </dev/null 2>&1)"; rc=$?
    printf '%s\n' "$out" >"$LOGS/migrate.log"
    check "--migrate exit 1 with the pointer line" \
        bash -c "test '$rc' -eq 1 && grep -qxF \"\$1\" <<<\"\$2\"" _ "$POINTER" "$out"
    check "  the store byte for byte" test "$(sha256sum <"$H4/.kludge/kludge.db")" == "$before"
    check "  the 5.5.0 binary still installed" cmp -s "$OLD" "$H4/.local/bin/kludge"
fi
H4B="$(new_home never-moved)"
mkdir -p "$H4B/.kludge"
printf 'old\n' >"$H4B/.kludge/install.json"
out="$(cd "$REPO_ROOT" && as "$H4B" env KLUG_SCRATCH=1 PREFIX="$H4B/.local" KLUDGE_BIN="$NEW" \
    ./scripts/install.sh --upgrade --yes </dev/null 2>&1)"; rc=$?
printf '%s\n' "$out" >"$LOGS/never-moved.log"
check "--upgrade over a real ~/.kludge and no data dir: exit 1 with the pointer line" \
    bash -c "test '$rc' -eq 1 && grep -qxF \"\$1\" <<<\"\$2\"" _ "$POINTER" "$out"
check "  nothing installed, no data dir" \
    bash -c "! test -e '$H4B/.local/bin/kludge' && ! test -e '$H4B/.klugutils'"

# ---------------------------------------------------------------------------
step "5. a failed first upgrade is undone"
H5="$(new_home fail)"
if install_old "$H5"; then
    before="$(sha256sum <"$H5/.kludge/kludge.db")"
    (cd "$REPO_ROOT" && as "$H5" env KLUG_SCRATCH=1 PREFIX="$H5/.local" KLUDGE_BIN="$NEW" \
        KLUDGE_INSTALL_TEST_FAIL_POSTCHECK=1 ./scripts/install.sh --upgrade --yes) </dev/null >"$LOGS/fail.log" 2>&1; rc=$?
    check "exit 1" test "$rc" -eq 1
    check "the plaintext store is back byte for byte" test "$(sha256sum <"$H5/.kludge/kludge.db")" == "$before"
    check "the 5.5.0 binary is back" cmp -s "$OLD" "$H5/.local/bin/kludge"
    # (5.5.0 has no `http ls`: its `db list` names the collections table.)
    check "5.5.0 opens its store again" \
        bash -c "$(declare -f as); as '$H5' kludge db list </dev/null 2>&1 | grep -q '^http/collections'"
    stop_server "$H5"
fi

# ---------------------------------------------------------------------------
step "6. an unopenable store stops unchanged"
H6="$(new_home unopenable)"
cp "$OLD" "$H6/.local/bin/kludge"
rnd="$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
as "$H6" env KLUDGE_TEST_DB_KEY="$rnd" "$DEBUG" http import --curl "curl https://example.invalid/x" </dev/null >"$LOGS/unopenable.log" 2>&1
db="$H6/.klugutils/data/kludge/kludge.db"
if [[ -s "$db" ]] && ! is_plain "$db"; then
    ok "a store encrypted under a key the keyring never held"
    before="$(sha256sum <"$db")"
    items_before="$(secret-tool search --all service "$SERVICE" 2>/dev/null | grep -c '^attribute.username')"
    out="$(cd "$REPO_ROOT" && as "$H6" env KLUG_SCRATCH=1 PREFIX="$H6/.local" KLUDGE_BIN="$NEW" \
        ./scripts/install.sh --upgrade --yes </dev/null 2>&1)"; rc=$?
    printf '%s\n' "$out" >"$LOGS/unopenable-upgrade.log"
    check "--upgrade exit 1" test "$rc" -eq 1
    check "  at step 3 with the pinned line" \
        bash -c "grep -q 'has no key for it (account db-key-' <<<\"\$1\" && grep -q 'install stopped at step 3' <<<\"\$1\"" _ "$out"
    check "  the store byte for byte" test "$(sha256sum <"$db")" == "$before"
    check "  the old binary still installed" cmp -s "$OLD" "$H6/.local/bin/kludge"
    check "  no backup" bash -c "! ls '$(dirname "$db")'/kludge.db.pre-* >/dev/null 2>&1"
    check "  no key written" test "$(secret-tool search --all service "$SERVICE" 2>/dev/null | grep -c '^attribute.username')" -eq "$items_before"
    out="$(cd "$REPO_ROOT" && as "$H6" env KLUG_SCRATCH=1 PREFIX="$H6/.local" KLUDGE_BIN="$NEW" \
        ./scripts/install.sh --migrate --yes </dev/null 2>&1)"; rc=$?
    printf '%s\n' "$out" >"$LOGS/unopenable-migrate.log"
    check "--migrate exit 1 with the pointer line" \
        bash -c "test '$rc' -eq 1 && grep -qxF \"\$1\" <<<\"\$2\"" _ "$POINTER" "$out"
    check "  the store byte for byte" test "$(sha256sum <"$db")" == "$before"
else
    bad "the debug build made an encrypted store (see $LOGS/unopenable.log)"
fi

# ---------------------------------------------------------------------------
step "cleanup"
for h in "$H1" "$H3" "$H4" "$H5"; do stop_server "$h"; done
stop_server "$H1" "$NEW"
secret-tool clear service kludge-proof-probe username probe 2>/dev/null || true
# The keyring daemon of this bus (its control socket is in the scratch run dir).
for p in /proc/[0-9]*; do
    if [[ "$(cat "$p/comm" 2>/dev/null)" == "gnome-keyring-d" ]] \
        && { tr '\0' '\n' <"$p/environ"; } 2>/dev/null | grep -qxF "XDG_RUNTIME_DIR=$SCRATCH/run"; then
        kill "${p#/proc/}" 2>/dev/null || true
    fi
done
echo
if (( FAILS )); then
    echo "$FAILS check(s) failed; logs in $LOGS (KEEP_SCRATCH=1 keeps them)"
    exit 1
fi
echo "every check passed"
