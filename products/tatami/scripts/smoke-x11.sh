#!/bin/sh
# End-to-end smoke test of the X11 backend in a headless server: Xvfb,
# a debug tatamid with its own socket, state and config, three `st`
# terminals, then the CLI, synthetic keys (xdotool) and app-style
# requests (the tatami-x11 xprobe example). Touches nothing of the real session.
# Needs: Xvfb, xdotool, xwininfo, xprop, st.
#   scripts/smoke-x11.sh            run the checks
#   scripts/smoke-x11.sh --keep     then leave it running (see the printed DISPLAY)
set -u
KEEP=${1:-}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT" || exit 1
cargo build -q -p tatamid -p tatami || exit 1
cargo build -q -p tatami-x11 --example xprobe || exit 1
B=$ROOT/target/debug; T=$B/tatami; P=$B/examples/xprobe
TMP=$(mktemp -d /tmp/tt-x11.XXXX)
mkdir "$TMP/cfg"
# A display nobody has (from :97 up), never the session's own: other
# builds and test servers may share the machine.
N=97; while [ -e "/tmp/.X11-unix/X$N" ] || [ -e "/tmp/.X$N-lock" ]; do N=$((N + 1)); done
export DISPLAY=:$N TATAMI_SOCK=$TMP/sock TATAMI_STATE_DIR=$TMP/state TATAMI_CONFIG=$TMP/cfg/config.toml
export RUST_LOG=${RUST_LOG:-debug}
printf '[layout]\ndefault = "h_tiles"\n[workspaces]\nnew_window = "tile"\n[info]\ncommand = "%s/scripts/sysinfo.sh"\n' "$ROOT" > "$TATAMI_CONFIG"

start() { # the X server and the daemon; a session, as far as tatamid can tell
  Xvfb $DISPLAY -screen 0 2560x720x24 >> "$TMP/xvfb.log" 2>&1 & XV=$!
  sleep 0.7
  "$B/tatamid" >> "$TMP/log" 2>&1 & TD=$!
  for _ in $(seq 1 50); do "$T" ping >/dev/null 2>&1 && break; sleep 0.1; done
}
start
PIDS=""
cleanup() { kill $PIDS 2>/dev/null; "$T" quit >/dev/null 2>&1; sleep 0.2; kill $TD $XV 2>/dev/null; }
trap cleanup EXIT
for _ in $(seq 1 50); do [ -S "$TATAMI_SOCK" ] && break; sleep 0.1; done
[ -S "$TATAMI_SOCK" ] || { echo "daemon did not start"; cat "$TMP/log"; exit 1; }
for i in 1 2 3; do st -t "term$i" -e sleep 600 2>/dev/null & PIDS="$PIDS $!"; sleep 0.4; done

FAIL=0
check() { # check <what> <got> <want>
  if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', want '$3'"; FAIL=1; fi
}
focused() { xdotool getwindowfocus getwindowname 2>/dev/null; }
status() { xprop -root WM_NAME | sed 's/.*= "\(.*\)"/\1/'; }
wid() { xdotool search --name "^$1\$" | head -1; }
mapped() { xwininfo -id "$(wid "$1")" | awk '/Map State/{print $3}'; }
geo() { xwininfo -id "$(wid "$1")" | awk '/Absolute upper-left X/{x=$NF} /Absolute upper-left Y/{y=$NF} /Width/{w=$NF} /Height/{h=$NF} /Border width/{b=$NF} END{print x, y, w, h, b}'; }
ws_of() { "$T" list-windows --all | awk -v t="$1" '$3==t{print $4}'; }
pause() { sleep 0.2; }

check "three windows tiled on one workspace" "$("$T" list-windows --all | grep -c 'ws=1')" 3
check "the newest window has the keyboard" "$(focused)" term3
check "tiles share the width" "$(geo term1)" "8 8 839 700 2"
# Left to the server, the root's pointer is an X here (Xvfb) and none at
# all on Xorg 21 under 1.7.2; the window manager sets the arrow, as dwm does.
xdotool mousemove 2 2; pause
check "the pointer over the bare root is the arrow" "$("$P" cursor | cut -d' ' -f2-4)" "10x16 hot 1,1"

xdotool key alt+h; pause
check "alt+h focuses left" "$(focused)" term2
xdotool key alt+r; pause
check "alt+r enters the resize mode" "$(status)" "[1] RESIZE"
xdotool key l; pause; xdotool key Escape; pause
check "a mode key resizes" "$([ "$(geo term2 | cut -d' ' -f3)" -gt 839 ] && echo wider)" wider
check "Escape leaves the mode" "$(status)" "[1]"

xdotool key alt+shift+2; pause
check "alt+shift+2 moves the window and follows it" "$(ws_of term2) $(status)" "ws=2 [2]"
check "windows of the other workspace are unmapped" "$(mapped term1) $(mapped term3)" "IsUnMapped IsUnMapped"
xdotool key alt+1; pause
check "alt+1 brings workspace 1 back" "$(mapped term1) $(mapped term2)" "IsViewable IsUnMapped"

