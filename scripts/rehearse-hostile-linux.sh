#!/usr/bin/env bash
# rehearse-hostile-linux.sh: the hostile cases on Linux, for every product,
# at the checkout this script is in. Runs INSIDE a throwaway container only
# (scripts/linux-container.sh on megabox: capped, offline, no host mounts but
# a scratch checkout); it refuses anywhere else. It starts its own Xvfb
# displays, D-Bus session buses and gnome-keyring daemons, never a real one.
#
#   scripts/rehearse-hostile-linux.sh [--i-am-in-a-container] [--only ply,kludge,...]
#                                     [--groups scripts,noservice,display,locked,hung]
#                                     [--skip-build] [--log-dir DIR] [--ort FILE]
#
# Builds (each bounded): plyd + ply (release), tatamid + tatami (debug, as
# stall-x11.sh), kludge, issei, pluck, yoink (debug), Ermine's bundle (debug;
# CEF from $CEF_PATH, default /ro/cef). Kludge's bundled embedder needs ONNX
# Runtime at build time: --ort (default /cache/ort.tgz) is unpacked where
# ort-sys would have downloaded it.
#
# Then one PASS/FAIL line per case, a table at the end, exit 1 on any FAIL.
# The groups:
#   scripts    each product's own script: ply test-keyring-locked.sh, ermine
#              tests/keyring-locked.sh, kludge and issei keyring-locked.sh,
#              pluck test-keyring-locked.sh, yoink keyring-locked-test.sh,
#              tatami stall-x11.sh (the watchdog gives the grabs back);
#   noservice  (a) a session bus with nothing on it: no org.freedesktop.secrets;
#   display    (b) DISPLAY unset, a display nobody serves (:77) and a frozen
#              one (an Xvfb stopped with SIGSTOP: it accepts, never answers),
#              with an unlocked keyring; every CLI and daemon exits fast with
#              a plain line or runs degraded, a GUI on the frozen display
#              still ends on SIGTERM; (c) SIGTERM ends each daemon and GUI
#              on a good display within its deadline;
#   locked     the login keyring locked: daemons start and end on SIGTERM,
#              nothing waits on it;
#   hung       (e) the keyring daemon owns the bus name but is stopped
#              (SIGSTOP): every call is bounded, daemons still end;
# and (d) for every group: no keyring prompt window (gcr-prompter, "Unlock",
# "Keyring", "Password", ...) is mapped on any Xvfb display of the run,
# read from the X window tree (a watcher lists every display's windows four
# times a second). The product scripts raise the dialog on purpose in their
# controls; a window seen then is expected, and seeing it proves the watcher
# sees what it should. Every command is bounded with timeout.
#
# Logs (--log-dir, default under /tmp): results.tsv (product, group, case,
# PASS/FAIL/SKIP, detail), the build and script logs, group-<g>.log,
# work/<g>/ (each group's scratch homes, product logs and commands.log: every
# command's whole output), windows.log / windows-seen.txt / prompt-windows.log.
set -u

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
SELF="$ROOT/scripts/rehearse-hostile-linux.sh"
P=$ROOT/products
PRODUCTS=(ply tatami kludge issei pluck yoink ermine)

now_ms() { local t=${EPOCHREALTIME/./}; echo $((t / 1000)); }

