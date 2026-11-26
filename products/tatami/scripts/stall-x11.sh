#!/bin/sh
# A main thread that hangs must not take the keyboard or the pointer with
# it, and a stop signal must still stop the daemon. Headless (Xvfb), with
# its own socket, state and config, and a copy of the binaries, like
# smoke-x11.sh. The hang is a real one: the next hot swap's
# `tatamid --version` is a script that sleeps a minute, which the main
# thread waits on until it is killed (CHILD_TIMEOUT, 5 s). Checks:
#
#   - with the resize mode holding the whole keyboard, keys reach the app
#     within about a second of the hang (the watchdog's budget), and once
#     the main thread is back the mode has the keyboard again;
#   - a click into a window during the hang (its button grab freezes the
#     pointer until answered) reaches the window within about a second,
#     a later one at once;
#   - the hang ends at the child's timeout, not when the child does;
#   - SIGTERM during the hang ends the daemon within about 2 s, exit 0; a
#     second SIGTERM at once; on an idle daemon it is a clean quit.
#
# Prints every measured time. Needs: Xvfb, xdotool, xprop, GNU date.
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT" || exit 1
cargo build -q -p tatamid -p tatami || exit 1
cargo build -q -p tatami-x11 --example xprobe || exit 1
B=${CARGO_TARGET_DIR:-$ROOT/target}/debug; P=$B/examples/xprobe
TMP=$(mktemp -d /tmp/tt-stall.XXXX)
mkdir "$TMP/cfg" "$TMP/bin"
cp "$B/tatamid" "$B/tatami" "$TMP/bin/"
cp "$B/tatamid" "$TMP/tatamid.real"
T=$TMP/bin/tatami
N=97; while [ -e "/tmp/.X11-unix/X$N" ] || [ -e "/tmp/.X$N-lock" ]; do N=$((N + 1)); done
export DISPLAY=:$N TATAMI_SOCK=$TMP/sock TATAMI_STATE_DIR=$TMP/state TATAMI_CONFIG=$TMP/cfg/config.toml
export RUST_LOG=${RUST_LOG:-info}
printf '[layout]\ndefault = "h_tiles"\n' > "$TATAMI_CONFIG"

Xvfb $DISPLAY -screen 0 1280x720x24 >> "$TMP/xvfb.log" 2>&1 & XV=$!
sleep 0.7
TD=""; PR=""
start() {
  cp "$TMP/tatamid.real" "$TMP/bin/.tatamid.new" && mv -f "$TMP/bin/.tatamid.new" "$TMP/bin/tatamid"
  "$TMP/bin/tatamid" >> "$TMP/log" 2>&1 & TD=$!
  for _ in $(seq 1 50); do "$T" ping >/dev/null 2>&1 && return; sleep 0.1; done
  echo "daemon did not start"; cat "$TMP/log"; exit 1
}
cleanup() { kill $PR $TD 2>/dev/null; sleep 0.2; kill $XV 2>/dev/null; }
trap cleanup EXIT
start
"$P" record rec "$TMP/events" & PR=$!
sleep 0.8

FAIL=0
check() { # check <what> <got> <want>
  if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; FAIL=1; fi
}
within() { # within <what> <ms> <limit>
  if [ -n "$2" ] && [ "$2" -le "$3" ]; then echo "ok    $1: $2 ms (limit $3)"; else echo "FAIL  $1: '${2:-never}' ms (limit $3)"; FAIL=1; fi
}
ms() { date +%s%3N; }
status() { xprop -root WM_NAME | sed 's/.*= "\(.*\)"/\1/'; }
focused() { xdotool getwindowfocus getwindowname 2>/dev/null; }
# The time of the first <key|button> the app got at or after <ms>.
first() { awk -v k="$1" -v t="$2" '$1 == k && $3 >= t { print $3; exit }' "$TMP/events" 2>/dev/null; }
# The next hot swap's `tatamid --version` hangs for a minute.
hang() {
  printf '#!/bin/sh\nsleep 60\n' > "$TMP/bin/.tatamid.new"
  chmod 755 "$TMP/bin/.tatamid.new" && mv -f "$TMP/bin/.tatamid.new" "$TMP/bin/tatamid"
}
# Until the daemon answers again; prints when.
until_back() { for _ in $(seq 1 100); do "$T" ping >/dev/null 2>&1 && { ms; return; }; sleep 0.1; done; }

check "the app has the keyboard" "$(focused)" rec
xdotool mousemove 640 360

# --- the keyboard, while a mode holds all of it ---------------------------
xdotool key alt+r; sleep 0.3
check "alt+r: the resize mode" "$(status)" "[1] RESIZE"
t=$(ms); xdotool key x; sleep 0.3
check "the mode has the keyboard: a key does not reach the app" "$(first key "$t")" ""
hang
T0=$(ms); "$T" hot-swap >/dev/null
K=""
for _ in $(seq 1 80); do
  xdotool key a; sleep 0.05
  K=$(first key "$T0"); [ -n "$K" ] && break
