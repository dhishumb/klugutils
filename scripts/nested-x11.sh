#!/bin/sh
# A tatami session in a window: Xephyr (one monitor: it has no RandR 1.5) and
# a debug tatamid with its own socket and state, using your real config.
# For trying the X11 backend by hand without leaving the current session.
#
# Click into the window and press Ctrl+Shift so it takes the keyboard
# (the host window manager otherwise keeps its own chords); Ctrl+Shift
# again gives it back. Closing the window ends the session.
#
#   scripts/nested-x11.sh [WIDTHxHEIGHT]     default 2560x1200
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SIZE=${1:-2560x1200}
DIR=${XDG_RUNTIME_DIR:-/tmp}/tatami-nested
mkdir -p "$DIR/state"
cargo build --manifest-path "$ROOT/Cargo.toml" -p tatamid -p tatami
N=1; while [ -e "/tmp/.X11-unix/X$N" ]; do N=$((N + 1)); done
Xephyr ":$N" -screen "$SIZE" -title "tatami (Ctrl+Shift takes the keyboard)" >"$DIR/xephyr.log" 2>&1 &
XE=$!
trap 'kill $XE 2>/dev/null' EXIT
export DISPLAY=":$N" TATAMI_SOCK="$DIR/sock" TATAMI_STATE_DIR="$DIR/state"
export PATH="$ROOT/target/debug:$PATH"
i=0; until xset q >/dev/null 2>&1; do i=$((i + 1)); [ $i -lt 50 ] || exit 1; sleep 0.1; done
[ -x ~/.fehbg ] && ~/.fehbg >/dev/null 2>&1 || true
echo "nested session on DISPLAY=$DISPLAY; drive it with: TATAMI_SOCK=$TATAMI_SOCK tatami ..."
while ! tatamid >>"$DIR/log" 2>&1; do kill -0 $XE 2>/dev/null || exit 0; sleep 0.5; done