# =============================================================================
# Inner: one group on a bus of its own (re-exec'd under dbus-run-session).
# =============================================================================
if [[ -n ${HOSTILE_INNER:-} ]]; then
    G=$HOSTILE_INNER
    GROUP=$HOSTILE_GROUP
    RESULTS=$HOSTILE_RESULTS
    SPANS=$HOSTILE_SPANS
    ONLY=" ${HOSTILE_ONLY} "
    GOOD=$HOSTILE_GOOD_DISPLAY
    FROZEN=$HOSTILE_FROZEN_DISPLAY
    NOBODY=:77
    PW=keyring-test
    YPW=hostile-transfer-pw
    want() { [[ $ONLY == *" $1 "* ]]; }

    rec() { # product case PASS|FAIL|SKIP detail
        local d=${4//$'\n'/ | }
        d=${d//$'\t'/ }
        printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$GROUP" "$2" "$3" "${d:0:400}" >>"$RESULTS"
        printf '%-4s %-7s %-9s %s: %s\n' "$3" "$1" "$GROUP" "$2" "${d:0:400}"
    }
    span() { printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$GROUP" "$2" "$3" "$4" >>"$SPANS"; }
    last() { tail -n "${2:-2}" <<<"$1" | tr '\n' ' ' | cut -c1-240; }

    # run_t SECS cmd...: OUT, RC (124 = timed out), MS. stdin from $IN (or /dev/null).
    IN=
    run_t() {
        local secs=$1 t0
        shift
        t0=$(now_ms)
        if [[ -n $IN ]]; then
            OUT=$(printf '%s\n' "$IN" | timeout -k 3 "$secs" "$@" 2>&1)
        else
            OUT=$(timeout -k 3 "$secs" "$@" </dev/null 2>&1)
        fi
        RC=$?
        MS=$(($(now_ms) - t0))
        ((RC == 137)) && RC=124
        printf '=== %s: rc %s in %s ms\n%s\n' "$*" "$RC" "$MS" "$OUT" >>"$G/commands.log"
    }
    # A process is gone once it is not in /proc or is a zombie.
    alive() {
        [[ -n ${1:-} && -r /proc/$1/stat ]] || return 1
        local st
        st=$(sed 's/^.*) //' "/proc/$1/stat" 2>/dev/null | cut -d' ' -f1)
        [[ -n $st && $st != Z && $st != X ]]
    }
    # term_within PID MS: SIGTERM, then wait up to MS; MS_TERM is the time it
    # took. Not gone: SIGKILL, return 1.
    term_within() {
        local pid=$1 limit=$2 t0
        t0=$(now_ms)
        kill -TERM "$pid" 2>/dev/null
        while alive "$pid"; do
            if (($(now_ms) - t0 > limit)); then
                MS_TERM=$(($(now_ms) - t0))
                kill -KILL "$pid" 2>/dev/null
                wait "$pid" 2>/dev/null
                return 1
            fi
            sleep 0.05
        done
        MS_TERM=$(($(now_ms) - t0))
        wait "$pid" 2>/dev/null
        return 0
    }
    wait_up() { # PID SECS cmd...: retry until it succeeds; give up when PID is gone
        local pid=$1 deadline=$(($(now_ms) + $2 * 1000))
        shift 2
        until "$@" >/dev/null 2>&1; do
            alive "$pid" || return 1
            (($(now_ms) > deadline)) && return 1
            sleep 0.2
        done
    }
    wait_for() { # SECS cmd...: retry until it succeeds
        local deadline=$(($(now_ms) + $1 * 1000))
        shift
        until "$@" >/dev/null 2>&1; do
            (($(now_ms) > deadline)) && return 1
            sleep 0.2
        done
    }
    # Every process of this group (its HOME in the environment) but us.
    group_pids() {
        local f pid
        for f in /proc/[0-9]*/environ; do
            pid=${f#/proc/}
            pid=${pid%/environ}
            [[ $pid == "$$" || $pid == "$BASHPID" ]] && continue
            { tr '\0' '\n' <"$f"; } 2>/dev/null | grep -qxF "HOSTILE_PROC=$G" && echo "$pid"
        done
    }
    # Processes of this group named $1 (comm), e.g. plyd started by ply.
    reap() {
        local pid
        for pid in $(group_pids); do
            [[ $(cat "/proc/$pid/comm" 2>/dev/null) == "$1" ]] && kill -KILL "$pid" 2>/dev/null
        done
        return 0
    }
    # disp VALUE cmd...: cmd with DISPLAY=VALUE ("unset" removes it); a file on
    # PATH, so timeout can run it too.
    mkdir -p "$G/bin"
    cat >"$G/bin/disp" <<'SH'
#!/bin/sh
v=$1
shift
if [ "$v" = unset ]; then exec env -u DISPLAY "$@"; else exec env DISPLAY="$v" "$@"; fi
SH
    chmod +x "$G/bin/disp"
    export PATH="$G/bin:$PATH"
    plain() { # a line a person can read: not a panic, not empty
        [[ -n ${1//[[:space:]]/} && $1 != *"panicked at"* && $1 != *"RUST_BACKTRACE"* ]]
    }

    export HOSTILE_PROC=$G
    export DISPLAY=$GOOD
    dbus-update-activation-environment HOME XDG_RUNTIME_DIR XDG_DATA_HOME XDG_CONFIG_HOME \
        XDG_CACHE_HOME DISPLAY >/dev/null 2>&1

    PLYD=$P/ply/target/release/plyd
    PLY=$P/ply/target/release/ply
    TATAMID=$P/tatami/target/debug/tatamid
    TATAMI=$P/tatami/target/debug/tatami
    KLUDGE=$P/kludge/target/debug/kludge
    ISSEI=$P/issei/target/debug/issei
    PLUCK=$P/pluck/target/debug/pluck
    YOINK=$P/yoink/target/debug/yoink
    ERMINE=$P/ermine/bundle/ermine
    ERMINE_CLI=$P/ermine/bundle/ermine-cli

    # Each product on scratch state of its own (never a default store).
    export PLY_STATE_DIR=$G/ply RUST_LOG=${RUST_LOG:-info}
    export TATAMI_SOCK=$G/tatami.sock TATAMI_STATE_DIR=$G/tatami TATAMI_CONFIG=$G/tatami.toml
    export KLUDGE_DB_PATH=$G/kludge/kludge.db
    export ISSEI_HOME=$G/issei ISSEI_KLUDGE_COMMAND=issei-no-kludge
    export PLUCK_HOME=$G/pluck PLUCK_ISOLATED=1
    export YOINK_DIR=$G/yoink
    export ERMINE_DIR=$G/ermine ERMINE_FOREGROUND=1 ERMINE_NEW_INSTANCE=1
    export DHISHUMB_RECOVERY_PUB=$G/no-recovery.pub
    unset PLY_TEST_KEYSTORE PLUCK_TEST_KEY YOINK_TEST_KEY YOINK_TEST_KEYSTORE ERMINE_TEST_KEY \
        ERMINE_TEST_MOCK_KEYCHAIN ERMINE_RPC_SOCKET KLUDGE_TEST_DB_KEY ISSEI_TEST_KEY KLUG_SCRATCH
    mkdir -p "$PLY_STATE_DIR" "$TATAMI_STATE_DIR" "$G/kludge" "$ISSEI_HOME" "$PLUCK_HOME" \
        "$YOINK_DIR" "$ERMINE_DIR"
    printf '[layout]\ndefault = "h_tiles"\n' >"$TATAMI_CONFIG"
    printf '"content.safety.lists" = []\n"content.blocking.enabled" = false\n' >"$ERMINE_DIR/config.toml"

    locked_prop() {
        busctl --user get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default \
            org.freedesktop.Secret.Collection Locked 2>&1
    }
    is_unlocked() { [[ $(locked_prop) == "b false" ]]; }
    gkd_pid() {
        busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
            GetConnectionUnixProcessID s org.freedesktop.secrets 2>/dev/null | awk '{print $2}'
    }
    GKD=
    start_gkd_unlocked() {
        printf '%s' "$PW" | gnome-keyring-daemon --foreground --unlock --components=secrets \
            >>"$G/gkd.log" 2>&1 &
        GKD=$!
        wait_for 10 is_unlocked
    }
    stop_gkd() {
        local p
        p=$(gkd_pid)
        [[ -n $p ]] && { kill -CONT "$p"; kill "$p"; } 2>/dev/null
        [[ -n $GKD ]] && kill "$GKD" 2>/dev/null
        wait_for 10 bash -c '! busctl --user status org.freedesktop.secrets'
        GKD=
    }

    # --- product steps --------------------------------------------------------
    # plyd: start, its state decided, up; ply ls answers; SIGTERM within 7 s.
    ply_daemon_case() { # case display limit_decide
        local c=$1 dv=$2 lim=${3:-20} log=$G/plyd-${1//[^a-zA-Z0-9]/_}.log t0
        t0=$(now_ms)
        disp "$dv" "$PLYD" >"$log" 2>&1 &
        local pid=$!
        if wait_for "$lim" grep -q 'plyd listening' "$log" && alive $pid; then
            local st
            st=$(grep -o 'state: .*' "$log" | head -1 | cut -c1-120)
            run_t 10 disp "$dv" "$PLY" ls
            if ((RC == 0)); then
                rec ply "$c: plyd up, ply ls answers" PASS "listening in $(($(now_ms) - t0)) ms; ${st:-no state line}; ply ls ${MS} ms"
            else
                rec ply "$c: plyd up, ply ls answers" FAIL "ply ls rc $RC in $MS ms: $(last "$OUT")"
            fi
        else
            rec ply "$c: plyd up, ply ls answers" FAIL "not listening in $lim s: $(tail -n 3 "$log" | tr '\n' ' ')"
        fi
        if term_within $pid 7000; then
            rec ply "$c: SIGTERM ends plyd (5 s deadline)" PASS "$MS_TERM ms"
        else
            rec ply "$c: SIGTERM ends plyd (5 s deadline)" FAIL "still up after $MS_TERM ms (killed)"
        fi
        span ply "$c" "$t0" "$(now_ms)"
    }
    # The ply window: no display = a fast plain refusal; frozen = SIGTERM ends it.
    ply_gui_case() { # case display
        local c=$1 dv=$2 t0 log=$G/ply-${1//[^a-zA-Z0-9]/_}.log
        t0=$(now_ms)
        if [[ $dv == unset || $dv == "$NOBODY" ]]; then
            run_t 30 disp "$dv" "$PLY" -f attach hostile
            if ((RC != 124)) && ((RC != 0)) && plain "$OUT"; then
                rec ply "$c: ply window refuses at once" PASS "rc $RC in $MS ms: $(last "$OUT" 1)"
            else
                rec ply "$c: ply window refuses at once" FAIL "rc $RC in $MS ms: $(last "$OUT" 3)"
            fi
        else
            disp "$dv" "$PLY" -f attach hostile >"$log" 2>&1 &
            local pid=$!
            sleep 6
            local what="ply window on $dv"
            if ! alive $pid; then
                wait $pid
                local rc=$?
                if [[ $dv == "$GOOD" ]]; then
                    rec ply "$c: SIGTERM ends $what" SKIP "it exited by itself (rc $rc) before the signal: $(tail -n 2 "$log" | tr '\n' ' ' | cut -c1-200)"
                else
                    rec ply "$c: SIGTERM ends $what" PASS "it gave up by itself (rc $rc): $(tail -n 1 "$log" | cut -c1-200)"
                fi
            elif term_within $pid 8000; then
                rec ply "$c: SIGTERM ends $what" PASS "$MS_TERM ms"
            else
                rec ply "$c: SIGTERM ends $what" FAIL "still up $MS_TERM ms after SIGTERM (killed): $(tail -n 2 "$log" | tr '\n' ' ' | cut -c1-200)"
            fi
        fi
        reap plyd
        reap ply
        span ply "$c" "$t0" "$(now_ms)"
    }
    tatami_case() { # case display
        local c=$1 dv=$2 t0 log=$G/tatamid-${1//[^a-zA-Z0-9]/_}.log
        t0=$(now_ms)
        rm -f "$TATAMI_SOCK"
        if [[ $dv == unset || $dv == "$NOBODY" ]]; then
            run_t 20 disp "$dv" "$TATAMID"
            # Any exit code: tatamid leaves every start it cannot serve with exit 0 on
            # purpose (os/linux.rs `platform`: whatever started it must not respawn it).
            if ((RC != 124 && MS <= 5000)) && plain "$OUT"; then
                rec tatami "$c: tatamid refuses at once" PASS "rc $RC in $MS ms: $(last "$OUT" 1)"
            else
                rec tatami "$c: tatamid refuses at once" FAIL "rc $RC in $MS ms: $(last "$OUT" 3)"
            fi
            run_t 10 "$TATAMI" ping
            if ((RC != 124 && RC != 0)) && plain "$OUT"; then
                rec tatami "$c: tatami ping with no daemon fails fast" PASS "rc $RC in $MS ms: $(last "$OUT" 1)"
            else
                rec tatami "$c: tatami ping with no daemon fails fast" FAIL "rc $RC in $MS ms: $(last "$OUT" 2)"
            fi
        else
            disp "$dv" "$TATAMID" >"$log" 2>&1 &
            local pid=$! lim=3000
            [[ $dv == "$GOOD" ]] && lim=1500
            if [[ $dv == "$GOOD" ]]; then
                if wait_for 10 "$TATAMI" ping; then
                    rec tatami "$c: tatamid up on $dv" PASS "answers ping"
                else
                    rec tatami "$c: tatamid up on $dv" FAIL "no answer in 10 s: $(tail -n 2 "$log" | tr '\n' ' ')"
                fi
            else
                sleep 5
            fi
            if ! alive $pid; then
                wait $pid
                local rc=$?
                rec tatami "$c: SIGTERM ends tatamid on $dv" PASS "it gave up by itself (rc $rc): $(tail -n 1 "$log" | cut -c1-200)"
            elif term_within $pid $lim; then
                rec tatami "$c: SIGTERM ends tatamid on $dv" PASS "$MS_TERM ms (limit $lim)"
            else
                rec tatami "$c: SIGTERM ends tatamid on $dv" FAIL "still up $MS_TERM ms after SIGTERM (limit $lim; killed): $(tail -n 2 "$log" | tr '\n' ' ' | cut -c1-200)"
            fi
        fi
        span tatami "$c" "$t0" "$(now_ms)"
    }
    kludge_server_pid() {
        timeout 10 "$KLUDGE" server status --json 2>/dev/null | sed -n 's/.*"pid": *\([0-9]*\).*/\1/p' | head -1
    }
    # kludge server start, status, SIGTERM.
    kludge_server_case() { # case display start-limit
        local c=$1 dv=$2 lim=${3:-60} t0
        t0=$(now_ms)
        run_t "$lim" disp "$dv" "$KLUDGE" server start
        local spid
        spid=$(kludge_server_pid)
        if ((RC == 0)) && [[ -n $spid ]]; then
            rec kludge "$c: kludge server start" PASS "up in $MS ms (pid $spid)"
            if term_within "$spid" 8000; then
                rec kludge "$c: SIGTERM ends the kludge server" PASS "$MS_TERM ms"
            else
                rec kludge "$c: SIGTERM ends the kludge server" FAIL "still up $MS_TERM ms after SIGTERM (killed)"
            fi
        elif ((RC != 124)) && plain "$OUT"; then
            rec kludge "$c: kludge server start" "${KLUDGE_START_REFUSAL_OK:-FAIL}" "refused, rc $RC in $MS ms: $(last "$OUT" 2)"
        else
            rec kludge "$c: kludge server start" FAIL "rc $RC in $MS ms (124 = hung): $(last "$OUT" 3)"
            spid=$(kludge_server_pid)
            [[ -n $spid ]] && kill -KILL "$spid" 2>/dev/null
        fi
        reap kludge
        span kludge "$c" "$t0" "$(now_ms)"
    }
    # pluck daemon: answers (or refuses at once, plainly); SIGTERM within 8 s.
    pluck_case() { # case display answer-limit [doctor-says]
        local c=$1 dv=$2 lim=${3:-30} says=${4:-} t0 log=$G/pluck-${1//[^a-zA-Z0-9]/_}.out
        t0=$(now_ms)
        disp "$dv" "$PLUCK" daemon >"$log" 2>&1 &
        local pid=$!
        if wait_up $pid "$lim" disp "$dv" "$PLUCK" status; then
            rec pluck "$c: pluck daemon answers (or refuses plainly)" PASS "in $(($(now_ms) - t0)) ms"
            if [[ -n $says ]]; then
                run_t 20 disp "$dv" "$PLUCK" doctor
                if ((MS <= 8000)) && grep -q -- "$says" <<<"$OUT"; then
                    rec pluck "$c: pluck doctor says '$says'" PASS "$MS ms"
                else
                    rec pluck "$c: pluck doctor says '$says'" FAIL "rc $RC in $MS ms: $(grep -i 'store\|key' <<<"$OUT" | head -3 | tr '\n' ' ')"
                fi
            fi
        elif ! alive $pid; then
            wait $pid
            local rc=$? why
            # With no terminal its stderr goes to pluck.log: the reason is there.
            why=$(cat "$log" 2>/dev/null; tail -n 5 "$PLUCK_HOME/pluck.log" 2>/dev/null)
            why=$(grep -iE 'event loop|display|x11|refus|cannot|failed' <<<"$why" | tail -n 1)
            if plain "$why" && (($(now_ms) - t0 <= 10000)); then
                rec pluck "$c: pluck daemon answers (or refuses plainly)" PASS "gave up in $(($(now_ms) - t0)) ms, rc $rc: $(cut -c1-220 <<<"$why")"
            else
                rec pluck "$c: pluck daemon answers (or refuses plainly)" FAIL "exited rc $rc after $(($(now_ms) - t0)) ms with no reason: $(tail -n 3 "$log" | tr '\n' ' ' | cut -c1-240)"
            fi
        else
            rec pluck "$c: pluck daemon answers (or refuses plainly)" FAIL "no answer in $lim s: $(tail -n 3 "$log" | tr '\n' ' ' | cut -c1-240)"
        fi
        if alive $pid; then
            if term_within $pid 8000; then
                rec pluck "$c: SIGTERM ends the pluck daemon" PASS "$MS_TERM ms"
            else
                rec pluck "$c: SIGTERM ends the pluck daemon" FAIL "still up $MS_TERM ms after SIGTERM (killed): $(tail -n 2 "$log" | tr '\n' ' ' | cut -c1-200)"
            fi
        fi
        reap pluck
        span pluck "$c" "$t0" "$(now_ms)"
    }
    # Ermine: no display = a fast plain refusal; else up (RPC), SIGTERM within 8 s.
    ermine_case() { # case display rpc-limit [store-closed]
        local c=$1 dv=$2 lim=${3:-90} closed=${4:-} t0 log=$G/ermine-${1//[^a-zA-Z0-9]/_}.log
        t0=$(now_ms)
        if [[ $dv == unset || $dv == "$NOBODY" ]]; then
            run_t 40 disp "$dv" "$ERMINE" about:blank
            if ((RC != 124 && RC != 0)) && plain "$(grep -v '^\[' <<<"$OUT")"; then
                rec ermine "$c: ermine refuses at once" PASS "rc $RC in $MS ms: $(last "$OUT" 1)"
            else
                rec ermine "$c: ermine refuses at once" FAIL "rc $RC in $MS ms: $(last "$OUT" 3)"
            fi
        else
            disp "$dv" "$ERMINE" about:blank >"$log" 2>&1 &
            local pid=$!
            if [[ $dv == "$FROZEN" ]]; then
                sleep 8
            elif wait_up $pid "$lim" timeout 20 "$ERMINE_CLI" version; then
                rec ermine "$c: ermine up (rpc answers)" PASS "in $(($(now_ms) - t0)) ms"
                if [[ -n $closed ]]; then
                    local v
                    v=$(timeout 20 "$ERMINE_CLI" --json call version 2>/dev/null | grep -o '"store":{[^}]*}')
                    if [[ $v == *'"state":"closed"'* ]]; then
                        rec ermine "$c: the store is closed, plainly" PASS "$(cut -c1-200 <<<"$v")"
                    else
                        rec ermine "$c: the store is closed, plainly" FAIL "store: ${v:-no answer}"
                    fi
                fi
            else
                rec ermine "$c: ermine up (rpc answers)" FAIL "no rpc in $lim s: $(tail -n 3 "$log" | tr '\n' ' ' | cut -c1-240)"
            fi
            if ! alive $pid; then
                wait $pid
                local rc=$?
                rec ermine "$c: SIGTERM ends ermine on $dv" PASS "it gave up by itself (rc $rc): $(tail -n 1 "$log" | cut -c1-200)"
            elif term_within $pid 8000; then
                rec ermine "$c: SIGTERM ends ermine on $dv" PASS "$MS_TERM ms"
            else
                rec ermine "$c: SIGTERM ends ermine on $dv" FAIL "still up $MS_TERM ms after SIGTERM (killed): $(tail -n 2 "$log" | tr '\n' ' ' | cut -c1-200)"
            fi
        fi
        local p
        for p in $(group_pids); do
            case $(cat "/proc/$p/comm" 2>/dev/null) in ermine | ermine-helper | ermine-cli) kill -KILL "$p" 2>/dev/null ;; esac
        done
        span ermine "$c" "$t0" "$(now_ms)"
    }
    # A CLI call: done within LIMIT ms, with the given exit (any / 0 / nonzero)
    # and a plain line (optionally containing WANT).
    cli_case() { # product case limit_ms exit(any|0|nz) want cmd...
        local p=$1 c=$2 lim=$3 ex=$4 want=$5 t0
        shift 5
        t0=$(now_ms)
        run_t $(((lim + 999) / 1000 + 20)) "$@"
        local ok=1
        ((RC == 124 || MS > lim)) && ok=0
        [[ $ex == 0 ]] && ((RC != 0)) && ok=0
        [[ $ex == nz ]] && ((RC == 0)) && ok=0
        [[ -n $want ]] && ! grep -qi -- "$want" <<<"$OUT" && ok=0
        ((RC != 0)) && ! plain "$OUT" && ok=0
        if ((ok)); then
            rec "$p" "$c" PASS "rc $RC in $MS ms (limit $lim): $(last "$OUT" 1)"
        else
            rec "$p" "$c" FAIL "rc $RC in $MS ms (limit $lim${want:+, want '$want'}): $(last "$OUT" 3)"
        fi
        span "$p" "$c" "$t0" "$(now_ms)"
    }
    # Keys for every product while the keyring is unlocked.
    mint_keys() {
        if want kludge; then
            run_t 60 "$KLUDGE" db unlock --no-migrate
            ((RC == 0)) || echo "     (kludge db unlock: rc $RC: $(last "$OUT"))"
        fi
        if want issei; then
            run_t 60 "$ISSEI" store unlock
            ((RC == 0)) || echo "     (issei store unlock: rc $RC: $(last "$OUT"))"
        fi
        if want yoink; then
            IN=$YPW run_t 60 "$YOINK" init
            ((RC == 0)) || echo "     (yoink init: rc $RC: $(last "$OUT"))"
            run_t 30 "$YOINK" gen --save hostile-login
            ((RC == 0)) || echo "     (yoink gen --save: rc $RC: $(last "$OUT"))"
        fi
        if want pluck; then
            "$PLUCK" daemon >"$G/pluck-mint.out" 2>&1 &
            local pid=$!
            wait_for 30 "$PLUCK" status || echo "     (pluck daemon did not answer while minting)"
            term_within $pid 8000 || true
        fi
        if want ply; then
            "$PLYD" >"$G/plyd-mint.log" 2>&1 &
            local pid=$!
            wait_for 20 grep -q 'state: created' "$G/plyd-mint.log" || echo "     (plyd made no state while minting)"
            term_within $pid 8000 || true
        fi
        IN=
    }
    yoink_copy_case() { # case display
        local c=$1 dv=$2 t0
        t0=$(now_ms)
        run_t 30 disp "$dv" "$YOINK" get hostile-login --copy
        if ((RC != 124 && MS <= 10000)) && { ((RC == 0)) || plain "$OUT"; }; then
            rec yoink "$c: yoink get --copy returns" PASS "rc $RC in $MS ms: $(last "$OUT" 1)"
        else
            rec yoink "$c: yoink get --copy returns" FAIL "rc $RC in $MS ms (limit 10000): $(last "$OUT" 3)"
        fi
        # The copy's helper (serve-clipboard) must not outlive a display it cannot use.
        sleep 1
        local p left=""
        for p in $(group_pids); do
            grep -q serve-clipboard "/proc/$p/cmdline" 2>/dev/null && left+="$p "
        done
        if [[ $dv != "$GOOD" && -n $left ]]; then
            sleep 5
            local still=""
            for p in $left; do alive "$p" && still+="$p "; done
            if [[ -n $still ]]; then
                rec yoink "$c: no clipboard helper left on a dead display" FAIL "serve-clipboard $still still runs 6 s later (killed)"
                for p in $still; do kill -KILL "$p" 2>/dev/null; done
            else
                rec yoink "$c: no clipboard helper left on a dead display" PASS "it ended within 6 s"
            fi
        elif [[ $dv != "$GOOD" ]]; then
            rec yoink "$c: no clipboard helper left on a dead display" PASS "none started or left"
        fi
        for p in $left; do kill -KILL "$p" 2>/dev/null; done
        span yoink "$c" "$t0" "$(now_ms)"
    }

    case $GROUP in
    # --- (a) no Secret Service on the bus ------------------------------------
    noservice)
        o=$(locked_prop)
        [[ $o != b* ]] && echo "     (no Secret Service: $o)" || echo "     (!! a Secret Service answers: $o)"
        want ply && ply_daemon_case "a:no-service" "$GOOD" 20
        if want kludge; then
            cli_case kludge "a:no-service: kludge db list refuses" 3000 nz "no Secret Service" "$KLUDGE" db list
            KLUDGE_START_REFUSAL_OK=PASS kludge_server_case "a:no-service" "$GOOD" 30
        fi
        want issei && cli_case issei "a:no-service: issei list refuses" 3000 nz "no Secret Service" "$ISSEI" list
        if want yoink; then
            IN=$YPW run_t 60 "$YOINK" init
            IN=
            ((RC == 0)) || echo "     (yoink init with no Secret Service: rc $RC: $(last "$OUT"))"
            cli_case yoink "a:no-service: yoink ls --json refuses" 5000 nz "gnome-keyring" "$YOINK" ls --json
            cli_case yoink "a:no-service: yoink store status --json" 5000 any "" "$YOINK" store status --json
        fi
        want pluck && pluck_case "a:no-service" "$GOOD" 30 "daemon store key: Closed"
        want ermine && ermine_case "a:no-service" "$GOOD" 90 closed
        if want tatami; then
            if grep -rqiE 'secret.service|org\.freedesktop\.secrets|keyring' "$P/tatami/crates"/*/src 2>/dev/null; then
                rec tatami "a:no-service" FAIL "tatami's sources name a keyring; this rehearsal has no case for it"
            else
                rec tatami "a:no-service" SKIP "n/a: tatami uses no Secret Service (no keyring in its sources)"
            fi
        fi
        ;;
    # --- (b) no display / a dead display, (c) SIGTERM on a good one -----------
    display)
        start_gkd_unlocked || echo "     (!! no unlocked keyring: $(locked_prop))"
        mint_keys
        for dv in unset "$NOBODY" "$FROZEN" "$GOOD"; do
            case $dv in
            unset) tag="b:DISPLAY unset" ;;
            "$NOBODY") tag="b:DISPLAY=$NOBODY (no server)" ;;
            "$FROZEN") tag="b:DISPLAY=$FROZEN (frozen server)" ;;
            *) tag="c:DISPLAY=$GOOD (good)" ;;
            esac
            echo "  -- $tag"
            if want ply; then
                ply_daemon_case "$tag" "$dv" 20
                ply_gui_case "$tag" "$dv"
            fi
            want tatami && tatami_case "$tag" "$dv"
            if want kludge; then
                cli_case kludge "$tag: kludge db list" 10000 0 "" disp "$dv" "$KLUDGE" db list
                kludge_server_case "$tag" "$dv" 60
            fi
            want issei && cli_case issei "$tag: issei list" 10000 0 "" disp "$dv" "$ISSEI" list
            if want yoink; then
                cli_case yoink "$tag: yoink ls --json" 10000 0 "" disp "$dv" "$YOINK" ls --json
                yoink_copy_case "$tag" "$dv"
            fi
            want pluck && pluck_case "$tag" "$dv" 30
            if want ermine; then
                ermine_case "$tag" "$dv" 90
                [[ $dv == unset ]] && cli_case ermine "$tag: ermine-cli with no ermine fails fast" 5000 nz "" disp "$dv" "$ERMINE_CLI" version
            fi
        done
        stop_gkd
        ;;
    # --- the login keyring locked: daemons start and stop, nothing waits ------
    locked)
        start_gkd_unlocked || echo "     (!! no unlocked keyring: $(locked_prop))"
        mint_keys
        stop_gkd
        [[ $(locked_prop) == "b true" ]] && echo "     (the login keyring is locked)" ||
            echo "     (!! not locked: $(locked_prop))"
        want ply && ply_daemon_case "locked" "$GOOD" 20
        want pluck && pluck_case "locked" "$GOOD" 30 "daemon store key: Closed"
        if want kludge; then
            KLUDGE_START_REFUSAL_OK=PASS kludge_server_case "locked" "$GOOD" 30
            cli_case kludge "locked: kludge db list refuses" 3000 nz "locked" "$KLUDGE" db list
        fi
        want issei && cli_case issei "locked: issei list refuses" 3000 nz "locked" "$ISSEI" list
        if want yoink; then
            cli_case yoink "locked: yoink get --copy (a program) refuses" 5000 nz "yoink store unlock" "$YOINK" get hostile-login --copy
        fi
        want ermine && ermine_case "locked" "$GOOD" 90 closed
        [[ $(locked_prop) == "b true" ]] && echo "     (still locked: nothing unlocked it)" ||
            rec all "locked: the keyring stayed locked" FAIL "$(locked_prop)"
        stop_gkd
        ;;
    # --- (e) the keyring daemon hung (SIGSTOP), its bus name still owned ------
    hung)
        start_gkd_unlocked || echo "     (!! no unlocked keyring: $(locked_prop))"
        mint_keys
        kp=$(gkd_pid)
        if [[ -z $kp ]]; then
            rec all "e: hung keyring" FAIL "no keyring daemon pid on the bus"
        else
            kill -STOP "$kp"
            echo "     (gnome-keyring-daemon $kp stopped)"
            # Every product bounds its own calls at 2-5 s: 10 s is twice the
            # longest, so a call that sits out D-Bus's own 25 s default fails.
            want ply && ply_daemon_case "e:hung keyring" "$GOOD" 10
            want kludge && cli_case kludge "e:hung keyring: kludge db list" 10000 any "" "$KLUDGE" db list
            want kludge && KLUDGE_START_REFUSAL_OK=PASS kludge_server_case "e:hung keyring" "$GOOD" 10
            want issei && cli_case issei "e:hung keyring: issei list" 10000 any "" "$ISSEI" list
            if want yoink; then
                cli_case yoink "e:hung keyring: yoink ls --json" 10000 any "" "$YOINK" ls --json
                cli_case yoink "e:hung keyring: yoink store status --json" 10000 any "" "$YOINK" store status --json
            fi
            want pluck && pluck_case "e:hung keyring" "$GOOD" 10
            want ermine && ermine_case "e:hung keyring" "$GOOD" 10 closed
            kill -CONT "$kp" 2>/dev/null
        fi
        stop_gkd
        ;;
    esac
    # Whatever of this group is left (a daemon a GUI started, a helper).
    for p in $(group_pids); do
        [[ $p == "$$" ]] && continue
        case $(cat "/proc/$p/comm" 2>/dev/null) in dbus-daemon | dbus-run-sessio | bash) continue ;; esac
        echo "     (left over: $p $(tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null | cut -c1-100); killed)"
        kill -KILL "$p" 2>/dev/null
    done
    exit 0
fi

# =============================================================================
# Outside: refuse off a container, build, run the groups, judge.
# =============================================================================
IN_CONTAINER=0 ONLY="${PRODUCTS[*]}" GROUPS_WANTED="scripts noservice display locked hung"
SKIP_BUILD=0 LOG="" ORT=/cache/ort.tgz
while (($#)); do
    case "$1" in
    --i-am-in-a-container) IN_CONTAINER=1 ;;
    --only) ONLY=${2//,/ }; shift ;;
    --groups) GROUPS_WANTED=${2//,/ }; shift ;;
    --skip-build) SKIP_BUILD=1 ;;
    --log-dir) LOG=$2; shift ;;
    --ort) ORT=$2; shift ;;
    -h | --help) sed -n '2,45p' "$SELF"; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
    esac
    shift
done
if [[ ! -e /run/.containerenv && ! -e /.dockerenv && $IN_CONTAINER == 0 ]]; then
    echo "FAIL this runs only inside a throwaway container (scripts/linux-container.sh);" \
        "--i-am-in-a-container if you are sure" >&2
    exit 2
fi
[[ $(uname -s) == Linux ]] || { echo "FAIL Linux only" >&2; exit 2; }
for v in DISPLAY DBUS_SESSION_BUS_ADDRESS; do
    [[ -z ${!v:-} ]] || { echo "FAIL $v is set: not a container of ours" >&2; exit 2; }
done
for tool in Xvfb dbus-run-session dbus-daemon gnome-keyring-daemon busctl secret-tool pgrep \
    script xdotool xprop python3 timeout cargo; do
    command -v "$tool" >/dev/null || { echo "FAIL $tool is not installed in the image" >&2; exit 2; }
done
want_p() { [[ " $ONLY " == *" $1 "* ]]; }
want_g() { [[ " $GROUPS_WANTED " == *" $1 "* ]]; }

RUN=$(mktemp -d /tmp/hostile.XXXX)
LOG=${LOG:-$RUN/logs}
mkdir -p "$LOG"
RESULTS=$LOG/results.tsv SPANS=$LOG/spans.tsv WINDOWS=$LOG/windows.log
: >"$RESULTS"
: >"$SPANS"
: >"$WINDOWS"
rec() { # product group case PASS|FAIL|SKIP detail
    local d=${5//$'\n'/ | }
    printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "${d:0:400}" >>"$RESULTS"
    printf '%-4s %-7s %-9s %s: %s\n' "$4" "$1" "$2" "$3" "${d:0:400}"
}
rev=$(cd "$ROOT" && git rev-parse --short HEAD 2>/dev/null)
[[ -z $rev && -f $ROOT/.klug-pack-manifest ]] &&
    rev="$(sed -n 's/^commit //p' "$ROOT/.klug-pack-manifest" | cut -c1-12) + $(grep -c '^[ ?MAD]' "$ROOT/.klug-pack-manifest") changed files (.klug-pack-manifest)"
echo "== rehearse-hostile-linux at ${rev:-?} in $ROOT"
echo "   container: $(cat /run/.containerenv 2>/dev/null | grep -E '^(image|name)=' | tr '\n' ' ')"
echo "   cpus $(nproc), memory $(($(cat /sys/fs/cgroup/memory.max 2>/dev/null || echo 0) / 1048576)) MB," \
    "pids.max $(cat /sys/fs/cgroup/pids.max 2>/dev/null), network: $(ls /sys/class/net | tr '\n' ' ')"
echo "   logs: $LOG"

# --- build -------------------------------------------------------------------
build() { # product secs command...
    local p=$1 secs=$2 t0=$SECONDS
    shift 2
    (cd "$P/$p" && timeout -k 10 "$secs" "$@") >>"$LOG/build-$p.log" 2>&1
    local rc=$?
    if ((rc == 0)); then
        rec "$p" build "$*" PASS "$((SECONDS - t0)) s"
    else
        rec "$p" build "$*" FAIL "rc $rc after $((SECONDS - t0)) s: $(tail -n 3 "$LOG/build-$p.log" | tr '\n' ' ' | cut -c1-300)"
    fi
    return $rc
}
if ((SKIP_BUILD == 0)); then
    echo "== build"
    # ort-sys's download, from the file shipped with the source.
    ortdir=${XDG_CACHE_HOME:-/cache/xdg}/dfbin/x86_64-unknown-linux-gnu/F88A8C1E4B4813A1CFA79AF3F35B23ADDF2F0F36E66C5CD7C88103CB9B30509D
    export XDG_CACHE_HOME=${XDG_CACHE_HOME:-/cache/xdg}
    if want_p kludge && [[ ! -d $ortdir/onnxruntime ]]; then
        mkdir -p "$ortdir" && tar -C "$ortdir" -xzf "$ORT" || echo "!! no ONNX Runtime from $ORT: kludge's build needs it"
    fi
    want_p tatami && build tatami 1800 cargo build -p tatamid -p tatami -p tatami-x11 --examples
    want_p ply && build ply 3600 cargo build --release -p ply-daemon -p ply-gui
    want_p kludge && build kludge 3600 cargo build -p kludge-core
    want_p issei && build issei 1800 cargo build
    want_p pluck && build pluck 1800 cargo build
    want_p yoink && build yoink 1800 cargo build -p yoink-desktop
    export CEF_PATH=${CEF_PATH:-/ro/cef}
    want_p ermine && build ermine 3600 cargo xtask bundle
fi

# --- the window watcher (d) ------------------------------------------------------
cat >"$RUN/xlist.py" <<'PY'
# Every window with a name or class on every Xvfb display of this container,
# children of the root and theirs: "ms display window viewable class|name".
import ctypes, os, sys, time
from ctypes import POINTER, Structure, byref, c_char_p, c_int, c_long, c_uint, c_ulong, c_void_p
X = ctypes.cdll.LoadLibrary("libX11.so.6")
ERR = ctypes.CFUNCTYPE(c_int, c_void_p, c_void_p)
ignore = ERR(lambda d, e: 0)
X.XSetErrorHandler(ignore)
X.XOpenDisplay.argtypes = [c_char_p]; X.XOpenDisplay.restype = c_void_p
X.XCloseDisplay.argtypes = [c_void_p]
X.XDefaultRootWindow.argtypes = [c_void_p]; X.XDefaultRootWindow.restype = c_ulong
X.XQueryTree.argtypes = [c_void_p, c_ulong, POINTER(c_ulong), POINTER(c_ulong), POINTER(POINTER(c_ulong)), POINTER(c_uint)]
X.XFetchName.argtypes = [c_void_p, c_ulong, POINTER(c_char_p)]
X.XFree.argtypes = [c_void_p]
class Hint(Structure):
    _fields_ = [("name", c_char_p), ("cls", c_char_p)]
X.XGetClassHint.argtypes = [c_void_p, c_ulong, POINTER(Hint)]
class Attr(Structure):
    _fields_ = [("x", c_int), ("y", c_int), ("w", c_int), ("h", c_int), ("bw", c_int), ("depth", c_int),
                ("visual", c_void_p), ("root", c_ulong), ("cls", c_int), ("bit_gravity", c_int),
                ("win_gravity", c_int), ("backing_store", c_int), ("backing_planes", c_ulong),
                ("backing_pixel", c_ulong), ("save_under", c_int), ("colormap", c_ulong),
                ("map_installed", c_int), ("map_state", c_int), ("all_event_masks", c_long),
                ("your_event_mask", c_long), ("do_not_propagate_mask", c_long),
                ("override_redirect", c_int), ("screen", c_void_p)]
X.XGetWindowAttributes.argtypes = [c_void_p, c_ulong, POINTER(Attr)]
def children(d, w):
    r, p, kids, n = c_ulong(), c_ulong(), POINTER(c_ulong)(), c_uint()
    if not X.XQueryTree(d, w, byref(r), byref(p), byref(kids), byref(n)):
        return []
    out = [kids[i] for i in range(n.value)]
    if kids:
        X.XFree(kids)
    return out
skip = set(sys.argv[1].split()) if len(sys.argv) > 1 else set()
ms = int(time.time() * 1000)
for s in sorted(os.listdir("/tmp/.X11-unix")):
    if not s.startswith("X"):
        continue
    dn = ":" + s[1:]
    if dn in skip:
        continue
    d = X.XOpenDisplay(dn.encode())
    if not d:
        continue
    root = X.XDefaultRootWindow(d)
    for top in children(d, root):
        for w in [top] + children(d, top):
            name, h, a = c_char_p(), Hint(), Attr()
            X.XFetchName(d, w, byref(name))
            has_cls = X.XGetClassHint(d, w, byref(h))
            nm = name.value.decode("utf-8", "replace") if name.value else ""
            cl = ""
            if has_cls:
                cl = "%s/%s" % ((h.name or b"").decode("utf-8", "replace"), (h.cls or b"").decode("utf-8", "replace"))
            if not nm and not cl:
                continue
            X.XGetWindowAttributes(d, w, byref(a))
            print("%d %s 0x%x %s %s|%s" % (ms, dn, w, "viewable" if a.map_state == 2 else "unmapped", cl, nm), flush=True)
    X.XCloseDisplay(d)
PY
: >"$RUN/xwatch.skip"
(while :; do
    timeout -s KILL 3 python3 -I "$RUN/xlist.py" "$(cat "$RUN/xwatch.skip" 2>/dev/null)" 2>/dev/null
    sleep 0.25
done) >>"$WINDOWS" &
WATCH=$!
PROMPT_RE='gcr|prompter|keyring|unlock|passphrase|password|authenticat|kwallet|polkit|askpass|pinentry'
# Prompt windows (viewable) as "ms display window class|name", one per sighting.
prompt_sightings() {
    awk '$4 == "viewable"' "$WINDOWS" | grep -iE "$PROMPT_RE" || true
}

# --- the product scripts, each line stamped -------------------------------------
stamp() { while IFS= read -r l; do printf '%s %s\n' "$(now_ms)" "$l"; done; }
run_script() { # product secs script args...
    local p=$1 secs=$2 t0 out=$LOG/script-$1.log
    shift 2
    echo "== $p: ${*#"$ROOT"/}"
    t0=$(now_ms)
    # Not a pipe: a service the script's bus activated may hold its stdout
    # after the script ends. The file is followed until the script exits.
    (cd "$P/$p" && exec timeout -k 10 "$secs" "$@") >"$out.raw" 2>&1 &
    local spid=$!
    tail -n +1 -s 0.2 -f --pid=$spid "$out.raw" | stamp >"$out"
    wait $spid
    local rc=$?
    local t1
    t1=$(now_ms)
    sed 's/^[0-9]* /     | /' "$out" | grep -E '^     \| (PASS|FAIL|ok |ok$|FAIL |---|ALL|inner|[0-9]+ FAILED)' | head -80
    local np nf
    np=$(grep -cE '^[0-9]+ (PASS|ok) ' "$out")
    nf=$(grep -cE '^[0-9]+ FAIL' "$out")
    local fl
    fl=$(grep -E '^[0-9]+ FAIL' "$out" | head -3 | cut -d' ' -f2- | tr '\n' ' ' | cut -c1-300)
    if ((rc == 0 && nf == 0)); then
        rec "$p" scripts "$(basename "$1")" PASS "$np checks pass, $((t1 - t0)) ms"
    elif ((rc == 124)); then
        rec "$p" scripts "$(basename "$1")" FAIL "timed out after $secs s ($np pass, $nf fail): $fl"
    else
        rec "$p" scripts "$(basename "$1")" FAIL "rc $rc, $np pass, $nf fail: $fl"
    fi
    printf '%s\t%s\t%s\t%s\t%s\n' "$p" scripts "$(basename "$1")" "$t0" "$t1" >>"$SPANS"
}
if want_g scripts; then
    want_p ply && run_script ply 900 "$P/ply/scripts/test-keyring-locked.sh" "$P/ply/target/release/plyd"
    want_p kludge && run_script kludge 900 "$P/kludge/scripts/keyring-locked.sh" "$P/kludge/target/debug/kludge"
    want_p issei && run_script issei 900 "$P/issei/scripts/keyring-locked.sh" "$P/issei/target/debug/issei"
    want_p pluck && run_script pluck 900 "$P/pluck/scripts/test-keyring-locked.sh" "$P/pluck/target/debug/pluck"
    want_p yoink && run_script yoink 900 "$P/yoink/scripts/keyring-locked-test.sh" "$P/yoink/target/debug/yoink"
    want_p ermine && run_script ermine 900 "$P/ermine/tests/keyring-locked.sh" "$P/ermine/bundle"
    want_p tatami && run_script tatami 1800 "$P/tatami/scripts/stall-x11.sh"
fi

# --- the groups of our own, each on a bus of its own ---------------------------------
GOOD=:90 FROZEN=:91
Xvfb $GOOD -screen 0 1280x800x24 -nolisten tcp >"$LOG/xvfb-good.log" 2>&1 &
XGOOD=$!
Xvfb $FROZEN -screen 0 640x480x24 -nolisten tcp >"$LOG/xvfb-frozen.log" 2>&1 &
XFROZEN=$!
for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X${GOOD#:} && -S /tmp/.X11-unix/X${FROZEN#:} ]] && break; sleep 0.1; done
echo "$FROZEN" >"$RUN/xwatch.skip"
sleep 0.5
kill -STOP $XFROZEN
cat >"$RUN/no-services.conf" <<'XML'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML
for g in noservice display locked hung; do
    want_g "$g" || continue
    echo "== group $g"
    s=$LOG/work/$g
    rm -rf "$s"
    mkdir -p "$s/home" "$s/run"
    chmod 700 "$s/run"
    conf=()
    [[ $g == noservice ]] && conf=(--config-file="$RUN/no-services.conf")
    t0=$(now_ms)
    env -i PATH="$PATH" USER="${USER:-tester}" HOME="$s/home" XDG_RUNTIME_DIR="$s/run" \
        XDG_DATA_HOME="$s/home/.local/share" XDG_CONFIG_HOME="$s/home/.config" \
        XDG_CACHE_HOME="$s/home/.cache" TERM=dumb LANG=C.UTF-8 \
        HOSTILE_INNER="$s" HOSTILE_GROUP="$g" HOSTILE_RESULTS="$RESULTS" HOSTILE_SPANS="$SPANS" \
        HOSTILE_ONLY="$ONLY" HOSTILE_GOOD_DISPLAY=$GOOD HOSTILE_FROZEN_DISPLAY=$FROZEN \
        timeout -k 10 3600 dbus-run-session "${conf[@]}" -- "$SELF" >"$LOG/group-$g.log" 2>&1 &
    gpid=$!
    tail -n +1 -s 0.2 -f --pid=$gpid "$LOG/group-$g.log"
    wait $gpid
    rc=$?
    ((rc == 0)) || rec all "$g" "the group ran to its end" FAIL "rc $rc (124 = the group hit its 1 h bound)"
    printf 'all\t%s\tgroup\t%s\t%s\n' "$g" "$t0" "$(now_ms)" >>"$SPANS"
done
kill -CONT $XFROZEN 2>/dev/null
kill $XFROZEN $XGOOD 2>/dev/null
sleep 1
kill $WATCH 2>/dev/null

# --- (d): prompt windows, attributed -------------------------------------------------
# A sighting inside a product script's run is expected only in a control
# step: the next line the script printed names the control (or the line
# before it did, less than 3 s earlier: the dialog is closed right after).
CONTROL_RE='control:|raises the unlock dialog|typed into the dialog'
prompt_sightings >"$LOG/prompt-windows.log"
echo "== (d) keyring prompt windows ($(wc -l <"$LOG/prompt-windows.log") sightings of a viewable prompt window)"
judge_script_windows() { # product
    local p=$1 out=$LOG/script-$1.log t0 t1 expected=0 unexpected=0 ex_desc="" un_desc=""
    read -r t0 t1 < <(awk -F'\t' -v p="$p" '$1 == p && $2 == "scripts" {print $4, $5}' "$SPANS" | tail -1)
    [[ -n ${t0:-} ]] || return 0
    local ms d w rest nextl prevt prevl
    while read -r ms d w rest; do
        ((ms >= t0 && ms <= t1)) || continue
        nextl=$(awk -v t="$ms" '$1 >= t {print; exit}' "$out")
        prevl=$(awk -v t="$ms" '$1 < t {l = $0} END {print l}' "$out")
        prevt=${prevl%% *}
        if grep -qE "$CONTROL_RE" <<<"$nextl" ||
            { grep -qE "$CONTROL_RE" <<<"$prevl" && ((ms - ${prevt:-0} < 3000)); }; then
            expected=$((expected + 1))
            ex_desc="$d $w ${rest#* }"
        else
            unexpected=$((unexpected + 1))
            un_desc+="$d $w ${rest#* } (before: ${nextl#* }); "
        fi
    done <"$LOG/prompt-windows.log"
    local controls
    controls=$(grep -cE "^[0-9]+ PASS .*($CONTROL_RE)" "$out")
    if ((unexpected > 0)); then
        rec "$p" scripts "d:no prompt window outside the controls" FAIL "$unexpected sightings: ${un_desc:0:300}"
    elif ((controls > 0 && expected == 0)); then
        rec "$p" scripts "d:no prompt window outside the controls" FAIL "the watcher never saw the control's dialog: it is blind, nothing proven"
    elif ((controls > 0)); then
        rec "$p" scripts "d:no prompt window outside the controls" PASS "none; the controls' dialog was seen $expected times ($ex_desc), so the watcher sees them"
    else
        rec "$p" scripts "d:no prompt window" PASS "none seen"
    fi
}
if want_g scripts; then
    for p in "${PRODUCTS[@]}"; do want_p "$p" && judge_script_windows "$p"; done
fi
for g in noservice display locked hung; do
    want_g "$g" || continue
    read -r gt0 gt1 < <(awk -F'\t' -v g="$g" '$1 == "all" && $2 == g {print $4, $5}' "$SPANS" | tail -1)
    [[ -n ${gt0:-} ]] || continue
    for p in "${PRODUCTS[@]}"; do
        want_p "$p" || continue
        awk -F'\t' -v p="$p" -v g="$g" '$1 == p && $2 == g {f = 1} END {exit !f}' "$SPANS" || continue
        hits=""
        while read -r ms d w rest; do
            ((ms >= gt0 && ms <= gt1)) || continue
            c=$(awk -F'\t' -v p="$p" -v g="$g" -v t="$ms" '$1 == p && $2 == g && t >= $4 && t <= $5 + 1000 {print $3; exit}' "$SPANS")
            [[ -n $c ]] && hits+="$d ${rest#* } during '$c'; "
        done <"$LOG/prompt-windows.log"
        if [[ -n $hits ]]; then
            rec "$p" "$g" "d:no prompt window" FAIL "${hits:0:300}"
        else
            rec "$p" "$g" "d:no prompt window" PASS "none on any display"
        fi
    done
    # A sighting in the group that no product's step covers.
    while read -r ms d w rest; do
        ((ms >= gt0 && ms <= gt1)) || continue
        c=$(awk -F'\t' -v g="$g" -v t="$ms" '$2 == g && $1 != "all" && t >= $4 && t <= $5 + 1000 {print; exit}' "$SPANS")
        [[ -z $c ]] && rec all "$g" "d:no prompt window between steps" FAIL "$d $w ${rest#* } at $ms"
    done <"$LOG/prompt-windows.log"
done
awk '{print $2, $4, $5, $6, $7, $8}' "$WINDOWS" | sort -u >"$LOG/windows-seen.txt"

# --- the table ---------------------------------------------------------------------
echo
echo "== results ($(grep -c . "$RESULTS") rows)"
printf '%-7s %-9s %-4s %s\n' product group res case
sort -t$'\t' -k1,1 -s "$RESULTS" | awk -F'\t' '{printf "%-7s %-9s %-4s %s -- %s\n", $1, $2, $4, $3, $5}'
nfail=$(awk -F'\t' '$4 == "FAIL"' "$RESULTS" | wc -l)
npass=$(awk -F'\t' '$4 == "PASS"' "$RESULTS" | wc -l)
nskip=$(awk -F'\t' '$4 == "SKIP"' "$RESULTS" | wc -l)
echo
echo "== $npass PASS, $nfail FAIL, $nskip SKIP (logs: $LOG)"
((nfail == 0))