done
within "a key reaches the app during the hang" "$([ -n "$K" ] && echo $((K - T0)))" 1500
B0=$(until_back)
within "the hang ends at the child's timeout" "$([ -n "$B0" ] && echo $((B0 - T0)))" 7000
grep -q "main loop stuck for" "$TMP/log" && echo "ok    the watchdog said so" || { echo "FAIL  no watchdog line in the log"; FAIL=1; }
check "and the hot swap failed, the old daemon serving" "$(cut -d' ' -f1 "$TMP/swap-status" 2>/dev/null)" failed
sleep 0.2
check "after it, the mode is still on" "$(status)" "[1] RESIZE"
t=$(ms); xdotool key x; sleep 0.3
check "and has the keyboard again" "$(first key "$t")" ""
xdotool key Escape; sleep 0.3
check "Escape leaves the mode" "$(status)" "[1]"
t=$(ms); xdotool key x; sleep 0.3
check "and keys go to the app again" "$([ -n "$(first key "$t")" ] && echo yes)" yes

# --- the pointer: a click freezes it until answered -----------------------
hang
ENDED=$(grep -c "hot swap failed" "$TMP/log")
T1=$(ms); "$T" hot-swap >/dev/null; sleep 0.2
C0=$(ms); xdotool click 1
C=""; for _ in $(seq 1 80); do C=$(first button "$C0"); [ -n "$C" ] && break; sleep 0.05; done
within "a click during the hang reaches the window (from the click)" "$([ -n "$C" ] && echo $((C - C0)))" 1500
echo "      (from the start of the hang: $([ -n "$C" ] && echo $((C - T1))) ms)"
sleep 0.3
C1=$(ms); xdotool click 1
C=""; for _ in $(seq 1 40); do C=$(first button "$C1"); [ -n "$C" ] && break; sleep 0.02; done
within "a later click in the same hang" "$([ -n "$C" ] && echo $((C - C1)))" 300
check "(the hang was still on)" "$(grep -c "hot swap failed" "$TMP/log")" "$ENDED"
until_back >/dev/null
C2=$(ms); xdotool click 1; sleep 0.3
C=$(first button "$C2")
within "a click after it" "$([ -n "$C" ] && echo $((C - C2)))" 300
check "nothing is left dragging or grabbed: keys go to the app" \
  "$(t=$(ms); xdotool key y; sleep 0.3; [ -n "$(first key "$t")" ] && echo yes)" yes

# --- a stop signal during the hang ----------------------------------------
hang
"$T" hot-swap >/dev/null; sleep 0.3
S0=$(ms); kill -TERM $TD
E=""; for _ in $(seq 1 200); do kill -0 $TD 2>/dev/null || { E=$(ms); break; }; sleep 0.05; done
wait $TD 2>/dev/null; RC=$?
within "SIGTERM during the hang ends the daemon" "$([ -n "$E" ] && echo $((E - S0)))" 3000
check "with exit 0, a stop that was asked for" "$RC" 0
grep -q "did not take it up within 2 s" "$TMP/log" && echo "ok    and says why" || { echo "FAIL  no reason in the log"; FAIL=1; }
check "it leaves the clean-quit mark" "$([ -e "$TATAMI_STATE_DIR/clean-quit" ] && echo yes)" yes
rm -f "$TATAMI_STATE_DIR/clean-quit"

start
hang
"$T" hot-swap >/dev/null; sleep 0.3
S0=$(ms); kill -TERM $TD; sleep 0.1; kill -TERM $TD
E=""; for _ in $(seq 1 200); do kill -0 $TD 2>/dev/null || { E=$(ms); break; }; sleep 0.02; done
wait $TD 2>/dev/null
within "a second SIGTERM ends it at once" "$([ -n "$E" ] && echo $((E - S0)))" 800

start
L0=$(wc -l < "$TMP/log")
S0=$(ms); kill -TERM $TD
E=""; for _ in $(seq 1 200); do kill -0 $TD 2>/dev/null || { E=$(ms); break; }; sleep 0.02; done
wait $TD 2>/dev/null; RC=$?
within "SIGTERM on an idle daemon" "$([ -n "$E" ] && echo $((E - S0)))" 1500
check "is a clean quit" "$RC $(tail -n +$((L0 + 1)) "$TMP/log" | grep -c 'shutting down: quit requested') $(tail -n +$((L0 + 1)) "$TMP/log" | grep -c 'exiting without saving')" "0 1 0"

echo "log: $TMP/log"
exit $FAIL