xdotool mousemove 100 300 click 1; pause
check "a click focuses" "$(focused)" term1
"$P" activate "$(wid term2)"; pause
check "an activation request switches workspace" "$(focused) $(status)" "term2 [2]"
xdotool key alt+1; pause
"$P" steal thief "$(wid term1)" >/dev/null
check "a window that took the keyboard itself and hid gives it back" "$(focused)" term1

"$P" fullscreen "$(wid term3)" on; pause
check "an app's fullscreen fills the monitor, no border" "$(geo term3)" "0 0 2560 720 0"
"$P" fullscreen "$(wid term3)" off; pause
check "and leaving it puts the tile back" "$(geo term3 | cut -d' ' -f5)" 2

xdotool key alt+i; sleep 0.6
check "alt+i takes the keyboard for the info sheet" "$(xdotool key x; pause; focused)" term3
"$T" move-node-to-workspace 3; pause
# As an install does: a new file at the daemon's path, the old one deleted
# under it (`/proc/<pid>/exe` then says "(deleted)").
cp "$B/tatamid" "$B/.tatamid.new" && mv -f "$B/.tatamid.new" "$B/tatamid"
"$T" hot-swap >/dev/null; sleep 1.2
check "hot swap keeps the pid (exec) and says ok" "$(kill -0 $TD && echo $TD) $(cut -d' ' -f1 "$TMP/swap-status")" "$TD ok"
N0=$(grep -c "config reloaded" "$TMP/log"); "$T" reload-config >/dev/null; sleep 1
check "a reload does not set off another" "$(($(grep -c "config reloaded" "$TMP/log") - N0))" 1
check "and the layout, hidden windows included" "$(ws_of term3) $(mapped term3)" "ws=3 IsUnMapped"
xdotool key alt+h; pause
check "keys still work after it" "$(focused)" term1
"$T" exec-and-forget "sleep 0.1"; sleep 0.4
check "a launched program leaves no zombie" "$(ps -o stat= --ppid $TD | grep -c Z)" 0

"$T" layout floating; pause
set -- $(geo term1); X0=$1; Y0=$2; W0=$3; H0=$4
drag() { # drag <button> <dx> <dy>: with the leader held, from inside term1
  xdotool mousemove $((X0 + 50)) $((Y0 + 50)); xdotool keydown alt mousedown "$1"
  xdotool mousemove_relative -- "$2" "$3"; pause; xdotool mouseup "$1" keyup alt; sleep 0.4
}
drag 1 60 40
check "leader + left drag moves a floating window" "$(geo term1 | cut -d' ' -f1-4)" "$((X0 + 60)) $((Y0 + 40)) $W0 $H0"
X0=$((X0 + 60)); Y0=$((Y0 + 40))
drag 3 -80 -30
check "leader + right drag resizes it" "$(geo term1 | cut -d' ' -f1-4)" "$X0 $Y0 $((W0 - 80)) $((H0 - 30))"
"$T" layout tiling; pause
set -- $(geo term1); XT=$1; X0=$1; Y0=$2
drag 1 60 40
check "a dragged tile snaps back" "$(geo term1 | cut -d' ' -f1)" "$XT"

# The X server crashes and takes every window with it. The next session
# starts the same programs and puts each where it was.
sleep 1.3
{ kill -9 $XV; wait $XV; } 2>/dev/null; wait $TD 2>/dev/null
check "the daemon goes down with the X server, as a failure" "$?" 1
start; sleep 2.5
check "a crash is restored: the programs are started again" "$("$T" list-windows --all | wc -l)" 3
check "and their windows are back on their workspaces" "$(ws_of term1) $(ws_of term2) $(ws_of term3)" "ws=1 ws=2 ws=3"
# A quit that was asked for ends the session and brings nothing back.
sleep 1.3
"$T" quit >/dev/null; wait $TD 2>/dev/null; kill $XV; wait $XV 2>/dev/null
start; sleep 1.5
check "a quit is not a crash: nothing is started again" "$("$T" list-windows --all | wc -l)" 0

# 1.5.0's no overlap, from the size hints: a window whose minimum is more
# than half the monitor gets it from the first layout, and its neighbour
# shrinks instead of being covered.
L0=$(wc -l < "$TMP/log")
st -t term4 -e sleep 600 2>/dev/null & PIDS="$PIDS $!"; sleep 0.4
"$P" window wide 1600 & PIDS="$PIDS $!"; sleep 0.6
set -- $(geo term4); AX=$1; AW=$(($3 + 2 * $5))
set -- $(geo wide); BX=$1; BW=$(($3 + 2 * $5)); BIW=$3
check "a window gets the minimum in its size hints" "$BIW" 1600
check "and its neighbour shrinks: no overlap" "$([ $((AX + AW)) -le "$BX" ] || [ $((BX + BW)) -le "$AX" ] && echo apart)" apart
check "the minimum is planned for, not learned" "$(tail -n +$((L0 + 1)) "$TMP/log" | grep -c "refuses its frame")" 0

if [ "$KEEP" = "--keep" ]; then
  echo "running on DISPLAY=$DISPLAY, socket $TATAMI_SOCK, log $TMP/log; Ctrl-C to stop"
  wait $TD
fi
grep -iE " (WARN|ERROR) " "$TMP/log" | grep -v "X connection lost" | head -20
echo "log: $TMP/log"
exit $FAIL
