#!/usr/bin/env bash
# Headless smoke test of a Linux bundle, driven over RPC with ermine-cli (no key events, so
# no window manager). A release gate, run by hand on megabox:
#
#   cargo xtask bundle && tests/smoke.sh [BUNDLE_DIR]      # default: bundle/
#   SMOKE_DISPLAY=:98 tests/smoke.sh                       # when :99 is taken
#   SMOKE_PLY_BIN=DIR tests/smoke.sh                       # DIR has ply and plyd: also
#                                                          # :config-edit in a Ply tab
#
# Starts its own Xvfb and a fresh ERMINE_DIR, prints PASS/FAIL per check and exits non-zero
# on any failure (with the tail of Ermine's log).
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
bundle=${1:-$root/bundle}
if [[ ! -x $bundle/ermine || ! -x $bundle/ermine-cli ]]; then
    echo "FAIL no ermine + ermine-cli in $bundle (run cargo xtask bundle)"
    exit 1
fi
bundle=$(cd "$bundle" && pwd)
display=${SMOKE_DISPLAY:-:99}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -n1)

work=$(mktemp -d)
log=$work/ermine.log
failures=0
ermine_pid=
xvfb_pid=
events_pid=
# The test pages server runs until the end (cleanup stops it): it used to be stopped after
# the per-site JavaScript checks, so a later check on a 127.0.0.1 page got Chromium's
# connection-refused page (and CEF's "Timeout of new browser info response" in the log).
pages_pid=
https_pid=
clip_pid=
loopback_pid=

pass() { echo "PASS $*"; }
fail() {
    echo "FAIL $*"
    failures=$((failures + 1))
}
# Every RPC call is bounded: a hung browser fails the check instead of the job's timeout.
cli() { timeout 20 "$bundle/ermine-cli" "$@"; }
# retry SECONDS COMMAND...: run COMMAND every 0.5 s until it succeeds or time runs out.
retry() {
    local deadline=$((SECONDS + $1))
    shift
    until "$@"; do
        ((SECONDS >= deadline)) && return 1
        sleep 0.5
    done
}

cleanup() {
    [[ -n $events_pid ]] && kill "$events_pid" 2>/dev/null
    [[ -n $pages_pid ]] && kill "$pages_pid" 2>/dev/null
    [[ -n $https_pid ]] && kill "$https_pid" 2>/dev/null
    [[ -n $clip_pid ]] && kill "$clip_pid" 2>/dev/null
    [[ -n $loopback_pid ]] && kill "$loopback_pid" 2>/dev/null
    [[ -n $ermine_pid ]] && kill "$ermine_pid" 2>/dev/null
    [[ -n $xvfb_pid ]] && kill "$xvfb_pid" 2>/dev/null
    if ((failures > 0)) && [[ -f $log ]]; then
        echo "--- last 80 lines of $log"
        tail -n 80 "$log"
    fi
    rm -rf "$work"
}
trap cleanup EXIT

# --- display
if [[ -e /tmp/.X11-unix/X${display#:} || -e /tmp/.X${display#:}-lock ]]; then
    fail "display $display is in use (set SMOKE_DISPLAY)"
    exit 1
fi
Xvfb "$display" -screen 0 1600x1000x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
xvfb_pid=$!
if retry 10 test -S "/tmp/.X11-unix/X${display#:}" && kill -0 "$xvfb_pid" 2>/dev/null; then
    pass "Xvfb $display"
else
    fail "Xvfb $display did not start"
    cat "$work/xvfb.log"
    exit 1
fi

# The chrome (egui on wgpu) presents through Mesa's software Vulkan (lavapipe; Ubuntu
# mesa-vulkan-drivers, Arch vulkan-swrast) when it is installed, else through Mesa's GL on
# EGL's X11 platform (`Gfx::new` passes the display handle). Both are verified here;
# `VK_DRIVER_FILES=/nonexistent tests/smoke.sh` forces the GL path.
export DISPLAY=$display
export ERMINE_DIR=$work/home ERMINE_FOREGROUND=1
# Info level: the startup warnings checked below, and a useful log tail on failure.
export RUST_LOG=${RUST_LOG:-ermine=info,ermine::upgrade=debug}
# Names 1.0.0 removed (`removed::REMOVED`), in every spelling: the config must still load
# (`tabs.wrap` applies), the old values go nowhere, and each name warns "removed in 1.0.0".
mkdir -p "$ERMINE_DIR"
# No phishing list downloads (content.safety.lists) but where a check asks for one. Since
# 2.0.0 a Hunspell dictionary is downloaded only for a language named in
# spellcheck.languages, so the spell check names en-US.
cat >"$ERMINE_DIR/config.toml" <<'TOML'
"content.safety.lists" = []
"window.single" = false
"spellcheck.languages" = ["en-US"]
"auth.netrc" = false
"tabs.layout" = "tile"
"tabs.wrap" = false
[content.cookies]
persist_session = ["*://*.okta.com/*"]
[bindings.normal]
",z" = "tile-zoom"
TOML
unset ERMINE_RPC_SOCKET
# The encrypted store (store.db) needs a key, and CI has no Secret Service (megabox's is the
# user's): the debug build's scratch override supplies one (never honoured for ~/.ermine,
# nor by a release build). A plain history.sqlite as 1.x left it, fake visits, is moved in
# at start.
export ERMINE_TEST_KEY=${ERMINE_TEST_KEY:-$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')}
# Since 3.6.0 Ermine keeps Chromium's cookie key in the Secret Service on Linux
# (--password-store=gnome-libsecret); the test instances take Chromium's fixed key instead
# (--password-store=basic), so a smoke run adds no item to the session's Secret Service.
export ERMINE_TEST_MOCK_KEYCHAIN=1
python3 -I -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.executescript("CREATE TABLE History (url TEXT NOT NULL, title TEXT NOT NULL, atime INTEGER NOT NULL, redirect BOOLEAN NOT NULL);"
                 "CREATE TABLE CompletionHistory (url TEXT PRIMARY KEY, title TEXT NOT NULL, last_atime INTEGER NOT NULL);")
for i in range(3):
    db.execute("INSERT INTO History VALUES (?, ?, ?, 0)", ("https://smoke-fake.invalid/%d" % i, "Smoke fake %d" % i, 1700000000 + i))
    db.execute("INSERT INTO CompletionHistory VALUES (?, ?, ?)", ("https://smoke-fake.invalid/%d" % i, "Smoke fake %d" % i, 1700000000 + i))
db.commit()' "$ERMINE_DIR/history.sqlite"

# --- ermine --check-config, before CEF: the config above lists all four removed names and
# exits 1; an empty home directory exits 0.
out=$(timeout 20 "$bundle/ermine" --check-config 2>&1)
status=$?
if ((status == 1)) && [[ $out == *"removed: auth.netrc was removed in 1.0.0; use auth.netrc.enabled"* &&
    $out == *"removed: content.cookies.persist_session was removed in 1.0.0; use auth.cookies.persist_session"* &&
    $out == *"removed: tabs.layout was removed in 1.0.0; use panes.layout"* &&
    $out == *'removed: [bindings.normal] ",z" = "tile-zoom": tile-zoom was removed in 1.0.0; use pane-promote'* &&
    $out == *"4 problems in config.toml"* ]]; then
    pass "--check-config lists the removed names (exit 1)"
else
    fail "--check-config on the removed names: exit $status, output: $out"
fi
mkdir -p "$work/empty"
out=$(ERMINE_DIR=$work/empty timeout 20 "$bundle/ermine" --check-config 2>&1)
status=$?
if ((status == 0)) && [[ $out == *"nothing to check"* ]]; then
    pass "--check-config on an empty home directory (exit 0)"
else
    fail "--check-config on an empty home directory: exit $status, output: $out"
fi

# --- start; the scheduled quit is a safety net should `:quit` below never arrive. Chromium's
# fake camera and microphone stand in for devices (not its fake UI, which would bypass the
# permission prompt under test). The test pages' port is chosen here so the HTTPS upgrade
# check can map a public-looking name onto it: `*.ermine-test.com` is the pages server
# over http, and over https a listener that notes each connection and closes it.
pages_port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -c 'import socket
s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(8)
print(s.getsockname()[1], flush=True)
while True:
    c, _ = s.accept(); print("attempt", flush=True); c.close()' >"$work/https.log" 2>&1 &
https_pid=$!
retry 5 test -s "$work/https.log"
https_port=$(head -n1 "$work/https.log")
# ERMINE_EXTRAS_IDLE_SECS: the bundled ermine-extras exits after 6 s unused, not 10 min.
ERMINE_EXTRAS_IDLE_SECS=6 "$bundle/ermine" --use-fake-device-for-media-stream \
    "--host-resolver-rules=MAP *.ermine-test.com:80 127.0.0.1:$pages_port, MAP *.ermine-test.com:443 127.0.0.1:$https_port" \
    about:blank ':later 180000 quit' >"$log" 2>&1 &
ermine_pid=$!

start=$SECONDS
if retry 60 cli version >/dev/null 2>&1; then
    pass "rpc socket answers after $((SECONDS - start)) s"
else
    fail "rpc socket did not answer within 60 s"
    exit 1
fi

out=$(cli version)
chromium_re='\(chromium ([0-9]+)\.([0-9]+)\.([0-9]+)\.([0-9]+),'
if [[ $out == "ermine $version "* && $out == *"protocol 1)"* && $out =~ $chromium_re &&
    ${BASH_REMATCH[3]} != 0 ]]; then
    pass "version: $out"
else
    fail "version: expected ermine $version, a full chromium version, protocol 1; got: $out"
fi

# Commands need CEF up and the first tab open (`-32001` until then).
tab_count() { cli tabs 2>/dev/null | grep -c 'id:'; }
has_tabs() { [[ $(tab_count) -ge "$1" ]]; }
tab_count_is() { [[ $(tab_count) -eq "$1" ]]; }
if retry 60 has_tabs 1; then
    pass "first tab open after $((SECONDS - start)) s"
else
    fail "no tab after 60 s"
    exit 1
fi

# --- the store: the plain history moved into an encrypted store.db at start, gone itself
store_json=$(timeout 20 "$bundle/ermine" store status --json 2>&1)
store_head=$(head -c 15 "$ERMINE_DIR/store.db" 2>/dev/null)
if [[ -s $ERMINE_DIR/store.db && $store_head != "SQLite format 3" && ! -e $ERMINE_DIR/history.sqlite &&
    $store_json == *'"encrypted":true'* && $store_json == *'"history_visits":3'* && $store_json == *'"key":"ok"'* ]]; then
    pass "store: history.sqlite moved into the encrypted store.db ($(grep -o '"cipher":"[^"]*"' <<<"$store_json"))"
else
    fail "store: head '$store_head', history.sqlite $([[ -e $ERMINE_DIR/history.sqlite ]] && echo left || echo gone), status $store_json"
fi
# Before it moved the plain files in, the start kept them, encrypted, as store.db.pre-VERSION
# (0600); RPC `version` says the store is open (what install.sh checks after an upgrade).
backup=$(compgen -G "$ERMINE_DIR/store.db.pre-*" | head -n 1)
backup_mode=$(stat -c %a "$backup" 2>/dev/null)
store_rpc=$(cli --json call version 2>/dev/null | grep -o '"store":{[^}]*}')
if [[ -n $backup && $(head -c 15 "$backup") != "SQLite format 3" && $backup_mode == 600 &&
    $store_rpc == *'"state":"open"'* ]]; then
    pass "store: $(basename "$backup") kept before the migration (encrypted, $backup_mode); rpc $store_rpc"
else
    fail "store: backup '${backup:-none}' mode '$backup_mode', rpc '$store_rpc'"
fi
cli ":open -t ermine://history" >/dev/null
history_links() { [[ $(cli eval "document.querySelectorAll('a[href^=\"https://smoke-fake.invalid/\"]').length" 2>/dev/null) == 3 ]]; }
if retry 15 history_links; then
    pass "ermine://history lists the 3 moved visits"
else
    fail "ermine://history: $(cli eval 'document.body.innerText.slice(0, 300)' 2>&1)"
fi
cli :tab-close >/dev/null
retry 10 tab_count_is 1 || fail "closing ermine://history left $(tab_count) tabs"

# --- the bundled ermine-extras runs only while it is used (`extras.enabled`,
# `ermine_core::ondemand`): from the bundle's ermine-extras.json its commands are
# placeholders and `<Space>o` is bound to `:jump` from the start, with no process; the
# first `:jump` starts it and runs once it registered; after ERMINE_EXTRAS_IDLE_SECS (6 s
# here) without an invocation it exits and the placeholders and the key stay.
extras_bound() { [[ $(cli ':bind <Space>o' 2>/dev/null) == *"bound to 'jump'"* ]]; }
extras_pid() { pgrep -P "$ermine_pid" -f ermine-extras | tr '\n' ' '; }
extras_running() { [[ -n $(extras_pid) ]]; }
extras_gone() { [[ -z $(extras_pid) ]]; }
current_index() { cli current 2>/dev/null | awk '{print $2}'; }
current_is() { [[ $(current_index) == "$1" ]]; }
if [[ ! -x $bundle/ermine-extras || ! -s $bundle/ermine-extras.json ]]; then
    fail "no ermine-extras or no ermine-extras.json in $bundle"
elif extras_bound && extras_gone; then
    pass "ermine-extras: <Space>o bound to jump before first use, no process"
else
    fail "ermine-extras before first use: $(cli ':bind <Space>o' 2>&1); pid '$(extras_pid)'"
fi
cli ':open -t about:blank' >/dev/null
retry 10 tab_count_is 2
if cli ':jump t1' >/dev/null && retry 10 current_is 1 && extras_running; then
    pass "ermine-extras: the first :jump t1 started it (pid $(extras_pid)) and focused tab 1"
else
    fail "ermine-extras: first :jump t1: current tab $(current_index), pid '$(extras_pid)'"
fi
if retry 20 extras_gone && extras_bound && cli ':jump t2' >/dev/null && retry 10 current_is 2 &&
    extras_running; then
    pass "ermine-extras: gone when idle, <Space>o still bound, :jump t2 started it again"
else
    fail "ermine-extras after idle: pid '$(extras_pid)', $(cli ':bind <Space>o' 2>&1), current tab $(current_index)"
fi
cli :tab-close >/dev/null
retry 10 tab_count_is 1 || fail "closing the :jump tab left $(tab_count) tabs"

# --- tabs and an ermine:// page
if cli :open -t ermine://version && retry 10 has_tabs 2 && [[ $(tab_count) -eq 2 ]]; then
    pass "open -t: 2 tabs"
else
    fail "open -t: expected 2 tabs, got: $(cli tabs)"
fi

page_loaded() { [[ -n $(cli eval 'document.title' 2>/dev/null) ]]; }
if retry 15 page_loaded; then
    pass "eval document.title on $(cli current | awk '{print $6}'): $(cli eval 'document.title')"
else
    fail "eval document.title: empty or error; current: $(cli current)"
fi
if [[ $(cli eval "document.body.innerText.includes('$version')") == true ]]; then
    pass "ermine://version shows $version"
else
    fail "ermine://version does not show $version"
fi

# --- Chromium's sandbox and site isolation: the startup line looks at the renderers
# themselves (Linux: nested PID namespace + seccomp-bpf in /proc/PID/status).
sandbox_line() { grep -m1 -oE 'sandbox: [a-z]+ \(.*\), site isolation: [a-z]+ \(.*\)' "$log"; }
if retry 35 sandbox_line >/dev/null && [[ $(sandbox_line) == 'sandbox: on ('*'), site isolation: on ('* ]]; then
    pass "startup: $(sandbox_line)"
else
    fail "startup sandbox line: expected sandbox: on, site isolation: on; got: $(sandbox_line)"
fi

# --- panes: a tab owns its panes (dwm: master left, stack right). Widths tell them apart:
# the focused pane's innerWidth is the whole tab alone or zoomed, the master column's share
# when it is the master, the rest when it is in the stack.
width() { cli eval 'innerWidth' 2>/dev/null; }
width_is() { [[ $(width) == "$1" ]]; }
width_below() { local w; w=$(width) && [[ -n $w ]] && ((w < $1)); }
width_not() { local w; w=$(width) && [[ -n $w && $w != "$1" ]]; }
# The renderer learns a pane's new size after the resize, so a read right after a layout
# change can see an in-between width on a slow machine (CI read the master's 658 px as the
# new stack pane's). settled_width waits until two reads a second apart agree.
settled_width() {
    local a b deadline=$((SECONDS + 10))
    a=$(width)
    while ((SECONDS < deadline)); do
        sleep 1
        b=$(width)
        [[ -n $b && $a == "$b" ]] && break
        a=$b
    done
    echo "$b"
}
full=$(width)
if cli :pane-new ermine://version && retry 10 width_below "$full" && [[ $(tab_count) -eq 2 ]]; then
    stack=$(settled_width)
    pass ":pane-new: still 2 tabs, focused pane in the stack ($stack of $full px)"
else
    fail ":pane-new: expected 2 tabs and a narrower pane; tabs: $(cli tabs); width $(width) of $full"
fi
cli :pane-focus left
retry 5 width_not "$stack"
master=$(settled_width)
if [[ -n $master && -n ${stack:-} ]] && ((master > stack && master < full)); then
    pass ":pane-focus left: the master ($master px)"
else
    fail ":pane-focus left: expected a width between ${stack:-?} and $full, got $master"
fi
# panes.borders false drops the 3 px gap: Tab::rects with gap 0 makes the master column
# round(full * panes.ratio) wide (0.55 by default) instead of round((full - 3) * 0.55).
edge=$(awk -v w="$full" 'BEGIN { printf "%d", int(w * 0.55 + 0.5) }')
if cli :set -t panes.borders false && retry 5 width_is "$edge" && [[ $(settled_width) == "$edge" ]] &&
    ((edge > master)); then
    pass "panes.borders false: the master is $edge px edge to edge (was $master)"
else
    fail "panes.borders false: expected $edge px (> $master), got $(width)"
fi
if cli :set -t panes.borders true && retry 5 width_is "$master" && [[ $(settled_width) == "$master" ]]; then
    pass "panes.borders true: the master is $master px again"
else
    fail "panes.borders true: expected $master px, got $(width)"
fi
if cli :pane-zoom && retry 5 width_is "$full"; then
    pass ":pane-zoom: the focused pane fills the tab ($full px)"
else
    fail ":pane-zoom: expected $full px, got $(width)"
fi
if cli :pane-zoom && retry 5 width_is "$master"; then
    pass ":pane-zoom again: tiled ($master px)"
else
    fail ":pane-zoom again: expected $master px, got $(width)"
fi
# A stray `pane-masters +` cannot stack two side-by-side panes; an explicit 2 can, the message
# names the way back, and pane-reset is that way.
out=$(cli ':pane-masters +' 2>&1)
if [[ $out == *"Still 1 master pane: one more needs 3 panes, this tab has 2"* ]] && width_is "$master"; then
    pass ":pane-masters + with two panes: refused, still side by side"
else
    fail ":pane-masters + with two panes: '$out', width $(width) (expected $master)"
fi
out=$(cli ':pane-masters 2' 2>&1)
if retry 5 width_is "$full" && [[ $out == *"2 master panes (every pane, stacked in one column). <Space>d for fewer. <Space>0 resets the layout"* ]]; then
    pass ":pane-masters 2: both panes in one column, the message names the way back"
else
    fail ":pane-masters 2: '$out', width $(width) (expected $full)"
fi
out=$(cli :pane-reset 2>&1)
if retry 5 width_is "$master" && [[ $out == *"Layout reset: tile, 1 master pane, master share 0.55"* ]]; then
    pass ":pane-reset: side by side again ($master px)"
else
    fail ":pane-reset: '$out', width $(width) (expected $master)"
fi
# pane-fullscreen: the pane alone, the bars gone (the page grows taller), and all of it back.
height() { cli eval 'innerHeight' 2>/dev/null; }
height_is() { [[ $(height) == "$1" ]]; }
height_above() { local h; h=$(height) && [[ -n $h ]] && ((h > $1)); }
tiled_h=$(height)
if cli :pane-fullscreen && retry 5 height_above "$tiled_h" && width_not "$master"; then
    pass ":pane-fullscreen: the pane is alone and taller than with the bars ($(height) > $tiled_h px)"
else
    fail ":pane-fullscreen: expected more than $tiled_h px high and not $master wide, got $(width)x$(height)"
fi
if cli :pane-fullscreen && retry 5 width_is "$master" && retry 5 height_is "$tiled_h"; then
    pass ":pane-fullscreen again: tiled with the bars ($master x $tiled_h px)"
else
    fail ":pane-fullscreen again: expected $master x $tiled_h, got $(width)x$(height)"
fi
# Without a window manager the X focus follows the pointer, so on the way back either pane
# may be the focused one: tiled is the point (a narrower pane, the bars' height).
if cli :pane-fullscreen && retry 5 height_above "$tiled_h" && cli :tab-prev && cli :tab-next &&
    retry 5 height_is "$tiled_h" && retry 5 width_below "$full"; then
    pass ":pane-fullscreen ends with a tab switch: tiled with the bars on return"
else
    fail ":pane-fullscreen after a tab switch: expected tiled and $tiled_h px high, got $(width)x$(height)"
fi
cli :pane-focus left
retry 5 width_is "$master"
if cli :pane-break && retry 5 has_tabs 3 && retry 5 width_is "$full"; then
    pass ":pane-break: 3 tabs, the pane alone in its tab"
else
    fail ":pane-break: expected 3 tabs and $full px; tabs: $(cli tabs); width $(width)"
fi
if cli :pane-move 2 && retry 5 tab_count_is 2 && retry 5 width_is "$stack"; then
    pass ":pane-move 2: back in tab 2, at the bottom of the stack"
else
    fail ":pane-move 2: expected 2 tabs and $stack px; tabs: $(cli tabs); width $(width)"
fi
if cli :open -t ermine://version && retry 10 has_tabs 3 && cli :tab-merge 2 &&
    [[ $(tab_count) -eq 2 ]] && retry 5 width_is "$master"; then
    pass ":tab-merge 2: 2 tabs, the current pane is the master of three"
else
    fail ":tab-merge 2: expected 2 tabs and $master px; tabs: $(cli tabs); width $(width)"
fi
cli :pane-close && cli :pane-close
if [[ $(tab_count) -eq 2 ]] && retry 5 width_is "$full"; then
    pass ":pane-close twice: one pane left in the tab"
else
    fail ":pane-close: expected 2 tabs and $full px; tabs: $(cli tabs); width $(width)"
fi
if cli :pane-close && retry 5 has_tabs 1 && [[ $(tab_count) -eq 1 ]]; then
    pass ":pane-close on the last pane closed the tab"
else
    fail ":pane-close on the last pane: expected 1 tab, got: $(cli tabs)"
fi

# A command 1.0.0 removed does not run: it is an error that names the replacement, and the
# focus stays in the stack.
cli :pane-new ermine://version >/dev/null && retry 10 width_below "$full"
err=$(cli :tile-focus left 2>&1 >/dev/null)
code=$?
if ((code != 0)) && [[ $err == *'tile-focus was removed in 1.0.0; use pane-focus'* ]] &&
    sleep 1 && width_is "$stack"; then
    pass ":tile-focus left: exit $code, ${err#ermine-cli: }"
else
    fail ":tile-focus left: exit $code, stderr: $err, width $(width) (stack $stack)"
fi
cli :pane-close >/dev/null

# --- panes over RPC: a tab has an id of its own, and so has a pane (kept across a
# discard). An event subscriber (the Python SDK) records what the browser announces.
pyj() { python3 -I -B -c 'import json, sys; v = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"; }
jcli() { cli --json "$@" 2>/dev/null; }
events=$work/events.jsonl
python3 -I -B - "$root/sdks/python" >"$events" 2>"$work/events.err" <<'PY' &
import json, sys
sys.path.insert(0, sys.argv[1])
import ermine
e = ermine.connect()
def record(kind):
    def handler(data):
        print(json.dumps({"type": kind, "data": data}, sort_keys=True), flush=True)
    return handler
for kind in ("pane.opened", "pane.closed", "pane.focused", "tab.opened", "tab.closed"):
    e.on(kind)(record(kind))
print(json.dumps({"type": "ready"}), flush=True)
e.wait()
PY
events_pid=$!
# event TYPE PYTHON-CONDITION-ON-d: wait for a recorded event whose data matches.
event() {
    retry 5 python3 -I -B -c '
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    d = m.get("data")
    if m["type"] == sys.argv[2] and eval(sys.argv[3]):
        sys.exit(0)
sys.exit(1)' "$events" "$1" "$2"
}
if retry 10 grep -q '"ready"' "$events"; then
    pass "event subscriber (Python SDK) connected"
else
    fail "event subscriber did not start: $(cat "$work/events.err")"
fi

tab=$(jcli current | pyj 'v["id"]')
pane0=$(jcli current | pyj 'v["panes"][0]["id"]')
count=$(jcli current | pyj 'v["pane_count"]')
if [[ -n $tab && -n $pane0 && $count == 1 ]]; then
    pass "tab.current: tab id $tab, one pane (id $pane0)"
else
    fail "tab.current: expected a tab id and one pane, got: $(jcli current)"
fi
p1=$(jcli pane-open ermine://version | pyj 'v["id"]')
if [[ -n $p1 && $(jcli panes | pyj '[p["id"] for p in v if p["focused"]]') == "[$p1]" &&
    $(jcli current | pyj '(v["id"], v["pane_count"])') == "($tab, 2)" ]] &&
    cli tabs | grep -q ' 2p '; then
    pass "pane.open: pane $p1 in tab $tab, focused; ermine-cli tabs shows 2p"
else
    fail "pane.open: expected 2 panes in tab $tab with $p1 focused; panes: $(cli panes); tabs: $(cli tabs)"
fi
if event pane.opened "d == {'tab': $tab, 'pane': $p1}"; then
    pass "event pane.opened {tab: $tab, pane: $p1}"
else
    fail "event pane.opened {tab: $tab, pane: $p1} missing: $(cat "$events")"
fi
new=$(jcli pane-move "$p1" new | pyj 'v["id"]')
if [[ -n $new && $new != "$tab" && $(tab_count) -eq 2 &&
    $(jcli panes id:"$new" | pyj '[p["id"] for p in v]') == "[$p1]" ]] &&
    event tab.opened "d['id'] == $new"; then
    pass "pane.move to new: tab $new holds pane $p1 (tab.opened seen)"
else
    fail "pane.move new: got tab ${new:-?}; tabs: $(cli tabs)"
fi
if [[ $(jcli pane-move "$p1" id:"$tab" | pyj 'v["id"]') == "$tab" && $(tab_count) -eq 1 ]] &&
    event tab.closed "d == {'id': $new}"; then
    pass "pane.move back into tab $tab: 1 tab, tab.closed {id: $new}"
else
    fail "pane.move back: tabs: $(cli tabs); events: $(tail -n 3 "$events")"
fi
if cli pane-focus "$pane0" && [[ $(jcli panes | pyj '[p["id"] for p in v if p["focused"]]') == "[$pane0]" ]] &&
    event pane.focused "d == {'tab': $tab, 'pane': $pane0}"; then
    pass "pane.focus $pane0: focused, pane.focused seen"
else
    fail "pane.focus $pane0: panes: $(cli panes)"
fi
# A pane id where a tab id is expected (what a tab id was up to 0.28) is an error since 1.0.0.
if [[ $p1 != "$tab" ]]; then
    err=$(cli call tab.focus "{\"id\": $p1}" 2>&1 >/dev/null)
    code=$?
    if ((code == 1)) && [[ $err == *"no tab with id $p1"* &&
        $(jcli call js.eval "{\"code\": \"location.href\", \"pane\": $p1}") == '"ermine://version/"' ]]; then
        pass "a pane id ($p1) as a tab id: exit $code, ${err#ermine-cli: }; js.eval {pane} runs in that pane"
    else
        fail "pane id $p1 as tab id: exit $code, stderr: $err; eval: $(jcli call js.eval "{\"code\": \"location.href\", \"pane\": $p1}")"
    fi
else
    fail "pane id $p1 equals the tab id: cannot test that it is refused"
fi
if [[ $(jcli call pane.layout '{"layout": "monocle"}' | pyj 'v["layout"]') == monocle &&
    $(jcli call pane.layout '{"layout": "tile"}' | pyj 'v["layout"]') == tile ]]; then
    pass "pane.layout monocle, then tile"
else
    fail "pane.layout: $(jcli call pane.layout '{"layout": "toggle"}')"
fi
# ermine://tabs lists the panes under their tab, as links that focus them.
p2=$(jcli pane-open ermine://tabs | pyj 'v["id"]')
links() { jcli call js.eval "{\"code\": \"document.querySelectorAll('tr.pane a[href^=\\\"ermine://tabs/do?\\\"]').length\", \"pane\": $p2}"; }
links_are() { [[ $(links) == "$1" ]]; }
focused_is() { [[ $(jcli panes | pyj '[p["id"] for p in v if p["focused"]]') == "[$1]" ]]; }
if retry 10 links_are 3; then
    jcli call js.eval "{\"code\": \"document.querySelectorAll('tr.pane a')[0].click()\", \"pane\": $p2}" >/dev/null
    if retry 5 focused_is "$pane0"; then
        pass "ermine://tabs: 3 pane rows under tab 1; following 1.1 focused pane $pane0"
    else
        fail "ermine://tabs: following 1.1 did not focus $pane0: $(cli panes)"
    fi
else
    fail "ermine://tabs: expected 3 pane links, got $(links)"
fi
# The focus moves at once and stays: CEF's late report that 1.1 got the focus (it trails
# the command by some 30 ms on the GL path) is not a click that takes it back (the 1.11.0
# flake). Staying is checked after that report's time is up.
if cli :tab-select 1.3 && focused_is "$p2" && sleep 0.6 && focused_is "$p2"; then
    pass ":tab-select 1.3 focused pane $p2, and it stayed"
else
    fail ":tab-select 1.3: $(cli panes)"
fi
# Both in one command line: CEF reports both focus changes after the line ran, and the
# report for 1.1 used to focus it again for a moment (two more pane.focused events).
focus_events() { grep -c '"type": "pane.focused"' "$events"; }
before=$(focus_events)
if cli ':tab-select 1.1 ;; tab-select 1.3' && sleep 0.6 && focused_is "$p2" &&
    (($(focus_events) - before == 2)); then
    pass ":tab-select 1.1 ;; tab-select 1.3: pane $p2 focused, 2 pane.focused events"
else
    fail ":tab-select 1.1 ;; tab-select 1.3: $(($(focus_events) - before)) pane.focused events; $(cli panes)"
fi
if [[ $(jcli pane-close "$p2" | pyj 'v["closed"]') == True && $(jcli pane-close "$p1" | pyj 'v["closed"]') == True &&
    $(jcli panes | pyj 'len(v)') == 1 ]] && event pane.closed "d == {'tab': $tab, 'pane': $p1}"; then
    pass "pane.close $p2 and $p1: one pane left, pane.closed seen"
else
    fail "pane.close: panes: $(cli panes); events: $(tail -n 3 "$events")"
fi
kill "$events_pid" 2>/dev/null
wait "$events_pid" 2>/dev/null
events_pid=

# --- 3.6.0: the Linux pane chords are Ctrl+Alt (Alt is dwm's MODKEY); Ctrl+Alt+1..9 are
# left to the window manager; Ctrl+Alt+p is the panes group, not print.
out=$(cli :bind '<Ctrl-Alt-h>' 2>&1)
alt_out=$(cli :bind '<Alt-h>' 2>&1)
digit_out=$(cli :bind '<Ctrl-Alt-1>' 2>&1)
if [[ $out == *"'pane-focus left'"* && $alt_out != *pane-focus* && $digit_out != *tab-focus* ]]; then
    pass ":bind <Ctrl-Alt-h>: $out; <Alt-h> and <Ctrl-Alt-1> unbound"
else
    fail ":bind <Ctrl-Alt-h>: expected pane-focus left, got: $out; <Alt-h>: $alt_out; <Ctrl-Alt-1>: $digit_out"
fi
pane_count_is() { [[ $(jcli panes | pyj 'len(v)') == "$1" ]]; }
if command -v xdotool >/dev/null; then
    xdotool key --delay 80 ctrl+alt+d
    if retry 10 pane_count_is 2; then
        xdotool key --delay 80 ctrl+alt+p x
        if retry 10 pane_count_is 1; then
            pass "keys: Ctrl+Alt+d opened a pane, Ctrl+Alt+p x closed it"
        else
            fail "keys: Ctrl+Alt+p x left $(jcli panes | pyj 'len(v)') panes"
        fi
    else
        fail "keys: Ctrl+Alt+d: $(jcli panes | pyj 'len(v)') panes; $(grep -a 'definitive match\|Ctrl' "$log" | tail -n 3)"
    fi
else
    fail "keys: no xdotool to press Ctrl+Alt+d with"
fi
if sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -q 'switch: --password-store=basic'; then
    pass "a test instance keeps cookies under Chromium's fixed key (--password-store=basic)"
else
    fail "--password-store: $(grep -a 'password-store' "$log" | head -n 2)"
fi

# --- prompt.ask kind text with items (the Python SDK's pick): the answer is the text typed
# or accepted, plus the index of the item it names (null for other text).
# pick_answer TEXT: open the prompt from the SDK, accept TEXT, print [answer, index].
pick_answer() {
    python3 -I -B - "$root/sdks/python" >"$work/pick.out" 2>"$work/pick.err" <<'PY' &
import json, sys
sys.path.insert(0, sys.argv[1])
import ermine
e = ermine.connect()
items = ["alpha", {"text": "beta", "desc": "second", "extra": "B"}, "gamma"]
print(json.dumps(e.pick("Pick", items)), flush=True)
PY
    local pid=$!
    # :prompt-accept is refused until the prompt is up.
    if ! retry 10 cli :prompt-accept "$1" >/dev/null 2>&1; then
        cli :mode-leave >/dev/null 2>&1
    fi
    wait "$pid"
    cat "$work/pick.out"
}
out=$(pick_answer beta)
if [[ $out == '["beta", 1]' ]]; then
    pass "prompt.ask text with items: beta is item 1"
else
    fail "prompt.ask text with items: expected [\"beta\", 1], got: $out $(cat "$work/pick.err")"
fi
out=$(pick_answer zeta)
if [[ $out == '["zeta", null]' ]]; then
    pass "prompt.ask text with items: other text has index null"
else
    fail "prompt.ask text with items: expected [\"zeta\", null], got: $out $(cat "$work/pick.err")"
fi

# --- removed names: config.toml still loaded, the old values went nowhere, each name
# warned at startup, and :set / config.get refuse them with the same sentence
out=$(cli get tabs.wrap)
if [[ $out == 'tabs.wrap = false' ]]; then
    pass "config.toml with removed names still applies the rest: $out"
else
    fail "config.toml with removed names: expected tabs.wrap = false, got: $out"
fi
out=$(cli get auth.netrc.enabled)
cookies=$(cli get auth.cookies.persist_session)
if [[ $out == 'auth.netrc.enabled = true' && $cookies != *okta* ]]; then
    pass "removed names do not apply: $out, ${cookies//$'\n'/ }"
else
    fail "removed names applied: $out; $cookies"
fi
for w in 'auth.netrc was removed in 1.0.0; use auth.netrc.enabled' \
    'content.cookies.persist_session was removed in 1.0.0; use auth.cookies.persist_session' \
    'tabs.layout was removed in 1.0.0; use panes.layout' \
    'tile-zoom was removed in 1.0.0; use pane-promote'; do
    if grep -qF "$w" "$log"; then
        pass "startup warning: $w"
    else
        fail "startup warning missing: $w"
    fi
done
err=$(cli :set auth.netrc true 2>&1 >/dev/null)
code=$?
out=$(cli get auth.netrc.enabled)
if ((code != 0)) && [[ $err == *'auth.netrc was removed in 1.0.0; use auth.netrc.enabled'* &&
    $out == 'auth.netrc.enabled = true' ]]; then
    pass ":set auth.netrc true: exit $code, ${err#ermine-cli: }"
else
    fail ":set auth.netrc true: exit $code, stderr: $err; then: $out"
fi
err=$(cli get tabs.layout 2>&1 >/dev/null)
code=$?
if ((code != 0)) && [[ $err == *'tabs.layout was removed in 1.0.0; use panes.layout'* ]]; then
    pass "config.get tabs.layout: exit $code, ${err#ermine-cli: }"
else
    fail "config.get tabs.layout: exit $code, stderr: $err"
fi
# A qutebrowser setting Ermine accepts but ignores says so (ermine_core::support).
out=$(cli :set -t tabs.favicons.show never 2>&1)
if [[ $out == *'tabs.favicons.show is accepted for qutebrowser compatibility but has no effect in Ermine'* ]]; then
    pass ":set tabs.favicons.show warns: ${out#warning: }"
else
    fail ":set tabs.favicons.show: expected the no-effect warning, got: $out"
fi

# --- hints on local test pages (tools/testpages): shadow DOM, a portal menu, a modal
# dialog, a scroll-locked page. Served offline on the free port chosen at the start.
python3 -I "$root/tools/testpages/serve.py" "$pages_port" >"$work/pages.log" 2>&1 &
pages_pid=$!
pages=http://127.0.0.1:$pages_port
labels_js='Array.from(document.querySelectorAll("[data-ermine-hint]")).filter(s => s.style.display !== "none").length'
open_page() {
    cli ":open $pages/$1" >/dev/null
    retry 15 eval_is "location.pathname === '/$1' && document.readyState === 'complete'" true
}
eval_is() { [[ $(cli eval "$1" 2>/dev/null) == "$2" ]]; }
hint_count() {
    cli ":hint $*" >/dev/null
    retry 5 eval_is "$labels_js > 0" true
    cli eval "$labels_js"
}
if retry 10 curl -sf -o /dev/null "$pages/index.html"; then
    pass "test pages served on $pages"
else
    fail "test page server did not start: $(cat "$work/pages.log")"
fi

open_page shadow.html
n=$(hint_count)
cli :mode-leave >/dev/null 2>&1
if [[ $n == 8 ]]; then
    pass "shadow DOM: 8 hints (1 light DOM button + 7 elements in two shadow roots)"
else
    fail "shadow DOM: expected 8 hints, got $n"
fi

open_page portal.html
cli :click-element id open >/dev/null
if retry 5 eval_is '!!document.querySelector(".backdrop")' true; then
    n=$(hint_count)
    if [[ $n == 4 ]]; then
        pass "portal menu: 4 hints, all on the menu (page behind it aria-hidden)"
    else
        fail "portal menu: expected 4 hints, got $n"
    fi
    cli :hint-follow a >/dev/null 2>&1
    if retry 5 eval_is 'window.__log.includes("item:Profile")' true; then
        pass "portal menu: hint a clicked Profile"
    else
        fail "portal menu: hint a did not click Profile: $(cli eval 'JSON.stringify(window.__log)')"
    fi
else
    fail "portal menu: click-element did not open the menu"
fi

open_page dialog.html
cli :click-element id open >/dev/null
if retry 5 eval_is 'document.getElementById("dlg").open' true; then
    n=$(hint_count)
    top=$(cli eval 'document.getElementById("ermine-hints").matches(":popover-open")')
    cli :mode-leave >/dev/null 2>&1
    if [[ $n == 6 && $top == true ]]; then
        pass "modal dialog: 6 hints, all in the dialog, label layer in the top layer"
    else
        fail "modal dialog: expected 6 hints in the top layer, got $n (top layer: $top)"
    fi
else
    fail "modal dialog: click-element did not open the dialog"
fi

open_page scroll.html
cli :scroll-page 0 1 >/dev/null
if retry 5 eval_is 'document.getElementById("content").scrollTop > 0' true; then
    pass "scroll-page scrolls the content div of an overflow:hidden page"
else
    fail "scroll-page: content div did not scroll"
fi

# --- find in page: `:/TEXT` runs `search` (command-accept's prefix rule, through
# command.run), the answer waits for CEF's find result; caret mode starts on the match.
open_page search.html
out=$(cli ':/needle' 2>&1)
if [[ $out == 'match 1 of 4' ]]; then
    pass "/needle: match 1 of 4 (smart case: Needle counts)"
else
    fail "/needle: expected 'match 1 of 4', got: $out"
fi
out=$(cli ':search-next' 2>&1)
if [[ $out == 'match 2 of 4' ]]; then
    pass "search-next: match 2 of 4"
else
    fail "search-next: expected 'match 2 of 4', got: $out"
fi
out=$(cli ':/Needle' 2>&1)
if [[ $out == 'match 1 of 1' ]]; then
    pass "/Needle: match 1 of 1 (smart case: a capital matches case)"
else
    fail "/Needle: expected 'match 1 of 1', got: $out"
fi
out=$(cli ':/nothere' 2>&1)
code=$?
if [[ $code != 0 && $out == *"Text 'nothere' not found on page!"* ]]; then
    pass "/nothere: Text 'nothere' not found on page! (exit $code)"
else
    fail "/nothere: exit $code, got: $out"
fi
cli ':/needle' >/dev/null
cli ':mode-enter caret' >/dev/null
if retry 5 eval_is 'String(getSelection())' 'needle'; then
    pass "caret mode after /needle starts selecting the match"
else
    fail "caret mode after /needle: selection $(cli eval 'String(getSelection())')"
fi
# yanked_count N: how many "N chars yanked" messages the log has; yanked_more N BEFORE:
# more than BEFORE (a function, so `retry` counts again each time).
yanked_count() { grep -cE "(^|[^0-9])$1 chars yanked to clipboard" "$log"; }
yanked_more() { (($(yanked_count "$1") > $2)); }
yanked=$(yanked_count 6)
cli ':yank selection' >/dev/null
# The log, not the clipboard: without a clipboard manager (Xvfb) X11 drops the text as soon
# as arboard's handle goes, so it cannot be read back here.
if retry 5 eval_is 'String(getSelection())' '' && retry 5 yanked_more 6 "$yanked"; then
    pass "yank selection in caret mode: 6 chars yanked to clipboard, caret mode left"
else
    fail "yank selection: no '6 chars yanked' message or the selection stayed"
fi

# --- caret mode where the text is: a web component's open shadow root, a same-origin
# frame, a frame nested in one, and a cross-site frame (a renderer of its own, reached
# through its DevTools session). A click on each element's centre lands on a line of its
# text; caret mode starts there, `0` `v` `e` `e` selects the line's first two words in that
# document (each frame reports its selection and whether the caret is drawn in it), and
# `yank selection` copies them. A search match in the cross-site frame starts caret mode
# there too.
open_page caret-frames.html
retry 15 eval_is '["same", "nested", "cross"].every(k => window.results[k])' true
caret_check() { # caret_check ID WHERE TEXT: WHERE is `top` (the page) or a frame's name
    local id=$1 where=$2 want=$3 n=${#3} before sel_js caret_js c
    if [[ $where == top ]]; then
        sel_js='String(getSelection())'
        caret_js='!!document.getElementById("ermine-caret")'
    else
        sel_js="window.results.$where.sel"
        caret_js="window.results.$where.caret"
    fi
    before=$(yanked_count "$n")
    cli :click-element id "$id" >/dev/null
    # The click is a DevTools mouse event: wait for the frame to have the focus.
    [[ $where == top ]] || retry 5 eval_is 'document.activeElement.id' "$id"
    cli ':mode-enter caret' >/dev/null
    for c in move-to-start-of-line selection-toggle move-to-end-of-word move-to-end-of-word; do
        cli ":$c" >/dev/null
    done
    if ! retry 5 eval_is "$sel_js" "$want" || ! eval_is "$caret_js" true; then
        fail "caret mode in #$id: selection '$(cli eval "$sel_js")', caret drawn: $(cli eval "$caret_js")"
        cli :mode-leave >/dev/null 2>&1
        return
    fi
    cli ':yank selection' >/dev/null
    if retry 5 yanked_more "$n" "$before"; then
        pass "caret mode in #$id ($4): '$want' selected, caret drawn there, $n chars yanked"
    else
        fail "caret mode in #$id: no '$n chars yanked' message"
        cli :mode-leave >/dev/null 2>&1
    fi
}
caret_check card top "Shadow text" "a shadow root"
caret_check same same "same frame" "a same-origin frame"
caret_check nest nested "nested frame" "a frame nested in a same-origin frame"
caret_check cross cross "cross frame" "a cross-site frame"
before=$(yanked_count 16)
cli :click-element id top >/dev/null
cli ':/cross frame' >/dev/null
cli ':mode-enter caret' >/dev/null
cli :move-to-end-of-word >/dev/null
if retry 5 eval_is 'window.results.cross.sel' 'cross frame golf' && cli ':yank selection' >/dev/null &&
    retry 5 yanked_more 16 "$before"; then
    pass "caret mode after /cross frame starts on the match in the cross-site frame; e extends it, 16 chars yanked"
else
    fail "caret mode after a search into the cross-site frame: $(cli eval 'JSON.stringify(window.results.cross)')"
    cli :mode-leave >/dev/null 2>&1
fi
# The localhost frame's renderer goes with its frame (the page stays in the back-forward
# cache): the tab discarding check below counts a localhost renderer.
cli eval 'document.getElementById("cross").remove()' >/dev/null

# --- keyboard access to frames (tools/testpages/frame-nav.html: a same-origin frame, a
# frame of another site, a same-origin frame with one of another site nested in it, and a
# tiny, a display:none and a visibility:hidden frame, which are skipped). `frame-focus`
# walks the four in document order and back to the page, naming each one's host; `j`
# scrolls the focused frame and not the page; hints reach the links of the frames of other
# sites, a followed one navigates inside its frame and `F` opens the right URL; `gI`
# focuses the field of the focused frame and insert mode follows; a frame that hangs
# leaves hints to the page within FRAME_WAIT.
# frame_message N TEXT: a statusbar line with TEXT came after log line N (the frame
# commands answer after the page did, so command.run returns before their message).
frame_message() { tail -n +$(($1 + 1)) "$log" | grep -q "$2"; }
log_lines() { wc -l <"$log"; }
fnav_is() { eval_is "window.results && window.results.$1 && window.results.$1.$2" "$3"; }
fnav_js() { cli eval "JSON.stringify([scrollY, window.results.same.scrollY, window.results.cross.scrollY])"; }
open_page frame-nav.html
retry 15 eval_is '["same", "cross", "outer", "nested", "tiny", "hidden", "invisible"].every(k => window.results[k])' true
seen=""
for want in "Frame 1/4: 127.0.0.1:$pages_port@same" "Frame 2/4: localhost:$pages_port@cross" \
    "Frame 3/4: 127.0.0.1:$pages_port@outer" "Frame 4/4: localhost:$pages_port@outer" \
    "Main document focused@"; do
    n=$(log_lines)
    cli :frame-focus >/dev/null
    if retry 5 frame_message "$n" "${want%@*}" && retry 5 eval_is 'document.activeElement.id' "${want#*@}"; then
        seen="$seen|${want%@*}"
    else
        seen="$seen|MISSING ${want%@*} (active: $(cli eval 'document.activeElement.id'))"
    fi
done
if [[ $seen != *MISSING* ]]; then
    pass "frame-focus: same, cross, outer, nested (tiny and hidden frames skipped), then the page"
else
    fail "frame-focus: $seen"
fi
n=$(log_lines)
cli :frame-focus prev >/dev/null
if retry 5 frame_message "$n" "Frame 4/4: localhost" && retry 5 eval_is 'window.results.outer.active' 'inner'; then
    pass "frame-focus prev from the page: the last frame (nested in #outer)"
else
    fail "frame-focus prev: $(cli eval 'JSON.stringify(window.results.outer)')"
fi
cli ':frame-focus main' >/dev/null
for which in same cross; do
    cli ':frame-focus main' >/dev/null
    [[ $which == cross ]] && cli :frame-focus >/dev/null
    cli :frame-focus >/dev/null
    retry 5 eval_is 'document.activeElement.id' "$which"
    cli ':scroll down' >/dev/null
    cli ':scroll down' >/dev/null
    if retry 5 eval_is "window.results.$which.scrollY === 80 && scrollY === 0" true; then
        pass "j in the focused frame ($which) scrolls it, not the page"
    else
        fail "j in the focused frame ($which): [page, same, cross] scrollY $(fnav_js)"
    fi
    cli ':scroll-to-perc 0' >/dev/null
done
cli ':frame-focus main' >/dev/null
cli ':scroll down' >/dev/null
if retry 5 eval_is "scrollY === 40 && window.results.cross.scrollY === 0" true; then
    pass "j after frame-focus main scrolls the page again"
else
    fail "j after frame-focus main: [page, same, cross] scrollY $(fnav_js)"
fi
cli ':scroll-to-perc 0' >/dev/null
# The labels inside #cross (LABELS_IN cross): those of the frame's own elements.
labels_in() {
    cli eval "(() => { const r = document.getElementById('$1').getBoundingClientRect();
        return Array.from(document.querySelectorAll('[data-ermine-hint]')).filter(s => {
            const b = s.getBoundingClientRect();
            return s.style.display !== 'none' && b.left >= r.left && b.top >= r.top &&
                b.left < r.right && b.top < r.bottom; }).map(s => s.textContent).join(' '); })()"
}
n=$(hint_count links)
cross_labels=$(labels_in cross)
if [[ $n == 13 && $(wc -w <<<"$cross_labels") == 3 ]]; then
    pass "hints: 13 links (the page's 1, 3 in each of the four frames, of other sites too; none from the hidden frames)"
else
    fail "hints: expected 13 links with 3 in #cross, got $n (#cross: $cross_labels)"
fi
cli ":hint-follow ${cross_labels%% *}" >/dev/null
if retry 5 fnav_is cross landed 1 && eval_is 'location.pathname' '/frame-nav.html'; then
    pass "hints: following a link of the frame of another site navigates inside that frame"
else
    fail "hints: follow in #cross: $(cli eval 'JSON.stringify(window.results.cross)')"
fi
cli ':hint links tab' >/dev/null
retry 5 eval_is "$labels_js > 0" true
outer_labels=$(labels_in outer)
# #outer's labels: its own three links, then those of the frame nested in it.
nested=$(awk '{print $5}' <<<"$outer_labels")
cli ":hint-follow $nested" >/dev/null
nested_tab() { cli tabs | grep -qF "localhost:$pages_port/frame-page.html?name=nested&landed=2"; }
if retry 10 nested_tab; then
    pass "hints: F on a link of a frame nested in a frame opens its URL in a new tab"
else
    fail "hints: F in the nested frame (label ${nested:-none} of '$outer_labels'): tabs $(cli tabs)"
fi
nested_at=$(cli tabs | grep -n 'name=nested' | cut -d: -f1 | head -n1)
[[ -n $nested_at ]] && cli ":cmd-run-with-count $nested_at tab-close" >/dev/null 2>&1
fmodes=$work/frame-nav-modes.txt
: >"$fmodes"
timeout 60 "$bundle/ermine-cli" events mode.entered mode.left >>"$fmodes" 2>&1 &
fmodes_pid=$!
sleep 0.5
cli ':frame-focus main' >/dev/null
cli :frame-focus >/dev/null
cli :frame-focus >/dev/null
# Where the two frame-focus went, for the failure message (a second one sent while the
# first was on its way once read the old focus and went to #same too).
retry 5 eval_is 'document.activeElement.id' cross
ff_at=$(cli eval 'document.activeElement.id')
cli :focus-input >/dev/null
if retry 5 fnav_is cross active field && retry 5 grep -q '"mode":"insert"' "$fmodes"; then
    cli ':insert-text typed' >/dev/null
    if retry 5 fnav_is cross value typed; then
        pass "gI in the focused frame of another site focuses its field, insert mode follows, insert-text types there"
    else
        fail "insert-text in the frame: $(cli eval 'JSON.stringify(window.results.cross)')"
    fi
else
    fail "gI in the focused frame (frame-focus reached '$ff_at'): $(cli eval 'JSON.stringify(window.results.cross)'); modes: $(tr '\n' ' ' <"$fmodes")"
fi
cli :mode-leave >/dev/null 2>&1
kill "$fmodes_pid" 2>/dev/null
cli ':frame-focus main' >/dev/null
# `]f ]f gI` sent back to back, nothing waited for between them, while a tab loads in the
# background in the frames' renderer: each frame-focus goes when the one before it has
# moved the focus, and gI after both (`FocusMoves`); without the turns the second read the
# focus where it had been and both went to #same (20 of 20 runs).
cli eval 'document.getElementById("cross").contentWindow.postMessage({blur: true}, "*")' >/dev/null
retry 5 fnav_is cross active body
cli ":open -b http://localhost:$pages_port/frame-page.html?name=bg" >/dev/null
cli :frame-focus >/dev/null
cli :frame-focus >/dev/null
cli :focus-input >/dev/null
if retry 5 fnav_is cross active field; then
    pass "]f ]f gI back to back: the second frame-focus reaches #cross, gI focuses its field"
else
    fail "]f ]f gI back to back: #same $(cli eval 'JSON.stringify(window.results.same)'), #cross $(cli eval 'JSON.stringify(window.results.cross)')"
fi
cli :mode-leave >/dev/null 2>&1
cli ':frame-focus main' >/dev/null
bg_at=$(cli tabs | grep -n 'name=bg' | cut -d: -f1 | head -n1)
[[ -n $bg_at ]] && cli ":cmd-run-with-count $bg_at tab-close" >/dev/null 2>&1
# A hung frame (its renderer busy for 3 s; every frame of localhost shares it) holds hints
# up by FRAME_WAIT at most: the page's own 7 links are labelled at once.
cli eval 'document.getElementById("cross").contentWindow.postMessage({hang: 3000}, "*")' >/dev/null
sleep 0.3
start_ms=$(date +%s%3N)
cli ':hint links' >/dev/null
retry 5 eval_is "$labels_js > 0" true
took=$(($(date +%s%3N) - start_ms))
n=$(cli eval "$labels_js")
cli :mode-leave >/dev/null 2>&1
if [[ $n == 7 ]] && ((took < 1500)); then
    pass "hints with a hung frame of another site: the page's 7 labels after $took ms"
else
    fail "hints with a hung frame: $n labels after $took ms"
fi
sleep 3
# --- Ermine's page code runs in an isolated world (`shell/world.rs`): after the hints,
# frame-focus, scrolling, gI and insert-text above, the page's world has no global it did
# not make itself (frame-nav.html noted its globals first), none named like Ermine, and its
# frame elements carry no property; the clipboard guard's functions look like the
# browser's own.
globals=$(cli eval '(() => {
    const own = new Set(window.names0.concat(["names0", "results"]));
    const added = Object.getOwnPropertyNames(window).filter(n => !own.has(n));
    const named = Object.getOwnPropertyNames(window).filter(n => /ermine/i.test(n));
    const props = Array.from(document.querySelectorAll("iframe")).flatMap(f =>
        Object.getOwnPropertyNames(f).concat(Object.getOwnPropertySymbols(f).map(String)));
    const fn = Function.prototype.toString;
    const native = [Clipboard.prototype.writeText, Document.prototype.execCommand,
        DataTransfer.prototype.setData, fn].every(f =>
        fn.call(f) === "function " + f.name + "() { [native code] }");
    return JSON.stringify({added, named, props, native});
})()')
if [[ $globals == '{"added":[],"named":[],"props":[],"native":true}' ]]; then
    pass "page globals: Ermine left none on frame-nav.html (nor on its frames), the clipboard guard looks native"
else
    fail "page globals: $globals"
fi
# The localhost renderer goes with its frames (the tab discarding check below counts one).
cli eval '["cross", "outer", "tiny", "hidden", "invisible"].forEach(id => document.getElementById(id).remove())' >/dev/null
# No frames: the labels and their order are as before frames counted.
open_page shadow.html
cli ':hint' >/dev/null
retry 5 eval_is "$labels_js > 0" true
order=$(cli eval 'Array.from(document.querySelectorAll("[data-ermine-hint]")).map(s => s.dataset.ermineHint + s.textContent).join(" ")')
cli :mode-leave >/dev/null 2>&1
if [[ $order == "0a 1s 2d 3f 4g 5h 6j 7k" ]]; then
    pass "hints on a page without frames: unchanged ($order)"
else
    fail "hints on a page without frames: $order"
fi

# --- frames of the page's site, another origin (tools/testpages/frame-site.html on
# a.ermine-test.com framing b.ermine-test.com): they share the page's renderer, so they
# have no DevTools session of their own, and the page's JavaScript cannot reach into them;
# Ermine calls into their documents by frame id (`world.rs` `Doc`). frame-focus stops at
# both and at the cross-site frame nested in #siteouter, j scrolls the focused one, hints
# reach their links (and the nested frame's) and a followed one navigates in its frame,
# gI focuses the field, insert mode follows and insert-text types there, caret mode starts
# in the frame and selects there.
fs="http://a.ermine-test.com/frame-site.html?port=$pages_port"
cli ":open $fs" >/dev/null
retry 15 eval_is '["site", "siteouter", "sitenested"].every(k => window.results && window.results[k])' true
seen=""
for want in "Frame 1/3: b.ermine-test.com@site" "Frame 2/3: b.ermine-test.com@siteouter" \
    "Frame 3/3: 127.0.0.1:$pages_port@siteouter" "Main document focused@"; do
    n=$(log_lines)
    cli :frame-focus >/dev/null
    if retry 5 frame_message "$n" "${want%@*}" && retry 5 eval_is 'document.activeElement.id' "${want#*@}"; then
        seen="$seen|${want%@*}"
    else
        seen="$seen|MISSING ${want%@*} (active: $(cli eval 'document.activeElement.id'))"
    fi
done
n=$(log_lines)
cli :frame-focus prev >/dev/null
if [[ $seen != *MISSING* ]] && retry 5 frame_message "$n" "Frame 3/3: 127.0.0.1" &&
    retry 5 fnav_is siteouter active inner; then
    pass "frame-focus in frames of the same site: site, siteouter, the one nested in it, then the page"
else
    fail "frame-focus in frames of the same site: $seen; prev: $(cli eval 'JSON.stringify(window.results.siteouter)')"
fi
cli ':frame-focus main' >/dev/null
cli :frame-focus >/dev/null
retry 5 eval_is 'document.activeElement.id' site
cli ':scroll down' >/dev/null
cli ':scroll down' >/dev/null
if retry 5 eval_is "window.results.site.scrollY === 80 && scrollY === 0" true; then
    pass "j in the focused frame of the same site scrolls it, not the page"
else
    fail "j in the frame of the same site: page $(cli eval scrollY), $(cli eval 'JSON.stringify(window.results.site)')"
fi
cli ':scroll-to-perc 0' >/dev/null
retry 5 eval_is "window.results.site.scrollY === 0" true
n=$(hint_count links)
site_labels=$(labels_in site)
if [[ $n == 10 && $(wc -w <<<"$site_labels") == 3 ]]; then
    pass "hints: 10 links (the page's 1, 3 in each frame of the same site and in the cross-site one nested in one)"
else
    fail "hints in frames of the same site: expected 10 with 3 in #site, got $n (#site: $site_labels)"
fi
cli ":hint-follow ${site_labels%% *}" >/dev/null
if retry 5 fnav_is site landed 1 && eval_is 'location.pathname' '/frame-site.html'; then
    pass "hints: following a link of the frame of the same site navigates inside that frame"
else
    fail "hints: follow in #site: $(cli eval 'JSON.stringify(window.results.site)')"
fi
retry 10 eval_is 'window.results.site.landed === "1" && document.readyState === "complete"' true
sleep 0.5
fmodes=$work/frame-site-modes.txt
: >"$fmodes"
timeout 60 "$bundle/ermine-cli" events mode.entered mode.left >>"$fmodes" 2>&1 &
fmodes_pid=$!
sleep 0.5
cli ':frame-focus main' >/dev/null
cli :frame-focus >/dev/null
retry 5 eval_is 'document.activeElement.id' site
cli :focus-input >/dev/null
if retry 5 fnav_is site active field && retry 5 grep -q '"mode":"insert"' "$fmodes"; then
    cli ':insert-text typed' >/dev/null
    if retry 5 fnav_is site value typed; then
        pass "gI in the focused frame of the same site focuses its field, insert mode follows, insert-text types there"
    else
        fail "insert-text in the frame of the same site: $(cli eval 'JSON.stringify(window.results.site)')"
    fi
else
    fail "gI in the frame of the same site: $(cli eval 'JSON.stringify(window.results.site)'); modes: $(tr '\n' ' ' <"$fmodes")"
fi
cli :mode-leave >/dev/null 2>&1
kill "$fmodes_pid" 2>/dev/null
cli eval 'document.getElementById("site").contentWindow.postMessage({blur: true}, "*")' >/dev/null
retry 5 fnav_is site active body
cli ':mode-enter caret' >/dev/null
cli ':selection-toggle' >/dev/null
cli ':move-to-end-of-line' >/dev/null
if retry 5 eval_is 'window.results.site.sel.length > 0 && String(getSelection()) === ""' true; then
    pass "caret mode in the frame of the same site selects there ($(cli eval 'JSON.stringify(window.results.site.sel)'))"
else
    fail "caret mode in the frame of the same site: $(cli eval 'JSON.stringify(window.results.site)')"
fi
cli :mode-leave >/dev/null 2>&1

# --- tamper (tools/testpages/tamper.html): the page defines fakes of the globals Ermine's
# page code used to keep on `window` and wraps the DOM functions it calls, recording any
# use, and writes console messages shaped like Ermine's signals. Hints, scrolling, caret
# mode and gI work as on any page and the page's fakes are never touched (Ermine's code
# runs in its own world); the fake signals change no mode and warn about nothing.
tmodes=$work/tamper-modes.txt
: >"$tmodes"
timeout 60 "$bundle/ermine-cli" events mode.entered mode.left >>"$tmodes" 2>&1 &
tmodes_pid=$!
sleep 0.5
open_page tamper.html
cli ":hint links" >/dev/null
retry 5 eval_is "labels().length > 0" true
n=$(cli eval "labels().length")
cli :mode-leave >/dev/null 2>&1
cli ':scroll down' >/dev/null
retry 5 eval_is 'scrollY > 0' true
cli ':scroll-to-perc 0' >/dev/null
cli ':mode-enter caret' >/dev/null
cli ':move-to-next-word' >/dev/null
cli :mode-leave >/dev/null 2>&1
cli :frame-focus >/dev/null
cli ':frame-focus main' >/dev/null
tampered=$(cli eval 'JSON.stringify(window.tampered)')
if [[ $n == 6 && $tampered == '[]' ]]; then
    pass "tamper: 6 hints and scrolling, caret, frame-focus on a page faking Ermine's globals; none of its fakes used"
else
    fail "tamper: $n hints (expected 6), the page recorded $tampered"
fi
cli ':hint links' >/dev/null
retry 5 eval_is "labels().length > 0" true
second=$(cli eval 'labels()[1]')
cli ":hint-follow $second" >/dev/null
if retry 10 eval_is 'location.pathname' '/land/t2'; then
    pass "tamper: a followed hint clicks the link it labels"
else
    fail "tamper: following label $second: now on $(cli eval location.href)"
fi
open_page tamper.html
n=$(wc -l <"$tmodes")
ln=$(log_lines)
cli eval 'spoof()' >/dev/null
sleep 1.5
if [[ $(wc -l <"$tmodes") == "$n" ]] && eval_is 'location.pathname' '/tamper.html' &&
    ! tail -n +$((ln + 1)) "$log" | grep -q 'safety'; then
    pass "tamper: messages shaped like Ermine's signals (insert mode, sign-in, clipboard) do nothing"
else
    fail "tamper: after the fake signals: modes $(tail -n +$((n + 1)) "$tmodes" | tr '\n' ' '), on $(cli eval location.href), $(tail -n +$((ln + 1)) "$log" | grep 'safety' | tail -n 1)"
fi
kill "$tmodes_pid" 2>/dev/null

# --- spell checking: with spellcheck.languages empty (the default) the dictionaries are the
# Accept-Language header's regional languages (en-US): Chromium downloads its Hunspell
# dictionary into the profile and underlines the misspelt words of a field that had focus.
# Nothing set them before, so Linux had no dictionary and no underlines. The underline is
# counted as red pixels in a page screenshot of the field (needs the network for the
# dictionary).
# A stdlib PNG reader: `png.py PNG X Y W H` counts reddish pixels in the rectangle,
# `png.py PNG X Y W H R G B` the pixels of exactly that colour (and prints the total).
cat >"$work/png.py" <<'PY'
import struct, sys, zlib
data = open(sys.argv[1], "rb").read()
x0, y0, w, h = (int(float(v)) for v in sys.argv[2:6])
pos, idat = 8, b""
while pos < len(data):
    n, kind = struct.unpack(">I4s", data[pos:pos + 8])
    chunk = data[pos + 8:pos + 8 + n]
    if kind == b"IHDR":
        width, height, depth, ctype = struct.unpack(">IIBB", chunk[:10])
    elif kind == b"IDAT":
        idat += chunk
    pos += 12 + n
bpp = {2: 3, 6: 4}[ctype]
raw, stride, rows, prev = zlib.decompress(idat), width * bpp, [], bytearray(width * bpp)
for y in range(min(y0 + h, height)):
    f, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
    for i in range(stride):
        a = line[i - bpp] if i >= bpp else 0
        b, c = prev[i], prev[i - bpp] if i >= bpp else 0
        if f == 1: line[i] = (line[i] + a) & 255
        elif f == 2: line[i] = (line[i] + b) & 255
        elif f == 3: line[i] = (line[i] + (a + b) // 2) & 255
        elif f == 4:
            p = a + b - c
            pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
            line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
    rows.append(line)
    prev = line
px = [rows[y][x * bpp:x * bpp + 3] for y in range(max(y0, 0), len(rows)) for x in range(max(x0, 0), min(x0 + w, width))]
if len(sys.argv) > 6:
    want = bytearray(int(v) for v in sys.argv[6:9])
    print(sum(1 for p in px if p == want), len(px))
else:
    print(sum(1 for p in px if p[0] > 180 and p[1] < 100 and p[2] < 100))
PY
red_pixels() { python3 -I "$work/png.py" "$@"; } # red_pixels PNG X Y W H
pixels_equal() { python3 -I "$work/png.py" "$@"; } # pixels_equal PNG X Y W H R G B
spell_red=0
spelled() {
    rm -f "$work/spell.png"
    cli :click-element id c >/dev/null
    cli :click-element id t >/dev/null
    sleep 1
    cli ":screenshot -f $work/spell.png" >/dev/null
    retry 5 test -s "$work/spell.png" || return 1
    read -r sx sy sw sh <<<"$(cli eval '(() => { const r = document.getElementById("t").getBoundingClientRect(); return [r.x, r.y, r.width, r.height].join(" "); })()')"
    spell_red=$(red_pixels "$work/spell.png" "$sx" "$sy" "$sw" "$sh")
    ((spell_red > 20))
}
open_page spell.html
# Chromium starts spell checking (and the dictionary's download) when a field is first
# used; the check relied on something earlier in the run having started it, which since
# 2.0.0 (Chromium's background services off) nothing does. A page that was open when the
# dictionary arrived is not checked again until it loads anew, so the page is reloaded.
spelled || true
if grep -q 'spellcheck: en-US' "$log" &&
    retry 30 compgen -G "$ERMINE_DIR/cache/cef/Dictionaries/en-US-*.bdic" >/dev/null &&
    open_page spell.html && retry 20 spelled; then
    pass "spell checking: en-US (spellcheck.languages), $(basename "$(compgen -G "$ERMINE_DIR/cache/cef/Dictionaries/en-US-*.bdic")") downloaded, misspelt words underlined ($spell_red red pixels)"
else
    fail "spell checking: log '$(grep -a -o 'spellcheck: .*' "$log" | head -n 1)', dictionaries: $(ls "$ERMINE_DIR/cache/cef/Dictionaries" 2>&1), red pixels in the field: $spell_red"
fi
cli :mode-leave >/dev/null 2>&1

# --- Escape reaches the page (tools/testpages/escape.html, menu.html): a search field's
# dropdown closes on one Escape whether the page checks key, keyCode or which, listens on
# the field or the document, on keydown or keyup, or ignores untrusted events: from
# insert mode (a click into the field; the Escape also leaves insert mode) and from normal
# mode with the field still focused. A click-opened menu closes on Escape in normal mode.
# A page that closes itself on Escape gets its tab back. Real keys, through xdotool.
esc_modes=$work/esc-modes.txt
: >"$esc_modes"
timeout 300 "$bundle/ermine-cli" events mode.entered mode.left >>"$esc_modes" 2>&1 &
esc_modes_pid=$!
last_mode_is() { tail -n 1 "$esc_modes" | grep -q "$1"; }
dd_is() { eval_is "JSON.parse(state()).$1" "$2"; }
if command -v xdotool >/dev/null; then
    for start in insert normal; do
        closed=""
        for v in a b c d e f; do
            open_page escape.html
            cli ":click-element id q$v" >/dev/null
            if ! retry 5 last_mode_is 'mode.entered {"mode":"insert"}' || ! retry 5 dd_is "$v" open; then
                closed+=" $v:not-opened"
                continue
            fi
            if [[ $start == normal ]]; then
                cli :mode-leave >/dev/null
                retry 5 last_mode_is 'mode.left' || closed+=" $v:still-insert"
            fi
            xdotool key Escape
            if retry 5 dd_is "$v" closed:escape && retry 5 last_mode_is 'mode.left'; then
                closed+=" $v"
            else
                closed+=" $v:$(cli eval 'state()')"
            fi
        done
        if [[ $closed == " a b c d e f" ]]; then
            pass "Escape from $start mode closes a search field's dropdown, all six ways (a-f)"
        else
            fail "Escape from $start mode: closed:$closed; page saw $(cli eval 'JSON.stringify(__log.slice(-4))')"
        fi
    done
    open_page menu.html
    cli :click-element id open >/dev/null
    if retry 5 eval_is 'JSON.parse(state()).menu' true; then
        xdotool key Escape
        if retry 5 eval_is 'JSON.parse(state()).menu' false; then
            pass "Escape in normal mode closes a click-opened menu"
        else
            fail "menu.html: still open after Escape: $(cli eval 'JSON.stringify(__log)')"
        fi
    else
        fail "menu.html: click-element did not open the menu"
    fi
    # Jenkins (jenkins-dropdown.html, jenkins-dialog.html: Jenkins's own code on the
    # tippy.js it ships), each popup opened by a hint with real keys (f, its label). The
    # tippy dropdowns have no Escape handling (they close on a press outside): an Escape
    # the page leaves unhandled presses outside the open popup (`js/dismiss.js`). The
    # dialogs close on the Escape themselves; an Escape with nothing open sends nothing.
    jk_label() {
        cli eval "(() => { const r = document.getElementById('$1').getBoundingClientRect(); let best = null, bd = 1e9; for (const s of document.querySelectorAll('[data-ermine-hint]')) { if (s.style.display === 'none') continue; const q = s.getBoundingClientRect(); const d = Math.hypot(q.x - r.x, q.y - r.y); if (d < bd) { bd = d; best = s.textContent.trim(); } } return best; })()"
    }
    jk_open() { eval_is "JSON.parse(state()).$1" true; }
    # jk_hint PAGE ID STATE: open PAGE, follow the hint on element ID, wait for STATE open.
    jk_hint() {
        open_page "$1" || return 1
        xdotool key f
        retry 5 eval_is "$labels_js > 0" true || return 1
        xdotool type --delay 80 "$(jk_label "$2")"
        retry 5 jk_open "$3" && sleep 0.5
    }
    declare -A jk_res=([dropdown]="" [dialog]="")
    for jk in dropdown:chev:chev dropdown:build:build dropdown:crumb:crumb dropdown:add:add \
        dialog:modal:modal dialog:confirm:confirm dialog:prompt:prompt \
        dialog:root-action-SearchAction:palette; do
        IFS=: read -r jk_page jk_id jk_st <<<"$jk"
        if ! jk_hint "jenkins-$jk_page.html" "$jk_id" "$jk_st"; then
            jk_res[$jk_page]+=" $jk_st:not-opened"
            continue
        fi
        xdotool key Escape
        if retry 5 eval_is "JSON.parse(state()).$jk_st" false; then
            jk_res[$jk_page]+=" $jk_st"
        else
            jk_res[$jk_page]+=" $jk_st:$(cli eval 'state()') saw $(cli eval 'JSON.stringify(__log.slice(-4))')"
        fi
    done
    if [[ ${jk_res[dropdown]} == " chev build crumb add" ]]; then
        pass "Escape closes Jenkins's tippy.js dropdowns opened by a hint (job, build, breadcrumb, Add)"
    else
        fail "Jenkins dropdowns after Escape:${jk_res[dropdown]}"
    fi
    if [[ ${jk_res[dialog]} == " modal confirm prompt palette" ]]; then
        pass "Escape closes Jenkins's dialogs and command palette opened by a hint"
    else
        fail "Jenkins dialogs after Escape:${jk_res[dialog]}"
    fi
    open_page jenkins-dropdown.html
    xdotool key Escape
    sleep 1
    if eval_is '__log.some(l => l.startsWith("keydown key=Escape"))' true &&
        eval_is '__log.some(l => l.includes("trusted=false"))' false; then
        pass "an Escape with no popup open presses nothing on the page"
    else
        fail "Escape with nothing open: page saw $(cli eval 'JSON.stringify(__log)')"
    fi
    tabs_before=$(cli tabs | wc -l)
    cli ":open -t $pages/escape.html?close" >/dev/null
    retry 15 eval_is "location.search === '?close' && document.readyState === 'complete'" true
    tabs_open=$(cli tabs | wc -l)
    cli ":click-element id qa" >/dev/null
    retry 5 last_mode_is 'mode.entered {"mode":"insert"}'
    xdotool key Escape
    sleep 2
    if ((tabs_open == tabs_before + 1)) && retry 10 eval_is "location.search === '?close'" true &&
        [[ $(cli tabs | wc -l) == "$tabs_open" ]]; then
        pass "a page that closes itself on Escape (from insert mode) is reopened"
    else
        fail "window.close on Escape: tabs $tabs_before -> $tabs_open -> $(cli tabs | wc -l), now on $(cli eval location.href)"
    fi
    cli :tab-close >/dev/null
else
    fail "Escape: no xdotool to press it with"
fi
kill "$esc_modes_pid" 2>/dev/null

# --- the bookmark picker (:bookmark-jump, <Space>b): a label opens its bookmark at once
# (Shift or -t in a new tab), a folder's label shows the folder and Backspace goes back
# up, a word filters and a number opens a match, :bookmark-key persists and shows on
# ermine://bookmarks, Escape closes without going anywhere. Real keys, through xdotool.
# Labels: hints.chars in list order, folders first, the bookmark's own key kept: Work a,
# Alpha j (its key), Beta s; in Work, Jira a and Wiki s.
cat >"$ERMINE_DIR/bookmarks.toml" <<TOML
[[folder]]
path = "Work"

[[bookmark]]
url = "$pages/land/alpha"
title = "Alpha"
folder = ""
key = "j"

[[bookmark]]
url = "$pages/land/beta"
title = "Beta"
folder = ""

[[bookmark]]
url = "$pages/land/jira"
title = "Jira"
folder = "Work"

[[bookmark]]
url = "$pages/land/wiki"
title = "Wiki page"
folder = "Work"
TOML
bj_modes=$work/bj-modes.txt
: >"$bj_modes"
timeout 300 "$bundle/ermine-cli" events mode.entered mode.left >>"$bj_modes" 2>&1 &
bj_modes_pid=$!
bj_lines() { wc -l <"$bj_modes"; }
bj_after() { tail -n +$(($1 + 1)) "$bj_modes" | grep -q "$2"; }
path_is() { eval_is 'location.pathname' "$1"; }
bj_keys_js="Array.from(document.querySelectorAll('kbd.jk')).map(k => k.textContent.trim()).join(',')"
# bj_pick ARGS KEYS...: open the picker (`:bookmark-jump ARGS`), wait for the prompt mode,
# press KEYS (xdotool key names).
bj_pick() {
    local n
    n=$(bj_lines)
    cli ":bookmark-jump $1" >/dev/null
    shift
    retry 5 bj_after "$n" '"mode":"prompt"' || return 1
    sleep 0.3
    xdotool key --delay 80 "$@"
}
if command -v xdotool >/dev/null; then
    cli :bookmarks-reload >/dev/null
    open_page land/start
    if cli :open ermine://bookmarks >/dev/null && retry 10 eval_is "$bj_keys_js" 'j,s,a,aa,as'; then
        pass "ermine://bookmarks shows the picker's keys: $(cli eval "$bj_keys_js")"
    else
        fail "ermine://bookmarks keys: $(cli eval "$bj_keys_js")"
    fi
    open_page land/start
    tabs0=$(tab_count)
    n=$(bj_lines)
    if bj_pick "" j && retry 10 path_is /land/alpha && retry 5 bj_after "$n" '"mode":"prompt","new_mode":"normal"' &&
        [[ $(tab_count) == "$tabs0" ]] &&
        sed 's/\x1b\[[0-9;]*m//g' "$log" | grep -q 'bookmark-jump: top level rows=3 labels=\["a", "j", "s"\]'; then
        pass "bookmark-jump: labels a j s listed, j (a chosen key) opened Alpha in this tab"
    else
        fail "bookmark-jump j: now on $(cli eval location.href), tabs $(tab_count) (was $tabs0); modes $(tail -n +$((n + 1)) "$bj_modes" | tr '\n' ' '); $(grep -a 'bookmark-jump' "$log" | tail -n 2)"
    fi
    open_page land/start
    if bj_pick "" shift+s && retry 10 has_tabs $((tabs0 + 1)) && retry 10 path_is /land/beta; then
        pass "bookmark-jump: Shift+s opened Beta in a new tab"
    else
        fail "bookmark-jump Shift+s: tabs $(tab_count) (was $tabs0), now on $(cli eval location.href)"
    fi
    cli :tab-close >/dev/null
    retry 10 tab_count_is "$tabs0"
    open_page land/start
    if bj_pick -t s && retry 10 has_tabs $((tabs0 + 1)) && retry 10 path_is /land/beta; then
        pass "bookmark-jump -t: s opened Beta in a new tab"
    else
        fail "bookmark-jump -t s: tabs $(tab_count) (was $tabs0), now on $(cli eval location.href)"
    fi
    cli :tab-close >/dev/null
    retry 10 tab_count_is "$tabs0"
    open_page land/start
    if bj_pick "" a s && retry 10 path_is /land/wiki; then
        pass "bookmark-jump: a shows the Work folder, s in it opens Wiki"
    else
        fail "bookmark-jump a s: now on $(cli eval location.href)"
    fi
    open_page land/start
    if bj_pick "" a BackSpace s && retry 10 path_is /land/beta; then
        pass "bookmark-jump: Backspace goes back up (a, Backspace, s opens Beta)"
    else
        fail "bookmark-jump a Backspace s: now on $(cli eval location.href)"
    fi
    open_page land/start
    if bj_pick "" w i k i 1 && retry 10 path_is /land/wiki; then
        pass "bookmark-jump: typing wiki filters (into Work), 1 opens the match"
    else
        fail "bookmark-jump wiki 1: now on $(cli eval location.href)"
    fi
    out=$(cli ":bookmark-key k" 2>&1)
    if [[ $out == *'<Space>b a k opens "Wiki page"'* ]] &&
        retry 5 grep -qF 'key = "k"' "$ERMINE_DIR/bookmarks.toml" &&
        cli :open ermine://bookmarks >/dev/null && retry 10 eval_is "$bj_keys_js" 'j,s,a,aa,ak'; then
        pass "bookmark-key k: written to bookmarks.toml, ermine://bookmarks shows a k ($out)"
    else
        fail "bookmark-key k: said '$out'; bookmarks.toml: $(grep -c 'key =' "$ERMINE_DIR/bookmarks.toml") keys; page: $(cli eval "$bj_keys_js")"
    fi
    out=$(cli ":bookmark-key -u $pages/land/jira k" 2>&1)
    if [[ $out == *"clashes with key 'k' of \"Wiki page\""* ]]; then
        pass "bookmark-key: a key taken in the folder is refused"
    else
        fail "bookmark-key clash: said '$out'"
    fi
    open_page land/start
    if bj_pick "" a k && retry 10 path_is /land/wiki; then
        pass "bookmark-jump: a k (the key just set) opens Wiki"
    else
        fail "bookmark-jump a k: now on $(cli eval location.href)"
    fi
    open_page land/start
    n=$(bj_lines)
    if bj_pick "" Escape && retry 5 bj_after "$n" '"mode":"prompt","new_mode":"normal"' && sleep 1 &&
        path_is /land/start && [[ $(tab_count) == "$tabs0" ]]; then
        pass "bookmark-jump: Escape closes the picker, nothing opened"
    else
        fail "bookmark-jump Escape: now on $(cli eval location.href), tabs $(tab_count); modes $(tail -n +$((n + 1)) "$bj_modes" | tr '\n' ' ')"
    fi
else
    fail "bookmark-jump: no xdotool to type with"
fi
kill "$bj_modes_pid" 2>/dev/null

# --- paste into the command line. On Linux the web view keeps the keyboard, so the
# command line's keys come through the page, and up to 3.15.1 no key pasted there.
# Ctrl+V and Ctrl+Shift+V paste the clipboard, Shift+Insert the primary selection; line
# breaks in a paste go (a URL broken over two lines comes back whole) and never run the
# line: it runs on Return. xclip owns the selections (`-quiet`: in the foreground, killed
# here).
paste_modes=$work/paste-modes.txt
: >"$paste_modes"
timeout 120 "$bundle/ermine-cli" events mode.entered mode.left >>"$paste_modes" 2>&1 &
paste_modes_pid=$!
serve_selection() { # serve_selection clipboard|primary TEXT
    [[ -n $clip_pid ]] && kill "$clip_pid" 2>/dev/null
    printf '%s' "$2" | xclip -quiet -selection "$1" >/dev/null 2>&1 &
    clip_pid=$!
    sleep 0.3
}
in_command_mode() { tail -n 1 "$paste_modes" | grep -q 'mode.entered {"mode":"command"}'; }
# paste_check NAME SELECTION TEXT KEY PATH: `:open ` + KEY pastes TEXT; still on the start
# page a second later, still in command mode; Return opens PATH.
paste_check() {
    serve_selection "$2" "$3"
    open_page land/start
    xdotool key --delay 80 colon
    if ! retry 5 in_command_mode; then
        fail "paste $1: no command mode: $(tail -n 2 "$paste_modes" | tr '\n' ' ')"
        xdotool key Escape
        return
    fi
    xdotool type --delay 40 "open "
    xdotool key --delay 80 "$4"
    sleep 1
    if ! path_is /land/start || ! in_command_mode; then
        fail "paste $1 ran something by itself: now on $(cli eval location.href), modes $(tail -n 2 "$paste_modes" | tr '\n' ' ')"
        xdotool key Escape
        return
    fi
    xdotool key Return
    if retry 10 path_is "$5"; then
        pass "paste $1 into :open, Return: $(cli eval location.pathname)"
    else
        fail "paste $1: Return left the tab on $(cli eval location.href); $(grep -a 'paste into the command line' "$log" | tail -n 1)"
        xdotool key Escape
    fi
}
if ! command -v xdotool >/dev/null; then
    fail "paste: no xdotool to press keys with"
elif ! command -v xclip >/dev/null; then
    fail "paste: no xclip to own the clipboard and primary selection"
else
    paste_check "Ctrl+V (clipboard, two lines)" clipboard $'\n'"$pages/land/"$'\r\n'"pasted-clip"$'\n' ctrl+v /land/pasted-clip
    paste_check "Ctrl+Shift+V (clipboard)" clipboard "$pages/land/pasted-shift" ctrl+shift+v /land/pasted-shift
    paste_check "Shift+Insert (primary selection)" primary "$pages/land/pasted-primary"$'\n' shift+Insert /land/pasted-primary
    # A key a binding takes stays the binding's: <Ctrl-C> is completion-item-yank.
    out=$(cli :bind --mode command '<Ctrl-C>' 2>&1)
    if [[ $out == *"completion-item-yank"* ]]; then
        pass "paste: <Ctrl-C> in command mode is still $out"
    else
        fail "paste: <Ctrl-C> in command mode: $out"
    fi
    # The pasted text is never logged, only its length.
    if grep -aq 'pasted-' <(grep -a 'paste into the command line' "$log"); then
        fail "paste: the log has the pasted text"
    else
        pass "paste: the log names lengths only ($(grep -ac 'paste into the command line' "$log") lines)"
    fi
fi
[[ -n $clip_pid ]] && kill "$clip_pid" 2>/dev/null
clip_pid=
kill "$paste_modes_pid" 2>/dev/null

# --- a command-line tool's sign-in through a loopback redirect (RFC 8252: `claude /login`,
# `gh auth login --web`): the tool opens the site's consent page with a second `ermine URL`
# (what xdg-open runs), the consent sends the tab to http://localhost:PORT/callback, and
# the tool's listener must get the code and state as the site sent them, then send the
# tab on to the site's success page. tools/testserver/loopback.py plays both sides; the
# site listens on this machine's own (non-loopback) address. Both a form post answered
# with a 302 and a script's `location.href`.
python3 -I "$root/tools/testserver/loopback.py" >"$work/loopback.log" 2>&1 &
loopback_pid=$!
callbacks() { grep -c '^CALLBACK /callback?' "$work/loopback.log"; }
callbacks_above() { (($(callbacks) > $1)); }
if retry 10 grep -q '^START ' "$work/loopback.log"; then
    signin_url=$(sed -n 's/^START //p' "$work/loopback.log")
    want='code=fixture-code-4f2a%2B%2F%3Dx&state=st8-Zq_9.~a'
    tabs0=$(tab_count)
    for how in form href; do
        n=$(callbacks)
        if [[ $how == form ]]; then
            timeout 20 "$bundle/ermine" "$signin_url" >"$work/loopback-open.log" 2>&1
        else
            cli ":open $signin_url" >/dev/null
        fi
        if ! retry 15 eval_is 'document.title' authorize; then
            fail "loopback sign-in ($how): no consent page: $(cli eval location.href) $(head -c 300 "$work/loopback-open.log")"
            continue
        fi
        cli ":click-element id $how" >/dev/null
        if retry 15 callbacks_above "$n" && retry 10 eval_is 'document.title' 'signed in'; then
            got=$(grep '^CALLBACK /callback?' "$work/loopback.log" | tail -n 1 | sed 's/^CALLBACK \/callback?//')
            if [[ $got == "$want" ]]; then
                pass "loopback sign-in ($how): the listener got $got, the tab went on to $(cli eval location.host)"
            else
                fail "loopback sign-in ($how): the listener got '$got', expected '$want'"
            fi
        else
            fail "loopback sign-in ($how): $(callbacks) callbacks, the tab is on $(cli eval 'document.title + " " + location.href'); $(grep -a 'navigation .*localhost\|permission' "$log" | tail -n 3)"
        fi
    done
    while (($(tab_count) > tabs0)); do cli :tab-close >/dev/null || break; done
else
    fail "loopback sign-in: the fixture did not start: $(head -c 300 "$work/loopback.log")"
fi
kill "$loopback_pid" 2>/dev/null
loopback_pid=

# --- tab discarding (tabs.discard.after, :tab-discard): a discarded background tab gives
# its renderer back and keeps its tab and pane ids; showing it loads the same URL again;
# js.eval refuses it; a session opens its background tabs discarded. The tab is on localhost,
# a site no other tab shows: tabs of one site share a renderer (process-per-site), which a
# discard of one of them cannot give back.
renderers() { # renderer processes under Ermine, the rule of hardening::renderers_below
    ps -A -o pid=,ppid=,args= | python3 -I -B -c '
import sys
rows = [l.split(None, 2) + [""] for l in sys.stdin]
args = {r[0]: r[2] for r in rows}
kids = {}
for r in rows:
    kids.setdefault(r[1], []).append(r[0])
# Linux forks renderers from the sandboxed zygote, so they keep its --type=zygote command
# line: two or more levels below a sandboxed zygote, without children.
todo, n = [(sys.argv[1], None)], 0
while todo:
    pid, depth = todo.pop()
    for c in kids.get(pid, []):
        a = args.get(c, "").split()
        if depth is not None:
            d = depth + 1
        elif pid == sys.argv[1] and "--type=zygote" in a and "--no-zygote-sandbox" not in a:
            d = 0
        else:
            d = None
        n += "--type=renderer" in a or (d is not None and d >= 2 and not kids.get(c))
        todo.append((c, d))
print(n)' "$ermine_pid"
}
renderers_are() { [[ $(renderers) == "$1" ]]; }
renderers_at_least() { (($(renderers) >= $1)); }
cli :open -t "http://localhost:$pages_port/links.html" >/dev/null
if ! retry 15 eval_is "document.readyState === 'complete' && location.pathname === '/links.html'" true; then
    fail "tab discarding: localhost:$pages_port/links.html did not load in a new tab"
fi
read -r dtab dpane didx <<<"$(jcli current | pyj '"%s %s %s" % (v["id"], v["panes"][0]["id"], v["index"])')"
cli :open -t ermine://version >/dev/null
sleep 2
live=$(renderers)
cli ":tab-discard $didx" >/dev/null
discarded() { jcli tabs | pyj "[(t['id'], t['discarded'], [(p['id'], p['discarded']) for p in t['panes']]) for t in v if t['id'] == $dtab]"; }
if retry 10 renderers_are $((live - 1)) &&
    [[ $(discarded) == "[($dtab, True, [($dpane, True)])]" ]]; then
    pass ":tab-discard $didx: renderers $live -> $((live - 1)), tab $dtab / pane $dpane listed discarded"
else
    fail ":tab-discard $didx: renderers $live -> $(renderers); $(discarded)"
fi
err=$(cli call js.eval "{\"code\": \"1\", \"pane\": $dpane}" 2>&1 >/dev/null)
code=$?
if ((code == 1)) && [[ $err == *"pane $dpane is discarded"* ]]; then
    pass "js.eval on the discarded pane: exit $code, ${err#ermine-cli: }"
else
    fail "js.eval on the discarded pane: exit $code, stderr: $err"
fi
cli ":tab-select $didx" >/dev/null
reloaded() {
    [[ $(jcli current | pyj '(v["id"], v["panes"][0]["id"], v["discarded"])') == "($dtab, $dpane, False)" &&
        $(cli call js.eval "{\"code\": \"location.pathname + ' ' + document.readyState\", \"pane\": $dpane}" 2>/dev/null) == '"/links.html complete"' ]]
}
if retry 15 reloaded && retry 10 renderers_at_least "$live"; then
    pass ":tab-select $didx: pane $dpane loaded /links.html again, $(renderers) renderers"
else
    fail ":tab-select $didx: $(jcli current); renderers $(renderers)"
fi
cli close "id:$dtab" >/dev/null
cli :tab-close >/dev/null
# Made as Ermine would (0700/0600): the home directory's modes are checked after the quit,
# and Ermine tightens what others left only at its next start.
mkdir -p -m 700 "$ERMINE_DIR/sessions"
(umask 077 && : >"$ERMINE_DIR/sessions/smoke-lazy.toml")
cat >"$ERMINE_DIR/sessions/smoke-lazy.toml" <<TOML
current = 2
[[tabs]]
url = "$pages/links.html?1"
title = "one"
[[tabs]]
url = "$pages/links.html?2"
title = "two"
[[tabs]]
url = "$pages/links.html?3"
title = "three"
TOML
before=$(tab_count)
cli :session-load smoke-lazy >/dev/null
lazy() { jcli tabs | pyj "[(t['title'] if t['discarded'] else t['url'].split('?')[1], t['discarded'], t['current']) for t in v if 'links.html?' in t['url']]"; }
if retry 10 eval_is "location.search" '?3' &&
    [[ $(lazy) == "[('one', True, False), ('two', True, False), ('3', False, True)]" ]]; then
    pass ":session-load: the current tab loaded, the other two discarded with their titles"
else
    fail ":session-load: expected tabs one and two discarded; $(lazy)"
fi
for _ in 1 2 3; do cli :tab-close >/dev/null; done
if [[ $(tab_count) == "$before" ]]; then
    pass "closing the session's tabs (two discarded) leaves $before tabs"
else
    fail "closing the session's tabs: $(tab_count) tabs, expected $before"
fi

# --- the JSON and Markdown viewers (content.viewer.*): rendered in the document's own
# origin, the original text behind a CSS-only Raw toggle, nothing from the document runs
viewer_js='JSON.stringify({view: !!document.getElementById("ermine-viewer"), details: document.querySelectorAll("#ermine-viewer details").length, links: Array.from(document.querySelectorAll("#ermine-viewer a")).map(a => a.getAttribute("href")), h1: (document.querySelector("#ermine-viewer h1") || {}).textContent || null, pre: getComputedStyle(document.querySelector("body > pre")).display, title: document.title})'
viewer_open() {
    cli ":open $pages/$1" >/dev/null
    retry 15 eval_is "location.href === '$pages/$1' && document.readyState === 'complete'" true
}
viewer_open viewer/data.json
retry 10 eval_is '!!document.getElementById("ermine-viewer")' true
out=$(cli eval "$viewer_js")
if [[ $out == '{"view":true,"details":5,"links":["https://example.com/a?b=1&c=%3Cd%3E"],"h1":null,"pre":"none","title":""}' ]]; then
    pass "JSON viewer: 5 collapsible blocks, one http(s) link, the <script> string inert"
else
    fail "JSON viewer: $out"
fi
cli :click-element id ermine-viewer-raw >/dev/null
if retry 5 eval_is 'getComputedStyle(document.querySelector("body > pre")).display !== "none" && getComputedStyle(document.querySelector(".ermine-view")).display === "none" && document.querySelector("body > pre").innerText.startsWith("{\"name\": \"viewer fixture\"")' true; then
    pass "JSON viewer: Raw shows the text as served"
else
    fail "JSON viewer: Raw did not show the original text: $(cli eval "$viewer_js")"
fi
viewer_open viewer/readme.md
retry 10 eval_is '!!document.getElementById("ermine-viewer")' true
out=$(cli eval "$viewer_js")
if [[ $out == '{"view":true,"details":0,"links":["../index.html"],"h1":"Viewer fixture","pre":"none","title":""}' ]]; then
    pass "Markdown viewer (text/markdown): <h1>, the javascript: link and raw <script> stay text"
else
    fail "Markdown viewer (text/markdown): $out"
fi
# text/plain with a .md path, as raw.githubusercontent.com serves it, with a CSP that
# blocks inline styles and a sandbox without scripts.
viewer_open 'viewer/readme.md?plain&csp'
if retry 10 eval_is 'document.contentType === "text/plain" && !!document.querySelector("#ermine-viewer h1") && getComputedStyle(document.querySelector("#ermine-viewer h1")).borderBottomStyle === "solid"' true; then
    pass "Markdown viewer (text/plain .md, CSP sandbox): rendered and styled"
else
    fail "Markdown viewer (text/plain .md, CSP sandbox): $(cli eval "$viewer_js")"
fi
cli :set -t content.viewer.json false >/dev/null
viewer_open 'viewer/data.json?off'
sleep 2
out=$(cli eval "$viewer_js")
cli :set -t content.viewer.json true >/dev/null
if [[ $out == *'"view":false'* && $out == *'"pre":"block"'* ]]; then
    pass "content.viewer.json = false: the JSON stays raw"
else
    fail "content.viewer.json = false: $out"
fi

# --- PDFs: shown in the tab by Chromium's viewer (the document is the viewer's wrapper,
# contentType application/pdf), nothing downloaded; one sent as an attachment downloads.
downloads_before=$(grep -c 'download to ' "$log")
viewer_open doc.pdf
if retry 15 eval_is 'document.contentType === "application/pdf"' true &&
    sleep 1 && (($(grep -c 'download to ' "$log") == downloads_before)); then
    pass "PDF: opens in the tab (Chromium's viewer), no download"
else
    fail "PDF: not shown in the tab: $(cli eval 'document.contentType + " " + location.href')"
fi
cli ":open $pages/doc.pdf?attach" >/dev/null
sleep 2
cli ":prompt-accept $work/doc.pdf" >/dev/null 2>&1
if retry 15 test -s "$work/doc.pdf" && eval_is 'location.href' "$pages/doc.pdf"; then
    pass "PDF with Content-Disposition: attachment downloads, the tab stays"
else
    fail "PDF attachment: no download in $work/doc.pdf (tab: $(cli eval 'location.href'))"
fi

# --- a sign-in style popup: window.open returns the child's window, the child (a tab of
# its own) posts to window.opener and closes itself when answered, its tab goes and the
# opener is current again. Without a user gesture the popup is still blocked.
popup_done='popup opened=true message=child:name=ermine-child closed=true'
before=$(tab_count)
popups=$(grep -cE 'popup opened([^=]|$)' "$log")
open_page popup.html
cli :click-element id open >/dev/null
if retry 15 eval_is 'document.title' "$popup_done" && retry 5 tab_count_is "$before" &&
    (($(grep -cE 'popup opened([^=]|$)' "$log") == popups + 1)); then
    pass "window.open popup: opened as a tab, posted to its opener, window.close closed it ($before tabs)"
else
    fail "window.open popup: expected '$popup_done' and $before tabs, got: $(cli eval 'document.title'); tabs: $(cli tabs)"
fi
cli ":open $pages/popup.html?auto" >/dev/null
if retry 15 eval_is 'document.title' 'popup opened=false message=null closed=null' &&
    sleep 1 && tab_count_is "$before"; then
    pass "window.open without a user gesture: blocked (null), still $before tabs"
else
    fail "window.open without a user gesture: got: $(cli eval 'document.title'); tabs: $(cli tabs)"
fi

# --- private tabs (2.2): `ermine-cli open URL --private` opens a private tab in this
# window, with cookies of its own; its panes and the popup it opens share them; a second
# private tab does not; panes do not move between it and a normal tab; nothing it showed
# is in the history; `version` lists the features.
cur_private() { [[ $(jcli current | pyj 'v["private"]') == "$1" ]]; }
tab_kinds() { jcli tabs | pyj '"".join("p" if t["private"] else "n" for t in v)'; }
cli ":open $pages/land/pt-normal" >/dev/null
retry 15 eval_is 'location.pathname' /land/pt-normal
cli eval 'document.cookie = "n=1; path=/"' >/dev/null
pt_windows=$(jcli call window.list | pyj 'len(v)')
pt_before=$(tab_count)
pt_opened=$(jcli open "$pages/land/pt-one" --private | pyj 'str(v["private"]) + " " + str(v["window"])')
if [[ $pt_opened == "True $(jcli call window.list | pyj '[w["id"] for w in v if w["active"]][0]')" ]] &&
    retry 15 eval_is 'location.pathname + "[" + document.cookie + "]"' '/land/pt-one[]' &&
    tab_count_is $((pt_before + 1)) && cur_private True &&
    [[ $(jcli call window.list | pyj 'len(v)') == "$pt_windows" ]]; then
    pass "private tab: open --private is a tab of this window with no cookies of the normal tabs"
else
    fail "private tab: opened '$pt_opened', $(cli eval 'location.pathname + "[" + document.cookie + "]"'), tabs $(tab_kinds)"
fi
cli eval 'document.cookie = "p=1; path=/"' >/dev/null
cli pane-open "$pages/land/pt-pane" >/dev/null
if retry 15 eval_is 'location.pathname + "[" + document.cookie + "]"' '/land/pt-pane[p=1]' && cur_private True; then
    pass "private tab: its new pane shares its cookies"
else
    fail "private tab pane: $(cli eval 'location.pathname + "[" + document.cookie + "]"')"
fi
cli ":open $pages/popup.html?hold" >/dev/null
retry 15 eval_is "location.pathname === '/popup.html' && document.readyState === 'complete'" true
cli :click-element id open >/dev/null
if retry 15 eval_is 'document.title + "[" + document.cookie + "]"' 'child with opener[p=1]' && cur_private True; then
    pass "private tab: its popup is a private tab with its cookies and its opener"
else
    fail "private tab popup: $(cli eval 'document.title + "[" + document.cookie + "]"'), tabs $(tab_kinds)"
fi
cli :tab-close >/dev/null
pt_blank=$(jcli open --private | pyj 'str(v["private"])')
cli ":open $pages/land/pt-two" >/dev/null
if [[ $pt_blank == True ]] && retry 15 eval_is 'location.pathname + "[" + document.cookie + "]"' '/land/pt-two[]'; then
    pass "private tab: a second one (open --private without a URL) shares nothing with the first"
else
    fail "private tab: second: '$pt_blank' $(cli eval 'location.pathname + "[" + document.cookie + "]"')"
fi
pt_merge=$(cli ":tab-merge $(jcli tabs | pyj '[t["index"] for t in v if not t["private"]][0]')" 2>&1)
if [[ $pt_merge == *"Panes can't move between a private tab and another tab"* ]]; then
    pass "private tab: tab-merge with a normal tab is refused"
else
    fail "private tab: tab-merge said '$pt_merge', tabs $(tab_kinds)"
fi
cli :tab-close >/dev/null
cli :tab-close >/dev/null
cli ":open -t ermine://history" >/dev/null
if retry 15 eval_is 'document.body.innerText.includes("/land/pt-normal")' true &&
    eval_is 'document.body.innerText.includes("/land/pt-one") || document.body.innerText.includes("/land/pt-pane") || document.body.innerText.includes("/land/pt-two")' false &&
    tab_count_is $((pt_before + 1)) && [[ $(tab_kinds) != *p* ]]; then
    pass "private tab: nothing it showed is in the history"
else
    fail "private tab history: tabs $(tab_kinds) ($(tab_count) of $((pt_before + 1))); $(cli eval 'document.body.innerText.match(/\/land\/pt-[a-z]+/g)')"
fi
cli :tab-close >/dev/null
if [[ $(jcli version | pyj '",".join(v["features"])') == "private-tabs,single-window,search-results,hidden-start,search-answers" ]]; then
    pass "version: features private-tabs, single-window, search-results, hidden-start, search-answers"
else
    fail "version: features: $(jcli version)"
fi

# --- camera and microphone (fake devices, see the start line): the setting decides,
# `ask` asks with a yes/no prompt, and the answer reaches getUserMedia.
gum_title() { cli eval 'document.title' 2>/dev/null; }
gum_is() { [[ $(gum_title) == "$1"* ]]; }
cli :set -t content.media.audio_video_capture false >/dev/null
cli ":open $pages/media.html?gum" >/dev/null
if retry 10 gum_is 'gum NotAllowedError'; then
    pass "content.media.audio_video_capture false: getUserMedia denied"
else
    fail "audio_video_capture false: expected gum NotAllowedError, got: $(gum_title)"
fi
cli :set -t content.media.audio_video_capture true >/dev/null
cli :reload >/dev/null
if retry 10 gum_is 'gum ok 2'; then
    pass "content.media.audio_video_capture true: $(gum_title)"
else
    fail "audio_video_capture true: expected gum ok 2, got: $(gum_title)"
fi
asks() { grep -c 'media access requested' "$log"; }
asked_since() { (($(asks) > $1)); }
before=$(asks)
cli :set -t content.media.audio_video_capture ask >/dev/null
cli :reload >/dev/null
if retry 10 asked_since "$before" && cli :prompt-accept no >/dev/null &&
    retry 10 gum_is 'gum NotAllowedError'; then
    pass "content.media.audio_video_capture ask: prompted, answered no, getUserMedia denied"
else
    fail "audio_video_capture ask: expected a prompt and gum NotAllowedError after no, got: $(gum_title)"
fi

# --- device APIs Ermine has no UI for: WebUSB, WebHID, Web Serial and Web Bluetooth are
# turned off (absent, or refused at once), MIDI sysex is denied without a prompt.
open_page devices.html
cli :click-element id all >/dev/null
if retry 10 eval_is 'document.title' 'devices done'; then
    out=$(cli eval 'JSON.stringify(window.__devices)')
    bad=$(python3 -I -B -c '
import json, sys
d = json.loads(sys.argv[1])
bad = [f"{k}: {d.get(k)}" for k in ("usb", "hid", "serial", "bluetooth")
       if not (d.get(k) == "unavailable" or " after " in (d.get(k) or ""))]
if not (d.get("midi_sysex") or "").startswith("NotAllowedError"):
    bad.append("midi_sysex: " + str(d.get("midi_sysex")))
print(", ".join(bad))' "$out")
    if [[ -z $bad ]] && grep -q 'permission denied (no prompt for it)' "$log"; then
        pass "device APIs refused without a prompt: $out"
    else
        fail "device APIs: ${bad:-no 'permission denied (no prompt for it)' in the log}; got $out"
    fi
else
    fail "device APIs: requests did not settle within 10 s (a chooser or prompt waiting?): $(cli eval 'JSON.stringify(window.__devices)')"
fi

# --- a web page cannot frame or navigate to Ermine's own pages (display-isolated schemes)
cli ":open $pages/frames.html?frame=ermine://bookmarks" >/dev/null
if retry 10 eval_is 'document.title' 'frame blocked'; then
    pass "a web page framing ermine://bookmarks: blocked"
else
    fail "a web page framing ermine://bookmarks: $(cli eval 'document.title')"
fi
cli ":open $pages/frames.html?nav=qute://version" >/dev/null
sleep 2
if [[ $(cli eval 'location.href') == "$pages/frames.html?nav=qute://version" ]]; then
    pass "a web page navigating to qute://version: stayed on the page"
else
    fail "a web page navigating to qute://version: now on $(cli eval 'location.href')"
fi

# --- third-party cookies (content.cookies.accept): blocked by default; `all` by pattern for
# localhost lets its frame from 127.0.0.1 (another site) set and read one, and only there.
cookie_run() {
    cli ":open $1" >/dev/null
    retry 10 eval_is 'document.title.startsWith("3pc ") && document.title !== "3pc waiting"' true &&
        cli eval document.title
}
c_default=$(cookie_run "http://localhost:$pages_port/cookies.html?1")
cli ":set -t -u *://localhost/* content.cookies.accept all" >/dev/null
c_site=$(cookie_run "http://localhost:$pages_port/cookies.html?2")
c_other=$(cookie_run "$pages/cookies.html?3")
cli ":config-unset -t -u *://localhost/* content.cookies.accept" >/dev/null
if [[ $c_default == "3pc blocked" && $c_site == "3pc allowed" && $c_other == "3pc blocked" ]]; then
    pass "third-party cookies: blocked by default, allowed on localhost's pages by pattern"
else
    fail "third-party cookies: default '$c_default', localhost pattern '$c_site', other site '$c_other'"
fi

# --- content.tracking_params: click ids taken out of a navigation's URL (a redirect before
# the request goes out); the other parameters keep their order and encoding, the fragment
# stays, and the server never sees the click id.
cli ":open $pages/land/track?a=1&fbclid=abc&b=%20x+y&gclid=z#frag" >/dev/null
if retry 10 eval_is 'location.href' "$pages/land/track?a=1&b=%20x+y#frag" &&
    ! grep -q 'fbclid' "$work/pages.log"; then
    pass "tracking parameters: fbclid and gclid stripped, the rest kept"
else
    fail "tracking parameters: now on $(cli eval location.href); server log: $(grep track "$work/pages.log")"
fi

# --- content.https_upgrade (Chromium's HTTPS-Upgrades): an http:// page goes out over https
# first; when the https connection fails it falls back to http and the host stays on http.
# The test pages themselves (localhost, 127.0.0.1) are never upgraded. Counted from the log
# (`ermine::upgrade` at debug), not from connections to the https listener: Chromium's
# preconnect learns the https origin from the first attempt and may open sockets to it on
# the next navigation to the host, upgraded or not.
upgrades() { grep -c 'upgraded to https: https://up.ermine-test.com/' "$log"; }
cli ":open http://up.ermine-test.com/land/up1" >/dev/null
retry 10 eval_is 'location.href' "http://up.ermine-test.com/land/up1"
up1=$(upgrades)
cli ":open http://up.ermine-test.com/land/up2" >/dev/null
up2_url=no
retry 10 eval_is 'location.href' "http://up.ermine-test.com/land/up2" && up2_url=yes
up2=$(upgrades)
cli ":open http://localhost:$pages_port/land/local" >/dev/null
if ((up1 == 1 && up2 == 1)) && [[ $up2_url == yes ]] &&
    retry 10 eval_is 'location.href' "http://localhost:$pages_port/land/local" &&
    ! grep -q 'upgraded to https: https://localhost' "$log"; then
    pass "https upgrade: tried, fell back to http, host remembered; localhost not upgraded"
else
    fail "https upgrade: upgrades $up1 then $up2, now on $(cli eval location.href)"
fi

# --- content.javascript.jit: Chromium's per-site JIT setting. Off here, on by pattern for
# localhost (a second site on the same server): the 127.0.0.1 renderer starts --jitless
# (no WebAssembly, the typed-array loop many times slower), the localhost one has the JIT.
# Zygote-forked renderers keep the zygote's command line on Linux, so `ps` cannot show
# --jitless here (macOS shows it).
jit_run() {
    cli ":open -t $1" >/dev/null
    retry 30 eval_is 'document.title.startsWith("jit ")' true && cli eval 'JSON.stringify(window.__jit)'
}
cli :set -t content.javascript.jit false >/dev/null
cli ":set -t -u *://localhost/* content.javascript.jit true" >/dev/null
jit_off=$(jit_run "$pages/jit.html?n=10000000")
jit_on=$(jit_run "http://localhost:$pages_port/jit.html?n=10000000")
cli :tab-close >/dev/null
cli :tab-close >/dev/null
cli :set -t content.javascript.jit true >/dev/null
bad=$(python3 -I -B -c '
import json, sys
try:
    off, on = json.loads(sys.argv[1]), json.loads(sys.argv[2])
except ValueError:
    sys.exit(print("no result"))
bad = []
if off["wasm"] or not on["wasm"]:
    bad.append("WebAssembly off %s, on %s" % (off["wasm"], on["wasm"]))
if off["ms"] < 3 * max(on["ms"], 1):
    bad.append("off %d ms is not 3x on %d ms" % (off["ms"], on["ms"]))
print(", ".join(bad))' "$jit_off" "$jit_on")
if [[ -z $bad ]]; then
    pass "content.javascript.jit false, on for localhost: no WebAssembly, loop $(pyj 'v["ms"]' <<<"$jit_off") ms; with the JIT $(pyj 'v["ms"]' <<<"$jit_on") ms"
else
    fail "content.javascript.jit: $bad; off $jit_off, on $jit_on"
fi

# --- content.fingerprinting (farble.js, in every document before the page's scripts):
# tools/testpages/fingerprint.html hashes what a fingerprinting script reads. With the
# default `standard` a site reads the same values on a reload and in another tab, another
# site (localhost against 127.0.0.1) different ones, a cross-site frame its page's; `off`
# gives the raw values, the same on both sites; `[[pattern]]` levels apply per site;
# `strict` hides WebGL's vendor and renderer; a new start gives new values. What the page
# shows stays as drawn: a canvas quarter painted rgb(10, 200, 30) is exact in a screenshot.
cat >"$work/fpcheck.py" <<'PY'
import json, sys
# A checker error is a failure: it prints, and the check passes only on no output.
sys.excepthook = lambda kind, e, tb: print("checker error: %s %r" % (kind.__name__, e))
NOISE =["canvas", "image", "blob", "offscreen", "webgl", "webglImage", "audio"]
# Ermine's own page code leaves no global since 1.17.0 (its isolated world).
KNOWN = set()
what, *paths = sys.argv[1:]
v = []
for p in paths:
    try:
        v.append(json.load(open(p)))
    except Exception as e:
        sys.exit(print("%s: %s" % (p, e)))
sig = lambda x: {k: x.get(k) for k in NOISE + ["hc", "dm"]}
same = lambda k: [n for n in NOISE if v[0].get(n) is not None and v[0].get(n) == v[k].get(n)]
bad = []
if what == "same":
    bad += ["%s differs" % p for p, x in zip(paths[1:], v[1:]) if sig(x) != sig(v[0])]
elif what == "differ":
    bad += ["%s equal" % n for n in same(1)]
elif what == "frame":
    if not isinstance(v[1].get("frame"), dict) or sig(v[1]["frame"]) != sig(v[0]):
        bad.append("frame %s" % v[1].get("frame"))
elif what == "native":
    a = v[0]
    if a["native"]:
        bad.append("not native: %s" % a["native"])
    for k in ("tiles", "canvasAgain", "audioAgain"):
        if not a[k]:
            bad.append("%s false" % k)
    if a["realm"] != a["canvas"]:
        bad.append("another realm's toDataURL %s" % a["realm"])
    if not set(a["globals"]) <= KNOWN:
        bad.append("globals %s" % a["globals"])
    if a["renderer"] is not None and not a["renderer"].endswith(", Unspecified Version)"):
        bad.append("renderer %s" % a["renderer"])
elif what == "off":
    if sig(v[0]) != sig(v[1]):
        bad.append("sites differ: %s %s" % (sig(v[0]), sig(v[1])))
    bad += ["%s equal to standard" % n for n in NOISE if v[0].get(n) is not None and v[0].get(n) == v[2].get(n)]
elif what == "equal":
    if sig(v[0]) != sig(v[1]):
        bad.append("%s != %s" % (sig(v[0]), sig(v[1])))
elif what == "strict":
    s, a = v[0], v[1]
    if s["vendor"] is not None and (s["vendor"], s["renderer"]) != ("Google Inc. (Google)", "ANGLE (Google, Generic Renderer, Unspecified Version)"):
        bad.append("WebGL %s / %s" % (s["vendor"], s["renderer"]))
    if s["battery"] != "undefined":
        bad.append("getBattery %s" % s["battery"])
    if s["screen"][:2] != s["window"] or s["screen"][5:] != [0, 0]:
        bad.append("screen %s window %s" % (s["screen"], s["window"]))
    if s["native"]:
        bad.append("not native: %s" % s["native"])
    if s["canvas"] != a["canvas"]:
        bad.append("canvas %s, standard %s" % (s["canvas"], a["canvas"]))
print(", ".join(bad))
PY
fp_get() { # fp_get URL OUT [-t]: open URL (a new tab with -t), save fingerprint.html's fp in OUT
    if [[ ${3:-} == -t ]]; then cli ":open -t $1" >/dev/null; else cli ":open $1" >/dev/null; fi
    retry 30 eval_is "location.href === '$1' && !!(window.fp && fp.done)" true
    cli eval 'JSON.stringify(fp)' >"$2" 2>&1
}
fp_check() { # fp_check WHAT LABEL FILES...
    local what=$1 label=$2 bad
    shift 2
    bad=$(python3 -I "$work/fpcheck.py" "$what" "$@")
    if [[ -z $bad ]]; then pass "content.fingerprinting: $label"; else fail "content.fingerprinting: $label: $bad"; fi
}
fp=$work/fp
fp_tabs=$(tab_count)
lh=http://localhost:$pages_port
fp_get "$pages/fingerprint.html" "$fp-a.json"
fp_get "$pages/fingerprint.html?again" "$fp-a2.json"
fp_get "$pages/fingerprint.html?tab" "$fp-a3.json" -t
fp_check same "standard: a reload and another tab of the site read the same $(pyj 'v["canvas"], v["webgl"], v["audio"], v["hc"], v["dm"]' <"$fp-a.json")" "$fp-a.json" "$fp-a2.json" "$fp-a3.json"
fp_check native "patched functions look native, tiles and repeated reads agree, another realm's toDataURL is farbled too, no new globals" "$fp-a.json"
rm -f "$work/fp-show.png"
cli ":screenshot -f $work/fp-show.png" >/dev/null
retry 5 test -s "$work/fp-show.png"
shown=$(pixels_equal "$work/fp-show.png" 62 302 36 36 10 200 30)
if [[ $shown == "1296 1296" ]]; then
    pass "content.fingerprinting: the canvas on screen is as drawn after its reads ($shown pixels exact)"
else
    fail "content.fingerprinting: canvas quarter on screen: $shown pixels exact"
fi
fp_get "$lh/fingerprint.html" "$fp-b.json" -t
fp_check differ "localhost reads other values than 127.0.0.1 $(pyj 'v["canvas"], v["webgl"], v["audio"], v["hc"], v["dm"]' <"$fp-b.json")" "$fp-a.json" "$fp-b.json"
fp_get "$pages/fingerprint.html?frame=$lh/fingerprint.html%3Fchild" "$fp-f.json" -t
fp_check frame "a localhost frame in a 127.0.0.1 page reads the page's values" "$fp-a.json" "$fp-f.json"
cli :set -t content.fingerprinting off >/dev/null
fp_get "$pages/fingerprint.html?off" "$fp-o.json"
fp_get "$lh/fingerprint.html?off" "$fp-o2.json"
fp_check off "off: the raw values, the same for both sites $(pyj 'v["canvas"], v["webgl"], v["audio"], v["hc"], v["dm"], v["renderer"]' <"$fp-o.json")" "$fp-o.json" "$fp-o2.json" "$fp-a.json"
cli :set -t content.fingerprinting standard >/dev/null
cli ":set -t -u *://localhost/* content.fingerprinting off" >/dev/null
cli ":set -t -u *://127.0.0.1/* content.fingerprinting strict" >/dev/null
fp_get "$lh/fingerprint.html?pattern" "$fp-po.json"
fp_check equal "a pattern turns it off for localhost (raw values)" "$fp-po.json" "$fp-o.json"
fp_get "$pages/fingerprint.html?pattern" "$fp-ps.json"
fp_check strict "strict by pattern: generic WebGL vendor and renderer, no getBattery, the window as the screen" "$fp-ps.json" "$fp-a.json"
cli ":open ermine://security" >/dev/null
if retry 10 eval_is "document.body.innerText.includes('content.fingerprinting is standard, 2 site patterns') && document.body.innerText.includes('strict, applied')" true; then
    pass "content.fingerprinting: ermine://security shows the level of each page"
else
    fail "content.fingerprinting: ermine://security: $(cli text | grep -A8 Fingerprinting | head -c 600)"
fi
cli ":config-unset -t -u *://localhost/* content.fingerprinting" >/dev/null
cli ":config-unset -t -u *://127.0.0.1/* content.fingerprinting" >/dev/null
for _ in 1 2 3 4 5; do (($(tab_count) > fp_tabs)) && cli :tab-close >/dev/null; done
# A new start: a new key, new values for the same site.
fp_home=$work/fp-home
mkdir -p "$fp_home"
printf '"content.safety.lists" = []\n' >"$fp_home/config.toml"
ERMINE_DIR=$fp_home "$bundle/ermine" about:blank ':later 60000 quit' >"$fp_home/ermine.log" 2>&1 &
if ERMINE_DIR=$fp_home retry 60 has_tabs 1; then
    ERMINE_DIR=$fp_home fp_get "$pages/fingerprint.html" "$fp-n.json"
    fp_check differ "a new start reads other values $(pyj 'v["canvas"], v["webgl"], v["audio"], v["hc"], v["dm"]' <"$fp-n.json")" "$fp-a.json" "$fp-n.json"
else
    fail "content.fingerprinting: the second instance did not start"
fi
ERMINE_DIR=$fp_home cli :quit >/dev/null 2>&1

# --- `]]` / `[[` (navigate next/prev, through the key binding): a rel=next <link> wins,
# then the link texts (hints.next_regexes / prev_regexes).
open_page pager.html
cli ':fake-key --global ]]' >/dev/null
if retry 10 eval_is 'location.pathname' /land/rel-next; then
    pass "]] follows the rel=next link"
else
    fail "]]: expected /land/rel-next, got $(cli eval location.href)"
fi
cli ":open $pages/pager.html?text" >/dev/null
retry 15 eval_is "location.search === '?text' && document.readyState === 'complete'" true
cli ':fake-key --global [[' >/dev/null
if retry 10 eval_is 'location.pathname' /land/text-prev; then
    pass "[[ follows the link whose text matches hints.prev_regexes"
else
    fail "[[ on pager.html?text: expected /land/text-prev, got $(cli eval location.href)"
fi

# --- per-site JavaScript, live: off for this site and a reload, the page's script does
# not run (a content setting written before the navigation, site_settings.rs); back on
# after the next reload.
open_page site.html
before=$(cli eval document.title)
cli ":set -t -u *://127.0.0.1/* content.javascript.enabled false" >/dev/null
cli :reload >/dev/null
sleep 1
if retry 10 eval_is "document.readyState === 'complete' && document.getElementById('out').textContent" "no script" &&
    [[ $before == 'js on' && $(cli eval document.title) == 'js off' ]]; then
    pass ":set -u content.javascript.enabled false + reload: the script did not run"
else
    fail "per-site JavaScript off: title before $before, now $(cli eval document.title), #out $(cli eval "document.getElementById('out').textContent")"
fi
cli ":config-unset -t -u *://127.0.0.1/* content.javascript.enabled" >/dev/null
cli :reload >/dev/null
sleep 1
if retry 10 eval_is "document.readyState === 'complete' && document.title" "js on"; then
    pass "per-site JavaScript back on after a reload"
else
    fail "per-site JavaScript on again: title $(cli eval document.title)"
fi

# --- tab bar: hiding it gives the page its 26 px; a vertical tab bar is refused
height() { cli eval 'innerHeight' 2>/dev/null; }
height_is() { [[ $(height) == "$1" ]]; }
tall=$(height)
if [[ -n $tall ]] && cli :set -t tabs.show never && retry 5 height_is $((tall + 26)); then
    pass "tabs.show never: the page grows from $tall to $((tall + 26)) px"
else
    fail "tabs.show never: expected $((tall + 26)) px, got $(height) (was $tall)"
fi
if cli :set -t tabs.show always && cli :set -t tabs.position bottom && retry 5 height_is "$tall"; then
    pass "tabs.show always, tabs.position bottom: $tall px again"
else
    fail "tabs.position bottom: expected $tall px, got $(height)"
fi
err=$(cli :set -t tabs.position left 2>&1)
if [[ $err == *'vertical tab bars (left, right) are not supported'* &&
    $(cli get tabs.position) == 'tabs.position = "bottom"' ]]; then
    pass "tabs.position left refused: ${err#ermine-cli: }"
else
    fail "tabs.position left: expected a refusal, got: $err; $(cli get tabs.position)"
fi
cli :set -t tabs.position top >/dev/null
# `xt` is `config-cycle tabs.show always never` (keys are not sent here; the command is).
if cli :config-cycle -t tabs.show always never && retry 5 height_is $((tall + 26)); then
    pass "config-cycle tabs.show always never: hidden, $((tall + 26)) px"
else
    fail "config-cycle tabs.show: expected $((tall + 26)) px, got $(height) (was $tall)"
fi
if cli :config-cycle -t tabs.show always never && retry 5 height_is "$tall"; then
    pass "config-cycle tabs.show again: shown, $tall px"
else
    fail "config-cycle tabs.show again: expected $tall px, got $(height)"
fi

# --- colour themes (colors.theme): the chrome repaints at once. With the tab bar hidden the
# status bar is the only chrome on screen; its background is counted in a screenshot of the
# root window (ImageMagick's import), within 1 of each channel: the `ermine` bar is
# #1e1e21, gruvbox-dark's #1d2021 (the pages are themed too, but no page colour is that
# close to either). Then ermine://themes lists the eight themes, marks the current one,
# and a click on a row switches (its page action).
bar_pixels() {
    import -window root ppm:- 2>/dev/null | python3 -I -B -c '
import collections, re, sys
want = tuple(int(sys.argv[1][i:i + 2], 16) for i in (1, 3, 5))
data = sys.stdin.buffer.read()
m = re.match(rb"P6\s+(\d+)\s+(\d+)\s+(\d+)\s", data)
# ImageMagick Q16 writes 16-bit samples (maxval 65535), big-endian: keep the high bytes.
px = data[m.end():][::2 if int(m[3]) > 255 else 1]
counts = collections.Counter(zip(px[0::3], px[1::3], px[2::3]))
print(sum(n for c, n in counts.items() if all(abs(a - b) <= 1 for a, b in zip(c, want))))
' "$1"
}
bar_is() { (($(bar_pixels "$1") > 10000)); }
cli :set -t tabs.show never >/dev/null && retry 5 height_is $((tall + 26))
before=$(bar_pixels '#1e1e21')
if ((before > 10000)) && cli :set colors.theme gruvbox-dark && retry 5 bar_is '#1d2021' &&
    (($(bar_pixels '#1e1e21') < 1000)); then
    pass "colors.theme gruvbox-dark: $before #1e1e21 bar pixels before, $(bar_pixels '#1d2021') #1d2021 now, $(bar_pixels '#1e1e21') #1e1e21 left"
else
    fail "colors.theme gruvbox-dark: #1e1e21 pixels before $before, now $(bar_pixels '#1e1e21'); #1d2021 now $(bar_pixels '#1d2021')"
fi
cli :set -t tabs.show always >/dev/null
themes_listed() { [[ $(cli eval "document.querySelectorAll('.themes a.act').length") == 8 ]]; }
current_theme() { cli eval "document.querySelector('.themes a.cur code').textContent"; }
if cli :open ermine://themes && retry 10 themes_listed && [[ $(current_theme) == gruvbox-dark ]]; then
    pass "ermine://themes lists 8 themes, gruvbox-dark current"
else
    fail "ermine://themes: $(cli eval "document.querySelectorAll('.themes a.act').length") themes, current $(current_theme)"
fi
theme_is() { [[ $(cli get colors.theme) == "colors.theme = \"$1\"" ]]; }
cli eval "document.querySelectorAll('.themes a.act')[6].click()" >/dev/null
if retry 5 theme_is nord && retry 10 themes_listed && [[ $(current_theme) == nord ]]; then
    pass "ermine://themes: a click on Nord set colors.theme nord"
else
    fail "ermine://themes click: $(cli get colors.theme), current $(current_theme)"
fi
# Open pages follow a theme change without a reload (the shell replaces their
# `<style id="ermine-theme">`): ermine://themes here, under Nord (#2e3440), and a private
# tab's start page in a second window. The theme is set from that window, so the themes
# page is in an inactive window; a marker set in each page before the change survives it.
windows() { jcli call window.list | pyj 'len(v)'; }
windows_are() { [[ $(windows) == "$1" ]]; }
page_look() { cli eval "getComputedStyle(document.body).backgroundColor + '/' + window.__mark"; }
look_is() { [[ $(page_look) == "$1" ]]; }
cli eval "window.__mark = 1" >/dev/null
if retry 5 look_is "rgb(46, 52, 64)/1" && cli :open -p -w ermine://start && retry 10 windows_are 2 &&
    retry 10 look_is "rgb(46, 52, 64)/undefined" && cli eval "window.__mark = 2" >/dev/null &&
    cli :set colors.theme gruvbox-dark && retry 5 look_is "rgb(40, 40, 40)/2"; then
    if cli :close && retry 10 windows_are 1 && retry 5 look_is "rgb(40, 40, 40)/1"; then
        pass "open pages follow colors.theme: the private start page and the themes page in the other window, no reload"
    else
        fail "open pages follow colors.theme: the themes page in the inactive window: $(page_look), windows $(windows)"
    fi
else
    fail "open pages follow colors.theme: $(page_look) in window $(windows) of 2"
    windows_are 2 && cli :close >/dev/null && retry 10 windows_are 1
fi
if cli :set colors.theme ermine && retry 5 bar_is '#1e1e21'; then
    pass "colors.theme ermine: the status bar is #1e1e21 again"
else
    fail "colors.theme ermine: $(bar_pixels '#1e1e21') #1e1e21 pixels"
fi

# --- windows: :close closes the current window only; Ermine quits with the last one
if cli :open -w ermine://version && retry 10 windows_are 2; then
    pass ":open -w: 2 windows"
else
    fail ":open -w: expected 2 windows, got $(windows)"
fi
if cli :close && retry 10 windows_are 1 && kill -0 "$ermine_pid" 2>/dev/null && has_tabs 1; then
    pass ":close in window 2: 1 window left, Ermine still running"
else
    fail ":close: expected 1 window and a running Ermine; windows: $(windows)"
fi

# --- find in page is per window: a search in a second window, cleared there with
# `:search`, leaves the first window's search going (`n` there is its match 2), and the
# first window's highlights are its own to clear.
open_page search.html
w1_tab=$(jcli call tab.current | pyj 'v["id"]')
out1=$(cli ':/needle' 2>&1)
search_page() { eval_is "location.pathname === '/search.html' && document.readyState === 'complete'" true; }
cli ":open -w $pages/search.html" >/dev/null
retry 10 windows_are 2 && retry 15 search_page
w2_tab=$(jcli call tab.current | pyj 'v["id"]')
out2=$(cli ':/needle' 2>&1)
cli ':search' >/dev/null 2>&1
cli call tab.focus "{\"id\": $w1_tab}" >/dev/null
out3=$(cli ':search-next' 2>&1)
if [[ $out1 == 'match 1 of 4' && $out2 == 'match 1 of 4' && $out3 == 'match 2 of 4' ]]; then
    pass "search per window: window 2 searched and cleared, n in window 1 goes on (match 2 of 4)"
else
    fail "search per window: window 1 '$out1', window 2 '$out2', then n in window 1: '$out3'"
fi
cli call tab.focus "{\"id\": $w2_tab}" >/dev/null
if cli :close && retry 10 windows_are 1; then
    pass "search per window: second window closed"
else
    fail "search per window: closing the second window: $(windows) windows"
fi

# --- churn: opening and closing tabs and panes leaves nothing behind (ermine://version's
# counters), the undo stack keeps tabs.undo_stack_size entries, and a DevTools call whose
# pane closes is answered instead of waiting forever.
counts_js='JSON.stringify(Object.fromEntries([...document.querySelectorAll("#counts tr")].map(r => [r.cells[0].textContent, +r.cells[1].textContent])))'
counts_shown() { [[ $(cli eval 'document.getElementById("counts") !== null' 2>/dev/null) == true ]]; }
counters() {
    cli :open about:blank >/dev/null && sleep 0.5 && cli :open ermine://version >/dev/null &&
        retry 10 counts_shown && cli eval "$counts_js"
}
leaked() {
    python3 -I -B -c '
import json, sys
a, b = json.loads(sys.argv[1]), json.loads(sys.argv[2])
keys = ["tabs", "panes", "closing panes", "pending popups", "devtools observers",
        "devtools calls pending", "deferred calls", "prompts", "hint sessions",
        "rpc invocations pending", "rpc waiters", "rpc in flight"]
print(", ".join(f"{k} {a.get(k)} -> {b.get(k)}" for k in keys if a.get(k) != b.get(k)))' "$1" "$2"
}
cli :set -t tabs.undo_stack_size 5 >/dev/null
before=$(counters)
for _ in 1 2 3 4; do
    cli :open -t ermine://start >/dev/null
    cli :pane-new about:blank >/dev/null
    sleep 0.5
    cli :pane-close >/dev/null
    cli :tab-close >/dev/null
done
sleep 2
after=$(counters)
diff=$(leaked "$before" "$after")
undo=$(pyj 'v["closed tabs (undo)"]' <<<"$after")
if [[ -n $before && -n $after && -z $diff && $undo == 5 ]]; then
    pass "churn: 4 tabs and 4 panes opened and closed, counters back to baseline, undo stack 5"
else
    fail "churn: changed: ${diff:-nothing}; undo stack $undo (expected 5); before $before"
fi
cli :open -t about:blank >/dev/null && sleep 1
victim=$(jcli current | pyj 'v["panes"][0]["id"]')
cli call js.eval "{\"code\": \"const t = Date.now(); while (Date.now() < t + 3000); 1\", \"pane\": $victim}" \
    >"$work/eval.out" 2>&1 &
eval_pid=$!
sleep 0.5
cli :tab-close >/dev/null
deadline=$((SECONDS + 8))
while kill -0 "$eval_pid" 2>/dev/null && ((SECONDS < deadline)); do
    sleep 0.2
done
if ! kill -0 "$eval_pid" 2>/dev/null && grep -q 'the pane closed' "$work/eval.out"; then
    pass "js.eval in a pane that closes: answered '$(cat "$work/eval.out")'"
else
    kill "$eval_pid" 2>/dev/null
    fail "js.eval in a pane that closes: no answer within 8 s: $(cat "$work/eval.out")"
fi
# Chromium learns that a hidden pane is hidden, so it throttles it (macOS: setHidden:;
# X11: covered by the shown panes before it is unmapped, `relayout`). Both a tab switched
# away from and one opened in the background, which X11 never reported hidden before.
cli :open -t ermine://version >/dev/null && sleep 1
read -r htab hpane <<<"$(jcli current | pyj '"%s %s" % (v["id"], v["panes"][0]["id"])')"
cli :open -t about:blank >/dev/null && sleep 1
front=$(jcli current | pyj 'v["id"]')
read -r btab bpane <<<"$(jcli call tab.open '{"url": "ermine://version", "background": true}' |
    pyj '"%s %s" % (v["id"], v["panes"][0]["id"])')"
sleep 1
state=$(jcli call js.eval "{\"code\": \"document.visibilityState\", \"pane\": $hpane}")
bstate=$(jcli call js.eval "{\"code\": \"document.visibilityState\", \"pane\": $bpane}")
if [[ $state == '"hidden"' && $bstate == '"hidden"' ]]; then
    pass "hidden panes are hidden to the page: switched away $state, opened in the background $bstate"
else
    fail "hidden panes: switched away $state, opened in the background $bstate (expected \"hidden\")"
fi
cli close "id:$btab" >/dev/null
cli close "id:$front" >/dev/null
cli close "id:$htab" >/dev/null

# --- 2.0.0: the RPC socket is 0600 in a 0700 directory; a page's query, fragment and
# form values reach no log (checked after the quit, Chromium's cef.log included).
sock=$(jcli call version | pyj 'v["socket"]')
sock_mode=$(stat -c %a "$sock" 2>/dev/null)
sock_dir_mode=$(stat -c %a "$(dirname "$sock")" 2>/dev/null)
if [[ $sock_mode == 600 && $sock_dir_mode == 700 ]]; then
    pass "rpc socket $sock_mode in a $sock_dir_mode directory"
else
    fail "rpc socket: $sock_mode in a $sock_dir_mode directory (expected 600 in 700)"
fi
cli ":open -t $pages/login.html?token=SMOKESECRET1#SMOKESECRET2" >/dev/null
if retry 15 eval_is "location.pathname === '/login.html' && document.readyState === 'complete'" true; then
    # A username only: no password, so no save prompt.
    cli eval 'document.getElementById("user").value = "SMOKESECRET3"; document.getElementById("f").submit(); 1' >/dev/null
    retry 10 eval_is 'document.title' 'landed POST /land/login-ok' ||
        fail "redaction: the form did not post: $(cli eval document.title)"
else
    fail "redaction: login.html did not load"
fi
cli :tab-close >/dev/null 2>&1

# --- quit
cli :quit >/dev/null 2>&1
deadline=$((SECONDS + 10))
while kill -0 "$ermine_pid" 2>/dev/null && ((SECONDS < deadline)); do
    sleep 0.2
done
if kill -0 "$ermine_pid" 2>/dev/null; then
    fail ":quit: still running after 10 s"
else
    wait "$ermine_pid"
    code=$?
    ermine_pid=
    if ((code == 0)); then
        pass ":quit: exited with 0"
    else
        fail ":quit: exit code $code"
    fi
fi

if grep -q 'panicked' "$log"; then
    fail "log has a panic: $(grep -m1 'panicked' "$log")"
else
    pass "no panic in the log"
fi

# The page above, as the log has it: its URL without query and fragment, no form value.
cef_log=$ERMINE_DIR/cache/cef/cef.log
redacted=$(grep -ac 'login.html?…#…' "$log")
if grep -aq 'SMOKESECRET' "$log" "$cef_log" 2>/dev/null; then
    fail "redaction: a secret is in the log: $(grep -aho '.\{0,60\}SMOKESECRET.\{0,20\}' "$log" "$cef_log" | head -n 2)"
elif ((redacted == 0)); then
    fail "redaction: the page's URL is not in the log at all (expected login.html?…#…)"
else
    pass "redaction: no query, fragment or form value in the log or cef.log ($redacted lines name login.html?…#…)"
fi

# Everything in the home directory is the user's alone: 0600 files, 0700 directories
# (the smoke made it with the shell's umask; Ermine tightens what it finds).
loose=$(python3 -I -B - "$ERMINE_DIR" <<'PY'
import os, stat, sys
home = sys.argv[1]
bad = []
for root, dirs, files in os.walk(home):
    for name in dirs + files:
        path = os.path.join(root, name)
        st = os.lstat(path)
        if not stat.S_ISLNK(st.st_mode) and st.st_mode & 0o077:
            bad.append("%o %s" % (st.st_mode & 0o7777, os.path.relpath(path, home)))
if os.lstat(home).st_mode & 0o077:
    bad.append("%o ." % (os.lstat(home).st_mode & 0o7777))
print(len(bad), " ".join(bad[:4]))
PY
)
entries=$(find "$ERMINE_DIR" | wc -l)
if [[ $loose == "0 " ]]; then
    pass "home directory: $entries entries, every file 0600 or tighter, every directory 0700"
else
    fail "home directory: entries others can read: $loose"
fi

# --- qt.chromium.process_model (a Chromium switch, read before CEF starts): with
# process-per-site two tabs of one site share a renderer, and site isolation stays on (a
# process still hosts one site). Each model in a fresh home directory of its own.
model_port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -I "$root/tools/testpages/serve.py" "$model_port" >"$work/model-pages.log" 2>&1 &
model_pages_pid=$!
# renderers MODEL: "<renderer processes with two tabs of one site> <site isolation state>"
renderers() {
    local home=$work/model-$1 pid n iso
    mkdir -p "$home"
    printf '"qt.chromium.process_model" = "%s"\n"content.safety.lists" = []\n' "$1" >"$home/config.toml"
    ERMINE_DIR=$home "$bundle/ermine" "http://127.0.0.1:$model_port/land/a" ':later 60000 quit' \
        >"$home/ermine.log" 2>&1 &
    pid=$!
    ERMINE_DIR=$home retry 60 has_tabs 1 &&
        ERMINE_DIR=$home cli ":open -t http://127.0.0.1:$model_port/land/b" >/dev/null &&
        ERMINE_DIR=$home retry 15 has_tabs 2
    sleep 3
    n=$("$root/tools/memstat.sh" "$pid" 2>/dev/null | grep -c ' renderer ')
    iso=$(grep -m1 -oE 'site isolation: [a-z]+' "$home/ermine.log" | sed 's/site isolation: //')
    ERMINE_DIR=$home cli :quit >/dev/null 2>&1
    local deadline=$((SECONDS + 10))
    while kill -0 "$pid" 2>/dev/null && ((SECONDS < deadline)); do
        sleep 0.2
    done
    echo "$n ${iso:-unknown}"
}
read -r per_instance _ <<<"$(renderers process-per-site-instance)"
read -r per_site per_site_iso <<<"$(renderers process-per-site)"
kill "$model_pages_pid" 2>/dev/null
if ((per_site > 0 && per_site < per_instance)) && [[ $per_site_iso == on ]]; then
    pass "process-per-site: $per_site renderers for two tabs of one site (process-per-site-instance: $per_instance), site isolation on"
else
    fail "process-per-site: $per_site renderers (process-per-site-instance: $per_instance), site isolation $per_site_iso"
fi

# A first start writes the commented starter config.toml, which changes nothing.
tpl_home=$work/template
mkdir -p "$tpl_home"
ERMINE_DIR=$tpl_home timeout 60 "$bundle/ermine" about:blank ':later 1500 quit' >"$tpl_home/ermine.log" 2>&1
if head -1 "$tpl_home/config.toml" 2>/dev/null | grep -q '^# Ermine configuration' &&
    ! grep -qv '^#\|^$' "$tpl_home/config.toml"; then
    pass "a first start writes the commented starter config.toml"
else
    fail "starter config.toml: $(head -3 "$tpl_home/config.toml" 2>&1)"
fi
# ...naming the bundle's plugins by their real paths, with config.example.toml (the same
# template under its own header) and a starter extras.toml of comments next to it.
tpl_line="#   \"python3 $bundle/plugins/python/tab_search.py\","
if grep -qxF "$tpl_line" "$tpl_home/config.toml" &&
    grep -qxF "#   \"$bundle/ermine-example-tabs\"," "$tpl_home/config.toml" &&
    head -1 "$tpl_home/config.example.toml" 2>/dev/null | grep -q '^# config.example.toml' &&
    grep -qxF "$tpl_line" "$tpl_home/config.example.toml" &&
    head -1 "$tpl_home/extras.toml" 2>/dev/null | grep -q '^# ermine-extras configuration' &&
    ! grep -qv '^#\|^$' "$tpl_home/extras.toml"; then
    pass "starter config.toml names $bundle/plugins; config.example.toml and extras.toml written"
else
    fail "starter plugin lines: $(grep -n 'plugins\|example-tabs' "$tpl_home/config.toml" 2>&1 | head -4); files: $(ls "$tpl_home")"
fi

# A config.toml of the user's without the plugin section gets it once (1.14.1), above its
# first table and the comment on it, the rest untouched; `config-offered` records it, so
# a start after the user deleted it leaves the file as it is.
offer_home=$work/offer
mkdir -p "$offer_home"
cat >"$offer_home/config.toml" <<'TOML'
"tabs.show" = "never"
"zoom.default" = "110%"

# my keys
[bindings.normal]
"<Tab>" = "tab-next"
TOML
cp "$offer_home/config.toml" "$work/offer-orig.toml"
ERMINE_DIR=$offer_home timeout 60 "$bundle/ermine" about:blank ':later 1500 quit' >"$offer_home/ermine.log" 2>&1
marker_line=$(grep -n '^# --- Plugins' "$offer_home/config.toml" | cut -d: -f1)
keys_line=$(grep -nxF '# my keys' "$offer_home/config.toml" | cut -d: -f1)
stripped=$(grep -v '^#\|^$' "$offer_home/config.toml")
if [[ $(grep -c '^# --- Plugins' "$offer_home/config.toml") == 1 && -n $keys_line ]] &&
    ((marker_line < keys_line)) &&
    grep -qxF "$tpl_line" "$offer_home/config.toml" &&
    [[ $stripped == "$(grep -v '^#\|^$' "$work/offer-orig.toml")" ]] &&
    grep -qx plugins "$offer_home/config-offered" 2>/dev/null; then
    pass "an existing config.toml gets the commented plugin section once, above its first table"
else
    fail "plugin section offer: $(head -12 "$offer_home/config.toml"); offered: $(cat "$offer_home/config-offered" 2>&1)"
fi
cp "$work/offer-orig.toml" "$offer_home/config.toml"
ERMINE_DIR=$offer_home timeout 60 "$bundle/ermine" about:blank ':later 1500 quit' >>"$offer_home/ermine.log" 2>&1
if cmp -s "$work/offer-orig.toml" "$offer_home/config.toml"; then
    pass "a deleted plugin section stays deleted (config-offered)"
else
    fail "plugin section came back: $(diff "$work/offer-orig.toml" "$offer_home/config.toml" | head -5)"
fi

# --- the plugins in the bundle: config.toml's commented startup lines, uncommented, start
# them; each registers its commands and binds its key (tab_search.py `,/`, reader.js `,r`).
plugins_ok=yes
for p in python/tab_search.py python/pass_fill.py node/reader.js sdks/python/ermine.py sdks/node/index.js; do
    [[ -f $bundle/plugins/$p ]] || plugins_ok="no $p"
done
[[ -x $bundle/ermine-example-tabs ]] || plugins_ok="no ermine-example-tabs"
if [[ $plugins_ok == yes ]]; then
    pass "bundle has plugins/ (scripts and SDKs) and ermine-example-tabs"
else
    fail "bundle plugins: $plugins_ok"
fi
plug_home=$work/plugins
mkdir -p "$plug_home"
plug_lines=$(sed -n 's/^#   \("python3 .*tab_search.py",\)$/\1/p; s/^#   \(".*ermine-example-tabs",\)$/\1/p' "$tpl_home/config.toml")
if command -v node >/dev/null; then
    plug_lines+=$'\n'$(sed -n 's/^#   \("node .*reader.js",\)$/\1/p' "$tpl_home/config.toml")
fi
printf '"content.safety.lists" = []\nstartup = [\n%s\n]\n' "$plug_lines" >"$plug_home/config.toml"
ERMINE_DIR=$plug_home "$bundle/ermine" about:blank ':later 60000 quit' >"$plug_home/ermine.log" 2>&1 &
plug_pid=$!
plug_bound() { [[ $(ERMINE_DIR=$plug_home cli ":bind $1" 2>/dev/null) == *"bound to '$2'"* ]]; }
if ERMINE_DIR=$plug_home retry 60 has_tabs 1 && retry 20 plug_bound ,/ tab-search &&
    [[ $(ERMINE_DIR=$plug_home cli ':tab-search blank' 2>&1) == "tab 1: "* ]]; then
    pass "plugin tab_search.py from the starter's startup line: :tab-search (,/) answers"
else
    fail "plugin tab_search.py: $(ERMINE_DIR=$plug_home cli ':bind ,/' 2>&1); $(grep -a 'startup' "$plug_home/ermine.log" | tail -n 3)"
fi
if [[ $(ERMINE_DIR=$plug_home cli ':tab-count' 2>&1) == *": 1"* ]]; then
    pass "plugin ermine-example-tabs: :tab-count answers"
else
    fail "plugin ermine-example-tabs: $(ERMINE_DIR=$plug_home cli ':tab-count' 2>&1)"
fi
if ! command -v node >/dev/null; then
    echo "SKIP plugin reader.js (no node)"
elif retry 20 plug_bound ,r reader; then
    pass "plugin reader.js from the starter's startup line: :reader bound to ,r"
else
    fail "plugin reader.js: $(ERMINE_DIR=$plug_home cli ':bind ,r' 2>&1); $(grep -a 'reader\|startup' "$plug_home/ermine.log" | tail -n 3)"
fi
if [[ -z $(find "$bundle/plugins" -name __pycache__) ]]; then
    pass "the Python plugins leave no __pycache__ in the bundle"
else
    fail "plugins: __pycache__ written into the bundle: $(find "$bundle/plugins" -name __pycache__)"
fi
ERMINE_DIR=$plug_home cli :quit >/dev/null 2>&1
deadline=$((SECONDS + 10))
while kill -0 "$plug_pid" 2>/dev/null && ((SECONDS < deadline)); do
    sleep 0.2
done

# --- session restore keeps the window order: three windows (1, 2, 3 tabs; the last opened
# active) saved, Ermine restarted on the session, window.list lists them as before. The
# others used to come back rotated.
ord_home=$work/order
mkdir -p "$ord_home"
printf '"content.safety.lists" = []\n"extras.enabled" = false\n"window.single" = false\n' >"$ord_home/config.toml"
ord_cli() { ERMINE_DIR=$ord_home cli "$@"; }
ord_list() { ERMINE_DIR=$ord_home jcli call window.list | pyj '" ".join(str(w["tabs"]) + ("*" if w["active"] else "") for w in v)'; }
ord_windows() { [[ $(ERMINE_DIR=$ord_home jcli call window.list | pyj 'len(v)') == "$1" ]]; }
ord_run() {
    ERMINE_DIR=$ord_home "$bundle/ermine" "$@" ':later 60000 quit' >>"$ord_home/ermine.log" 2>&1 &
    ord_pid=$!
    ERMINE_DIR=$ord_home retry 60 has_tabs 1
}
ord_quit() {
    ord_cli :quit >/dev/null 2>&1
    local deadline=$((SECONDS + 15))
    while kill -0 "$ord_pid" 2>/dev/null && ((SECONDS < deadline)); do
        sleep 0.2
    done
}
ord_run about:blank
for n in 2 3; do
    ord_cli ":open -w about:blank" >/dev/null
    retry 10 ord_windows "$n"
    for _ in $(seq 2 "$n"); do ord_cli ":open -t about:blank" >/dev/null; done
done
sleep 1
ord_before=$(ord_list)
ord_cli ':session-save order' >/dev/null
ord_quit
ord_run ':session-load order'
retry 15 ord_windows 3
sleep 2
ord_after=$(ord_list)
ord_quit
if [[ $ord_before == "3* 1 2" && $ord_after == "$ord_before" ]]; then
    pass "session restore keeps the window order and the active window ($ord_after)"
else
    fail "session restore: windows (tab counts, * active) before '$ord_before', after '$ord_after'"
fi

# --- window.single: the same three-window session restored into one window, every tab
# kept (6); `open -w` and `open -p -w` open tabs, and saving again gives one window.
# The setting is on by default (3.0.0): the config no longer turns it off.
printf '"content.safety.lists" = []\n"extras.enabled" = false\n' >"$ord_home/config.toml"
ord_tabs() { ERMINE_DIR=$ord_home jcli tabs | pyj 'str(len(v)) + " " + str(len({t["window"] for t in v})) + " " + "".join("p" if t["private"] else "n" for t in v)'; }
ord_tabs_are() { [[ $(ord_tabs) == "$1" ]]; }
ord_run ':session-load order'
if retry 15 ord_tabs_are "6 1 nnnnnn" && ord_windows 1; then
    pass "window.single: a three-window session restores into one window, all 6 tabs"
else
    fail "window.single: restore: tabs/windows/kinds '$(ord_tabs)', windows $(ord_list)"
fi
ord_cli ":open -w about:blank" >/dev/null
ord_cli ":open -p -w about:blank" >/dev/null
if retry 10 ord_tabs_are "8 1 nnnnnnnp"; then
    pass "window.single: open -w and open -p -w open tabs (one private), still one window"
else
    fail "window.single: open -w: '$(ord_tabs)'"
fi
# Private or ordinary is inherited from where a tab starts (3.0.0): a typed `open -t` and
# `open -w` from the private tab are private with it; `ermine-cli open` (RPC, from outside)
# is ordinary.
ord_cli ":open -t about:blank" >/dev/null
ord_cli ":open -w about:blank" >/dev/null
if retry 10 ord_tabs_are "10 1 nnnnnnnppp"; then
    pass "a tab opened from a private tab is private (open -t, open -w)"
else
    fail "private inheritance: '$(ord_tabs)'"
fi
ERMINE_DIR=$ord_home jcli open about:blank >/dev/null
if retry 10 ord_tabs_are "11 1 nnnnnnnpppn"; then
    pass "a tab opened from outside (ermine-cli open) is ordinary, in front of a private tab"
else
    fail "outside open: '$(ord_tabs)'"
fi
ord_cli ':session-save order' >/dev/null
ord_quit
ord_run ':session-load order'
if retry 15 ord_tabs_are "8 1 nnnnnnnn"; then
    pass "window.single: saved again it is one window without the private tabs (8 tabs)"
else
    fail "window.single: second restore: '$(ord_tabs)'"
fi
ord_quit

# window.fullscreen: the window opens fullscreen (the page as wide as the screen; X11 needs a
# window manager for it, so openbox runs for this check only), `fullscreen --leave` (what
# Escape runs) leaves it so, and `:fullscreen` leaves it.
if command -v openbox >/dev/null; then
    openbox >"$work/openbox.log" 2>&1 &
    wm_pid=$!
    fs_home=$work/fullscreen
    mkdir -p "$fs_home"
    printf '"window.fullscreen" = true\n' >"$fs_home/config.toml"
    ERMINE_DIR=$fs_home "$bundle/ermine" about:blank ':later 60000 quit' >"$fs_home/ermine.log" 2>&1 &
    fs_pid=$!
    fs_full() { [[ $(ERMINE_DIR=$fs_home cli eval 'innerWidth >= screen.width' 2>/dev/null) == "$1" ]]; }
    if ERMINE_DIR=$fs_home retry 60 has_tabs 1 && retry 10 fs_full true; then
        ERMINE_DIR=$fs_home cli ':fullscreen --leave' >/dev/null
        sleep 1
        if fs_full true; then
            ERMINE_DIR=$fs_home cli ':fullscreen' >/dev/null
            if retry 10 fs_full false; then
                pass "window.fullscreen: opens fullscreen, fullscreen --leave keeps it, :fullscreen leaves"
            else
                fail "window.fullscreen: :fullscreen did not leave fullscreen"
            fi
        else
            fail "window.fullscreen: fullscreen --leave (Escape) left window fullscreen"
        fi
    else
        fail "window.fullscreen: the window did not open fullscreen ($(ERMINE_DIR=$fs_home cli eval 'innerWidth + "/" + screen.width' 2>&1))"
    fi
    ERMINE_DIR=$fs_home cli :quit >/dev/null 2>&1
    deadline=$((SECONDS + 10))
    while kill -0 "$fs_pid" 2>/dev/null && ((SECONDS < deadline)); do
        sleep 0.2
    done
    kill "$wm_pid" 2>/dev/null
else
    echo "SKIP window.fullscreen (no openbox)"
fi

# --- content.retention.*: a site not kept is forgotten forget_after after its last tab
# closed (cookies, local storage, history), a kept one stays, and the startup sweep forgets
# a site whose last visit is older. localhost and 127.0.0.1 are two sites.
# ERMINE_TEST_RETENTION_SECONDS makes the minutes seconds. A fresh home directory.
ret_port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -I "$root/tools/testpages/serve.py" "$ret_port" >"$work/ret-pages.log" 2>&1 &
ret_pages_pid=$!
export ERMINE_DIR=$work/retention
mkdir -p "$ERMINE_DIR"
cat >"$ERMINE_DIR/config.toml" <<'TOML'
"auto_save.session" = true
"content.safety.lists" = []
[content.retention]
forget_after = 3
keep = ["127.0.0.1"]
TOML
ret_a=http://localhost:$ret_port/land/a
ret_b=http://127.0.0.1:$ret_port/land/b
ret_log=$work/retention.log
set_js='document.cookie = "c=1; max-age=86400"; localStorage.setItem("k", "v"); document.cookie + "/" + localStorage.getItem("k")'
read_js='document.cookie + "/" + localStorage.getItem("k")'
loaded() { eval_is "location.href === '$1' && document.readyState === 'complete'" true; }
ret_start() {
    ERMINE_TEST_RETENTION_SECONDS=1 "$bundle/ermine" "$@" ':later 60000 quit' >>"$ret_log" 2>&1 &
    ermine_pid=$!
    retry 60 has_tabs 1
}
ret_quit() {
    cli :quit >/dev/null 2>&1
    local deadline=$((SECONDS + 10))
    while kill -0 "$ermine_pid" 2>/dev/null && ((SECONDS < deadline)); do
        sleep 0.2
    done
    ermine_pid=
}
ret_start "$ret_a" && retry 15 loaded "$ret_a"
a_set=$(cli eval "$set_js")
cli ":open -t $ret_b" >/dev/null && retry 15 loaded "$ret_b"
b_set=$(cli eval "$set_js")
cli close 1 >/dev/null
if [[ $a_set == c=1/v && $b_set == c=1/v ]] &&
    retry 15 grep -q 'retention: forgot localhost (cookies 1, storage, history 1)' "$ret_log"; then
    pass "$(grep -m1 -o 'retention: forgot localhost.*' "$ret_log") 3 s after its tab closed"
else
    fail "retention: localhost not forgotten (set: '$a_set' '$b_set'): $(grep 'retention:' "$ret_log" | tail -n 3)"
fi
cli ":open -t ermine://history" >/dev/null && sleep 1
hist=$(cli text 2>/dev/null)
cli ":open $ret_a" >/dev/null && retry 15 loaded "$ret_a"
a_after=$(cli eval "$read_js")
cli focus 1 >/dev/null && sleep 0.5
b_after=$(cli eval "$read_js")
if [[ $a_after == /null && $b_after == c=1/v && $hist == *'/land/b'* && $hist != *'/land/a'* ]]; then
    pass "retention: localhost's cookie, storage and history gone; 127.0.0.1 (kept) keeps '$b_after'"
else
    fail "retention: localhost after: '$a_after' (expected /null), 127.0.0.1: '$b_after', history: $(grep -o '/land/[ab]' <<<"$hist" | tr '\n' ' ')"
fi
# The startup sweep: A stored again, its tab closed, quit before the timer; 4 s later the
# next start forgets it (the session restores B's tab only).
cli focus 2 >/dev/null && sleep 0.5
cli eval "$set_js" >/dev/null
cli close 2 >/dev/null
ret_quit
sleep 4
ret_start && sleep 2
startup_line=$(grep -c 'retention: forgot localhost' "$ret_log")
cli ":open -t $ret_a" >/dev/null && retry 15 loaded "$ret_a"
a_restart=$(cli eval "$read_js")
if ((startup_line == 2)) && [[ $a_restart == /null ]]; then
    pass "retention: the startup sweep forgot localhost: $(grep -o 'retention: forgot localhost.*' "$ret_log" | tail -n 1)"
else
    fail "retention: startup sweep: $startup_line lines, localhost after the restart '$a_restart'"
fi
ret_quit
kill "$ret_pages_pid" 2>/dev/null

# --- phishing and malware warnings (content.safety.*), in a fresh home directory. A block
# list in malware-filter's syntax (a local file: remote lists must be https) names
# bad.ermine-test.com and one URL of www.ermine-test.com: a navigation there lands on
# ermine://warning, whose "Continue once" (click-element) loads the page. The fake
# Microsoft sign-in fixture is warned about on login.ermine-test.com, not on a host in
# content.safety.signin_hosts. The clipboard fixture (on 127.0.0.1: navigator.clipboard
# needs a secure context) has its write without user activation refused, its copy button
# copy a URL, and its "I am not a robot" command taken back with a warning. After five
# visits to ermine-test.com, ermlne-test.com is a look-alike; ermine-test.com is not.
saf_port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -I "$root/tools/testpages/serve.py" "$saf_port" >"$work/safety-pages.log" 2>&1 &
saf_pages_pid=$!
export ERMINE_DIR=$work/safety
mkdir -p "$ERMINE_DIR"
printf '"content.safety.lists" = ["file://%s/tools/testpages/safety/list.txt"]\n"content.safety.signin_hosts" = ["sso.ermine-test.com"]\n' \
    "$root" >"$ERMINE_DIR/config.toml"
saf_log=$work/safety.log
# The frames module at debug: the cross-site frame checks below read its attach lines.
RUST_LOG=$RUST_LOG,ermine::shell::frames=debug "$bundle/ermine" "--host-resolver-rules=MAP *.ermine-test.com:80 127.0.0.1:$saf_port, MAP *.ermine-test.com:443 127.0.0.1:$https_port, MAP *.ermlne-test.com:80 127.0.0.1:$saf_port, MAP *.ermlne-test.com:443 127.0.0.1:$https_port" \
    about:blank ':later 180000 quit' >"$saf_log" 2>&1 &
ermine_pid=$!
retry 60 has_tabs 1
on_warning() { [[ $(cli eval location.href 2>/dev/null) == ermine://warning* ]]; }
href_is() { eval_is location.href "$1"; }
results() { cli eval 'JSON.stringify(window.results)' 2>/dev/null; }
result_is() { [[ $(results) == *"\"$1\":\"$2\""* ]]; }
if retry 15 grep -q 'safety: built 1 block lists: 1 hosts, 1 URLs' "$saf_log"; then
    pass "safety lists: the local list read (1 host, 1 URL)"
else
    fail "safety lists: not built: $(grep 'safety' "$saf_log" | tail -n 3)"
fi
cli ":open http://bad.ermine-test.com/land/x" >/dev/null
if retry 10 on_warning &&
    [[ $(cli eval "document.body.innerText.includes('Ermine smoke test list')") == true ]]; then
    pass "safety lists: bad.ermine-test.com lands on ermine://warning naming the list"
else
    fail "safety lists: bad.ermine-test.com: now on $(cli eval location.href)"
fi
cli :click-element id continue >/dev/null
if retry 10 href_is http://bad.ermine-test.com/land/x; then
    pass "safety warning: Continue once (click-element) reaches the page"
else
    fail "safety warning: Continue once: now on $(cli eval location.href)"
fi
cli ":open http://www.ermine-test.com/land/listed?x=1" >/dev/null
if retry 10 on_warning; then
    pass "safety lists: a listed URL of an unlisted host is warned about"
else
    fail "safety lists: www.ermine-test.com/land/listed: now on $(cli eval location.href)"
fi
cli ":open http://login.ermine-test.com/safety/signin.html" >/dev/null
if retry 10 on_warning && [[ $(cli eval "document.title") == "Fake Microsoft sign-in" ]]; then
    pass "fake sign-in: the Microsoft look-alike on login.ermine-test.com is warned about"
else
    fail "fake sign-in: login.ermine-test.com: now on $(cli eval location.href)"
fi
cli ":open http://sso.ermine-test.com/safety/signin.html" >/dev/null
retry 10 href_is http://sso.ermine-test.com/safety/signin.html && sleep 2
if href_is http://sso.ermine-test.com/safety/signin.html; then
    pass "fake sign-in: the same page on a content.safety.signin_hosts host is not"
else
    fail "fake sign-in: sso.ermine-test.com: now on $(cli eval location.href)"
fi
cli ":open http://127.0.0.1:$saf_port/safety/clipboard.html" >/dev/null
retry 10 eval_is "location.pathname === '/safety/clipboard.html' && document.readyState === 'complete'" true
if retry 5 result_is load 'refused NotAllowedError'; then
    pass "clipboard: a write without user activation refused"
else
    fail "clipboard: the write on load: $(results)"
fi
cli :click-element id benign >/dev/null
if retry 5 result_is benign copied && sleep 1 && ! on_warning; then
    pass "clipboard: a copy button's URL copied, no warning"
else
    fail "clipboard: benign copy: $(results), now on $(cli eval location.href)"
fi
cli :click-element id install >/dev/null
if retry 5 result_is install copied && sleep 1 && ! on_warning; then
    pass "clipboard: an install line the page shows (curl | sh) copied, no warning"
else
    fail "clipboard: shown install line: $(results), now on $(cli eval location.href)"
fi
cli :click-element id trap >/dev/null
if retry 10 on_warning && retry 5 grep -qE 'safety: (a page copied a command \(it runs PowerShell\); taken off the clipboard|took the command off the clipboard)' "$saf_log"; then
    pass "clipboard: the 'I am not a robot' command taken off the clipboard, ermine://warning shown"
else
    fail "clipboard: trap: now on $(cli eval location.href); $(grep -a 'safety: .*clipboard\|copied a command' "$saf_log" | tail -n 4)"
fi
for i in 1 2 3 4 5; do
    cli ":open http://www.ermine-test.com/land/visit$i" >/dev/null
    retry 10 href_is "http://www.ermine-test.com/land/visit$i"
done
cli ":open http://www.ermlne-test.com/land/x" >/dev/null
lookalike_ok=no
retry 10 on_warning &&
    retry 5 grep -q 'safety warning: ermlne-test.com looks like ermine-test.com' "$saf_log" && lookalike_ok=yes
cli ":open http://other.ermine-test.com/land/y" >/dev/null
if [[ $lookalike_ok == yes ]] && retry 10 href_is http://other.ermine-test.com/land/y; then
    pass "look-alike: ermlne-test.com warned about after 5 visits to ermine-test.com, ermine-test.com not"
else
    fail "look-alike: ermlne-test.com warned: $lookalike_ok; now on $(cli eval location.href); $(grep -a 'safety' "$saf_log" | tail -n 4)"
fi

# --- cross-site frames (tools/testpages/xframe.html on 127.0.0.1 framing localhost, another
# site, so an out-of-process iframe under site isolation): the frame is attached through
# DevTools before its first document, gets the page scripts and is resumed. Its text field
# enters insert mode and takes typed letters (a bound key types, it does not run); a click
# on the page's button leaves insert mode; the same-origin frame works as before. A fake
# sign-in and a clipboard trap in such a frame are warned about, naming the frame's host.
modes=$work/frame-modes.txt
: >"$modes"
timeout 120 "$bundle/ermine-cli" events mode.entered mode.left >>"$modes" 2>&1 &
modes_pid=$!
xf=http://127.0.0.1:$saf_port/xframe.html
frame_is() { eval_is "window.results && window.results.$1 && window.results.$1.$2" "$3"; }
mode_lines() { wc -l <"$modes"; }
# mode_after N EVENT: an event line containing EVENT came after line N.
mode_after() { tail -n +$(($1 + 1)) "$modes" | grep -q "$2"; }
cli ":open $xf" >/dev/null
if retry 15 frame_is cross loaded true && frame_is same loaded true &&
    grep -q 'frame attached' "$saf_log" && grep -q 'frame resumed' "$saf_log"; then
    attach=$(sed 's/\x1b\[[0-9;]*m//g' "$saf_log" | grep -o 'frame resumed.*elapsed=[^ ]*' | tail -n 1 | grep -o 'elapsed=.*')
    pass "cross-site frame: attached and resumed (it loaded; its page scripts show in the insert-mode checks below); same-origin frame too ($attach)"
else
    fail "cross-site frame: results $(cli eval 'JSON.stringify(window.results)'); $(grep -a 'frames' "$saf_log" | tail -n 3)"
fi
n=$(mode_lines)
cli :click-element id cross >/dev/null
if retry 5 mode_after "$n" '"mode":"insert"' && retry 5 frame_is cross focused true; then
    pass "cross-site frame: focusing its text field enters insert mode"
else
    fail "cross-site frame: click on its field: mode events $(tail -n +$((n + 1)) "$modes" | tr '\n' ' '), $(cli eval 'JSON.stringify(window.results.cross)')"
fi
if command -v xdotool >/dev/null; then
    xdotool type --delay 50 jd
    if retry 5 frame_is cross value jd && [[ $(cli eval location.href) == "$xf" ]]; then
        pass "cross-site frame: j and d (bound) typed into its field, nothing run"
    else
        fail "cross-site frame: typing jd: $(cli eval 'JSON.stringify(window.results.cross)'), now on $(cli eval location.href)"
    fi
else
    fail "cross-site frame: no xdotool to type with"
fi
n=$(mode_lines)
cli :click-element id plain >/dev/null
if retry 5 mode_after "$n" 'mode.left'; then
    pass "cross-site frame: a click on the page's button leaves insert mode"
else
    fail "cross-site frame: click on the button: mode events $(tail -n +$((n + 1)) "$modes" | tr '\n' ' ')"
fi
n=$(mode_lines)
cli :click-element id same >/dev/null
ok=no
retry 5 mode_after "$n" '"mode":"insert"' && ok=yes
n=$(mode_lines)
cli :click-element id plain >/dev/null
if [[ $ok == yes ]] && retry 5 mode_after "$n" 'mode.left'; then
    pass "same-origin frame: its field enters insert mode, the page's button leaves it"
else
    fail "same-origin frame: entered: $ok; then $(tail -n +$((n + 1)) "$modes" | tr '\n' ' ')"
fi
kill "$modes_pid" 2>/dev/null
cli ":open $xf?src=http://login.ermine-test.com/safety/signin.html" >/dev/null
if retry 10 on_warning && retry 5 eval_is "document.body.innerText.includes('login.ermine-test.com shows a page dressed') && document.body.innerText.includes('In a frame of')" true; then
    pass "fake sign-in in a cross-site frame: warned about, naming the frame's host"
else
    fail "fake sign-in in a frame: now on $(cli eval location.href)"
fi
cli ":open $xf?src=safety/clipboard.html%3Fbig%3Dtrap" >/dev/null
retry 10 frame_is clip 'results.load' 'refused NotAllowedError'
cli :click-element id cross >/dev/null
if retry 10 on_warning && retry 5 eval_is "document.body.innerText.includes('localhost') && document.body.innerText.includes('In a frame of')" true; then
    pass "clipboard trap in a cross-site frame: taken back, ermine://warning names localhost"
else
    fail "clipboard trap in a frame: now on $(cli eval location.href); $(grep -a 'copied a command' "$saf_log" | tail -n 2)"
fi

cli ":open ermine://security" >/dev/null
if retry 10 eval_is "['continued once', 'bad.ermine-test.com', 'login.ermine-test.com', 'clipboard.html', 'ermlne-test.com'].every(t => document.body.innerText.includes(t))" true; then
    pass "ermine://security lists this run's warnings"
else
    fail "ermine://security: $(cli text | head -c 600)"
fi
ret_quit
kill "$saf_pages_pid" 2>/dev/null
if grep -q 'panicked' "$saf_log"; then
    fail "safety log has a panic: $(grep -m1 'panicked' "$saf_log")"
fi

# --- saved logins (passwords.save, :password-fill, ermine://passwords) against the test
# store (ERMINE_TEST_PASSWORD_STORE: one plain-text file, tests only), in a fresh home
# directory and at trace level, so the last check (the test password is nowhere in the
# log) covers every key, mode and DevTools line. http on this machine (127.0.0.1,
# localhost) may be saved; www.ermine-test.com is http to "another machine" and is not
# offered. One login is saved beforehand for localhost, the frame of login-frame.html.
pw_port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -I "$root/tools/testpages/serve.py" "$pw_port" >"$work/pw-pages.log" 2>&1 &
pw_pages_pid=$!
export ERMINE_DIR=$work/pw
mkdir -p "$ERMINE_DIR"
printf '"content.safety.lists" = []\n' >"$ERMINE_DIR/config.toml"
pw_store=$work/pwstore
mkdir -p "$pw_store"
pw_secret=Erm1neT3stS3cret
pw_b64=$(printf %s "$pw_secret" | base64)
pw_top=http://127.0.0.1:$pw_port
pw_local=http://localhost:$pw_port
printf '[{"origin": "%s", "user": "framed", "password": "frame-%s"}]\n' "$pw_local" "$pw_secret" >"$pw_store/passwords.json"
pw_log=$work/passwords.log
ERMINE_TEST_PASSWORD_STORE=$pw_store RUST_LOG=ermine=trace "$bundle/ermine" \
    "--host-resolver-rules=MAP *.ermine-test.com:80 127.0.0.1:$pw_port, MAP *.ermine-test.com:443 127.0.0.1:$https_port" \
    about:blank ':later 180000 quit' >"$pw_log" 2>&1 &
ermine_pid=$!
retry 60 has_tabs 1
# stored ORIGIN USER: the test store holds that login.
stored() {
    python3 -I -B -c 'import json, sys
entries = json.load(open(sys.argv[1]))
sys.exit(0 if any(e["origin"] == sys.argv[2] and e["user"] == sys.argv[3] for e in entries) else 1)' \
        "$pw_store/passwords.json" "$1" "$2"
}
# A prompt is up when :prompt-accept is not refused.
answer() { retry "${2:-10}" cli ":prompt-accept $1" >/dev/null 2>&1; }
no_prompt() { sleep 3 && ! cli ':prompt-accept no' >/dev/null 2>&1; }
pw_loaded() { eval_is "location.href.startsWith('$1') && document.readyState === 'complete'" true; }
# set_fields ID=VALUE...: what typing does (the native setter and an input event each).
set_fields() {
    local js="(() => { const d = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');"
    local kv
    for kv in "$@"; do
        js+=" { const el = document.getElementById('${kv%%=*}'); el.focus(); d.set.call(el, ${kv#*=});"
        js+=" el.dispatchEvent(new Event('input', {bubbles: true})); }"
    done
    cli eval "$js return true; })()" >/dev/null
}
pw="atob('$pw_b64')"
asked() { grep -c 'passwords: asking to save' "$pw_log"; }

cli ":open $pw_top/login.html" >/dev/null
retry 15 pw_loaded "$pw_top/login.html"
if command -v xdotool >/dev/null; then
    # Typed for real: the key lines of the trace log must not hold the letters.
    cli :click-element id user >/dev/null && sleep 0.5 && xdotool type --delay 30 amy
    cli :click-element id pass >/dev/null && sleep 0.5 && xdotool type --delay 30 "$pw_secret"
    retry 5 eval_is "results.user === 'amy' && results.passLen === ${#pw_secret}" true ||
        set_fields "user='amy'" "pass=$pw"
else
    set_fields "user='amy'" "pass=$pw"
fi
cli :click-element id go >/dev/null
if answer yes && retry 5 stored "$pw_top" amy && retry 5 pw_loaded "$pw_top/land/login-ok"; then
    pass "passwords: a form login submitted asks to save, y stores $pw_top amy"
else
    fail "passwords: classic login: store $(cat "$pw_store/passwords.json"); $(grep -a 'passwords' "$pw_log" | tail -n 3)"
fi
cli ":open $pw_top/login.html" >/dev/null
retry 15 pw_loaded "$pw_top/login.html"
cli :password-fill >/dev/null
if retry 5 eval_is "results.user === 'amy' && results.passLen === ${#pw_secret} && results.inputs >= 2 && results.changes >= 2 && pass.value === $pw" true; then
    pass "passwords: :password-fill fills username and password, the page sees input and change events"
else
    fail "passwords: fill: $(cli eval 'JSON.stringify(results)'); $(grep -a 'password' "$pw_log" | tail -n 2)"
fi

# A React-like login: no form, a button's click and a fetch.
cli ":open $pw_top/login-js.html" >/dev/null
retry 15 pw_loaded "$pw_top/login-js.html"
set_fields "user='bob'" "pass=$pw"
cli :click-element id go >/dev/null
if answer yes && retry 5 stored "$pw_top" bob && eval_is 'results.sent' 200; then
    pass "passwords: a form-less login (click, fetch) asks to save, y stores bob"
else
    fail "passwords: script login: sent $(cli eval 'results.sent'); store $(cat "$pw_store/passwords.json")"
fi
cli ":open $pw_top/login-js.html" >/dev/null
retry 15 pw_loaded "$pw_top/login-js.html"
cli :password-fill >/dev/null
# Two logins of the origin: the choice (amy, bob); 2 is bob. The page's own state must
# have taken the values, which a plain `el.value = x` would not give it.
if answer 2 && retry 5 eval_is "results.state.user === 'bob' && results.state.pass === $pw" true; then
    pass "passwords: two logins ask which; the React-like page's state took the filled values"
else
    fail "passwords: choice fill: $(cli eval 'JSON.stringify(results.state.user)')"
fi

# A two-step login: the username's page, then the password's.
cli ":open $pw_top/login-step1.html" >/dev/null
retry 15 pw_loaded "$pw_top/login-step1.html"
set_fields "user='carol@example.com'"
cli :click-element id go >/dev/null
retry 15 pw_loaded "$pw_top/login-step2.html"
set_fields "pass=$pw"
cli :click-element id go >/dev/null
if answer yes && retry 5 stored "$pw_top" carol@example.com; then
    pass "passwords: a two-step login saves the first page's username with the second's password"
else
    fail "passwords: two-step: store $(cat "$pw_store/passwords.json"); $(grep -a 'passwords' "$pw_log" | tail -n 3)"
fi

# A cross-site frame (localhost in a 127.0.0.1 page): filled with the frame's login, never
# one of the page's three.
cli ":open $pw_top/login-frame.html" >/dev/null
retry 15 pw_loaded "$pw_top/login-frame.html"
retry 15 eval_is '!!(window.results && results.frame)' true
cli :password-fill >/dev/null
if retry 5 eval_is "results.frame.user === 'framed' && results.frame.passLen === $((${#pw_secret} + 6))" true; then
    pass "passwords: a cross-site frame is filled with its own origin's login"
else
    fail "passwords: frame fill: $(cli eval 'JSON.stringify(results.frame)'); $(grep -a 'password' "$pw_log" | tail -n 3)"
fi

# N: never for this site.
cli ":open $pw_local/login.html" >/dev/null
retry 15 pw_loaded "$pw_local/login.html"
set_fields "user='dave'" "pass=$pw"
cli :click-element id go >/dev/null
answer '--save no'
cli ":open $pw_local/login.html" >/dev/null
retry 15 pw_loaded "$pw_local/login.html"
set_fields "user='dave'" "pass=$pw"
cli :click-element id go >/dev/null
# The never list is in the encrypted store since 2.0; ermine://passwords lists it.
never_list() {
    cli ":open -t ermine://passwords" >/dev/null
    retry 10 eval_is "location.href.startsWith('ermine://passwords')" true
    cli eval "(document.querySelector('table.never') || {innerText: ''}).innerText"
    cli :tab-close >/dev/null
}
never_now=$(no_prompt && ! stored "$pw_local" dave && never_list)
if [[ $never_now == *"$pw_local"* && ! -e $ERMINE_DIR/passwords-never ]]; then
    pass "passwords: N puts the site on the never list (in the store); its next login is not offered"
else
    fail "passwords: never: list '$never_now', file $([[ -e $ERMINE_DIR/passwords-never ]] && echo exists || echo none); $(grep -a 'passwords' "$pw_log" | tail -n 3)"
fi

# Nothing offered over http to another machine, nor in a private tab.
before=$(asked)
cli ":open http://www.ermine-test.com/login.html" >/dev/null
retry 20 pw_loaded "http://www.ermine-test.com/login.html"
set_fields "user='erin'" "pass=$pw"
cli :click-element id go >/dev/null
if retry 10 grep -q 'Not saving the password: www.ermine-test.com is not https' "$pw_log" && no_prompt; then
    pass "passwords: an http login on another host is not offered (a statusbar note says why)"
else
    fail "passwords: http: now on $(cli eval location.href); $(grep -a 'passwords\|Not saving' "$pw_log" | tail -n 3)"
fi
cli ":open -p $pw_top/login.html" >/dev/null
retry 15 pw_loaded "$pw_top/login.html"
set_fields "user='frank'" "pass=$pw"
cli :click-element id go >/dev/null
if retry 10 pw_loaded "$pw_top/land/login-ok" && no_prompt && [[ $(asked) -eq $before ]] && ! stored "$pw_top" frank; then
    pass "passwords: a private tab offers nothing"
else
    fail "passwords: private: asked $(asked) (before $before); now on $(cli eval location.href)"
fi
cli :tab-close >/dev/null
# Back in the first window (on the http page's landing).
retry 10 eval_is 'location.pathname' /land/login-ok

# ermine://passwords lists the logins (no passwords) and deletes one.
on_pw_page() {
    local out
    out=$(cli ":open ermine://passwords" 2>&1) || echo "  (:open ermine://passwords: $out)"
    retry 5 eval_is 'location.href' ermine://passwords/
}
retry 15 on_pw_page
lists_logins() { eval_is "['amy', 'bob', 'carol@example.com', 'framed', '$pw_top', '$pw_local'].every(t => document.body.innerText.includes(t)) && !document.body.innerHTML.includes('$pw_secret')" true; }
if retry 10 lists_logins; then
    pass "ermine://passwords lists origins and usernames, no password"
else
    fail "ermine://passwords: $(cli text | head -c 600)"
fi
del=$(cli eval "[...document.querySelectorAll('a.act')].find(a => a.closest('tr').textContent.includes('amy')).id")
cli ":click-element id $del" >/dev/null
gone() { ! stored "$pw_top" amy && eval_is "location.href === 'ermine://passwords/' && !document.body.innerText.includes('amy') && document.body.innerText.includes('bob')" true; }
if retry 10 gone; then
    pass "ermine://passwords: its delete link deletes the login ($del)"
else
    fail "ermine://passwords delete: store $(cat "$pw_store/passwords.json"); page $(cli text | head -c 300)"
fi
ret_quit
kill "$pw_pages_pid" 2>/dev/null
if grep -qF "$pw_secret" "$pw_log"; then
    fail "passwords: the test password is in the log: $(grep -aF "$pw_secret" "$pw_log" | head -n 2 | cut -c1-160)"
elif [[ $(wc -l <"$pw_log") -gt 100 ]]; then
    pass "passwords: the test password is nowhere in the trace log ($(wc -l <"$pw_log") lines)"
else
    fail "passwords: the trace log is too short to tell: $(wc -l <"$pw_log") lines"
fi
if grep -q 'panicked' "$pw_log"; then
    fail "passwords log has a panic: $(grep -m1 'panicked' "$pw_log")"
fi

# --- the external editor on Linux (3.15.3): `$EDITOR` a terminal editor opens in a
# terminal, and with no terminal and a default application that runs in one (megabox's
# vim.desktop) the statusbar says so instead of xdg-open opening nothing. Ermine's $PATH is
# a folder of links to the system's programs without any terminal or Ply (never the
# user's Ply session on megabox); a check links the terminal it wants into it.
ed_home=$work/edit
ed_bin=$ed_home/bin
mkdir -p "$ed_bin" "$ed_home/data/applications" "$ed_home/xdgconfig" "$ed_home/home"
printf '"content.safety.lists" = []\n"extras.enabled" = false\n' >"$ed_home/config.toml"
ed_terminals='st xterm alacritty kitty foot wezterm ghostty urxvt x-terminal-emulator ply plyd gvim'
for dir in /usr/local/bin /usr/bin /bin; do
    for f in "$dir"/*; do
        name=${f##*/}
        [[ -e $ed_bin/$name || " $ed_terminals " == *" $name "* ]] && continue
        ln -s "$f" "$ed_bin/$name" 2>/dev/null
    done
done
# The "editor": notes the file it got and whether it had a terminal, then edits it (a
# comment for config.toml, a new URL for edit-url's file); while `block` exists it waits
# first. Its paths are written in: a Ply pane gets plyd's environment, not Ermine's.
cat >"$ed_home/fake-editor" <<SH
#!/bin/sh
trap 'echo hup >>"$ed_home/mark"; exit 1' HUP
printf 'file=%s tty=%s\n' "\$1" "\$(tty 2>/dev/null || echo none)" >>"$ed_home/mark"
while [ -e "$ed_home/block" ]; do sleep 0.2; done
case \$1 in
*.toml) printf '\n# edited in a terminal\n' >>"\$1" ;;
*) printf '%s\n' "$pages/land/edited-url" >"\$1" ;;
esac
SH
chmod +x "$ed_home/fake-editor"
# A default application for text that runs in a terminal, as vim.desktop does. xdg-mime
# takes a mimeapps.list default only when its Exec program is installed: `cat` is.
printf '[Desktop Entry]\nType=Application\nName=Term\nExec=cat %%F\nTerminal=true\nMimeType=text/plain;\n' \
    >"$ed_home/data/applications/termvim.desktop"
printf '[Default Applications]\ntext/plain=termvim.desktop\napplication/toml=termvim.desktop\n' \
    >"$ed_home/xdgconfig/mimeapps.list"
ed_cli() { ERMINE_DIR=$ed_home cli "$@"; }
# HOME is a folder of its own, so the Ply check below finds only the Ply it starts there.
EDITOR=$ed_home/fake-editor VISUAL= HOME=$ed_home/home \
    PATH=$ed_bin XDG_DATA_HOME=$ed_home/data XDG_CONFIG_HOME=$ed_home/xdgconfig \
    XDG_CURRENT_DESKTOP= ERMINE_DIR=$ed_home "$bundle/ermine" about:blank ':later 180000 quit' \
    >>"$ed_home/ermine.log" 2>&1 &
ed_pid=$!
ERMINE_DIR=$ed_home retry 60 has_tabs 1
ed_marked() { grep -q "$1" "$ed_home/mark" 2>/dev/null; }
# The statusbar messages, through the `message` event: an editor's failure is shown, not
# logged. ed_said LINE TEXT: a message after line LINE has TEXT.
ed_msgs=$ed_home/messages.jsonl
ERMINE_DIR=$ed_home python3 -I -B - "$root/sdks/python" >"$ed_msgs" 2>"$ed_home/messages.err" <<'PY' &
import json, sys
sys.path.insert(0, sys.argv[1])
import ermine
e = ermine.connect()
e.on("message")(lambda d: print(json.dumps(d, sort_keys=True), flush=True))
print(json.dumps({"ready": True}), flush=True)
e.wait()
PY
ed_msgs_pid=$!
retry 10 grep -q ready "$ed_msgs" || fail ":config-edit: no message subscriber: $(head -c 300 "$ed_home/messages.err")"
ed_said() { tail -n +$(($1 + 1)) "$ed_msgs" | grep -q "$2"; }
# A Ply tab comes first, when the run names a Ply build (`SMOKE_PLY_BIN`, a folder with
# `ply` and `plyd`; skipped otherwise, so a run on megabox never meets the user's Ply). Its
# plyd and window live in this check's HOME and close with it. The editor runs in a new
# tab of the live session, Ermine reads the file when the tab's command ends (the done
# file, `ply run` returns at once), and a tab closed under the editor is a failed edit.
if [[ -n ${SMOKE_PLY_BIN:-} && -x $SMOKE_PLY_BIN/ply ]]; then
    ed_ply() { HOME=$ed_home/home PATH=$SMOKE_PLY_BIN:$PATH "$SMOKE_PLY_BIN/ply" "$@"; }
    ed_ply run edit --new --tab -- /bin/sh -c 'sleep 600' >/dev/null 2>"$ed_home/ply.err"
    ed_ply_live() { ed_ply ls --json 2>/dev/null | pyj 'any(s["name"] == "edit" and s["live"] for s in v)' | grep -q True; }
    if retry 30 ed_ply_live; then
        ln -sf "$SMOKE_PLY_BIN/ply" "$ed_bin/ply"
        rm -f "$ed_home/mark"
        n=$(wc -l <"$ed_home/ermine.log")
        m=$(wc -l <"$ed_msgs")
        ed_cli :config-edit >/dev/null
        if retry 20 ed_marked "file=$ed_home/config.toml tty=/dev/pts/" &&
            retry 10 grep -q "# edited in a terminal" "$ed_home/config.toml" &&
            ! tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -q "config-edit:" &&
            ! ed_said "$m" "Editor did quit\|Editor was killed"; then
            pass ":config-edit: \$EDITOR ran in a new tab of the live Ply session"
        else
            fail ":config-edit in Ply: mark '$(cat "$ed_home/mark" 2>/dev/null)'; log: $(tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -m2 'config-edit\|Editor'); ply: $(head -c 300 "$ed_home/ply.err")"
        fi
        # The tab closed while the editor still runs: the shell's trap reports 129.
        touch "$ed_home/block"
        rm -f "$ed_home/mark"
        n=$(wc -l <"$ed_home/ermine.log")
        m=$(wc -l <"$ed_msgs")
        ed_cli :config-edit >/dev/null
        ed_pane=
        if retry 20 ed_marked "tty=/dev/pts/"; then
            ed_pane=$(ed_ply ls --json | pyj '[p["id"] for s in v for t in s["tabs"] for p in t["panes"] if p["name"] == "ermine edit"][0]')
            ed_ply close-pane "$ed_pane" --session edit >/dev/null 2>&1
        fi
        if [[ -n $ed_pane ]] && retry 15 ed_said "$m" "Editor did quit abnormally (status 129)" &&
            retry 5 ed_marked "^hup"; then
            pass ":config-edit in Ply: closing the editor's tab is reported (status 129), and the editor got SIGHUP"
        else
            fail ":config-edit in Ply, tab closed: pane '$ed_pane', mark '$(tr '\n' ' ' <"$ed_home/mark" 2>/dev/null)', messages: $(tail -n +$((m + 1)) "$ed_msgs" | head -c 300)"
        fi
        rm -f "$ed_home/block" "$ed_bin/ply"
    else
        fail ":config-edit in Ply: no live session; $(head -c 300 "$ed_home/ply.err")"
    fi
    # The window (`ply attach`) outlives `daemon stop` (Ply 3.29.2): it is this check's own,
    # so it goes too.
    ed_ply daemon stop --force >/dev/null 2>&1
    pkill -f "^$SMOKE_PLY_BIN/ply attach edit" 2>/dev/null
    ed_ply_gone() { ! pgrep -f "^$SMOKE_PLY_BIN/" >/dev/null; }
    retry 10 ed_ply_gone || {
        fail ":config-edit in Ply: still running after the stop: $(pgrep -af "^$SMOKE_PLY_BIN/" | head -3)"
        pkill -f "^$SMOKE_PLY_BIN/"
    }
fi
ed_tried=
for term in st xterm alacritty kitty; do
    path=$(command -v "$term") || continue
    ed_tried+=" $term"
    ln -sf "$path" "$ed_bin/$term"
    rm -f "$ed_home/mark"
    n=$(wc -l <"$ed_home/ermine.log")
    m=$(wc -l <"$ed_msgs")
    ed_cli :config-edit >/dev/null
    if retry 20 ed_marked "file=$ed_home/config.toml tty=/dev/pts/" &&
        retry 10 grep -q "# edited in a terminal" "$ed_home/config.toml" &&
        ! tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -q "config-edit:" &&
        ! ed_said "$m" "Editor did quit\|Editor was killed"; then
        pass ":config-edit: \$EDITOR, a terminal editor, ran on config.toml inside $term"
    else
        fail ":config-edit in $term: mark '$(cat "$ed_home/mark" 2>/dev/null)'; log: $(tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -m2 'config-edit\|Editor')"
    fi
    rm -f "$ed_bin/$term"
done
[[ -z $ed_tried ]] && fail ":config-edit: none of st, xterm, alacritty, kitty is installed to run the editor in"
# edit-url through the same path, in the first terminal found: the URL the editor wrote
# opens in the tab.
if [[ -n $ed_tried ]]; then
    term=${ed_tried# }
    term=${term%% *}
    ln -sf "$(command -v "$term")" "$ed_bin/$term"
    rm -f "$ed_home/mark"
    ed_cli ":edit-url" >/dev/null
    if retry 20 ed_marked "tty=/dev/pts/" &&
        ERMINE_DIR=$ed_home retry 15 eval_is 'location.pathname' '/land/edited-url'; then
        pass ":edit-url: the URL the terminal editor wrote opened ($term)"
    else
        fail ":edit-url in $term: mark '$(cat "$ed_home/mark" 2>/dev/null)', page $(ERMINE_DIR=$ed_home cli eval location.href 2>&1)"
    fi
    rm -f "$ed_bin/$term"
fi
# No terminal, no gvim, and xdg-open's handler for the file runs in a terminal: an error in
# the statusbar that says what was tried and what to set; the editor never ran.
rm -f "$ed_home/mark"
n=$(wc -l <"$ed_home/ermine.log")
ed_cli :config-edit >/dev/null
ed_error() { tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -q "config-edit: no editor found"; }
if retry 15 ed_error; then
    line=$(tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -m1 "config-edit: no editor found")
    if [[ $line == *"no terminal was found"* && $line == *"xdg-open: the default application for "*", termvim.desktop, runs in a terminal"* &&
        $line == *"set editor.command"* && ! -e $ed_home/mark ]]; then
        pass ":config-edit with no terminal and a terminal-only default application: the statusbar says why"
    else
        fail ":config-edit with no terminal: message '${line#*WARN }', mark $(cat "$ed_home/mark" 2>/dev/null)"
    fi
else
    fail ":config-edit with no terminal: no 'no editor found' message; log: $(tail -n +$((n + 1)) "$ed_home/ermine.log" | grep -m3 -i 'editor')"
fi
ed_cli :quit >/dev/null 2>&1
deadline=$((SECONDS + 15))
while kill -0 "$ed_pid" 2>/dev/null && ((SECONDS < deadline)); do
    sleep 0.2
done
kill "$ed_msgs_pid" 2>/dev/null

# --- install.sh stops the helpers an earlier Ermine left running from the bundle it
# replaces (parent gone), and nothing else: fake processes, no CEF (tests/install-sweep.sh).
while IFS= read -r line; do
    case "$line" in
        PASS*) pass "install sweep: ${line#PASS }" ;;
        FAIL*) fail "install sweep: ${line#FAIL }" ;;
        "    "*) echo "$line" ;;
    esac
done < <(TMPDIR=$work bash "$root/tests/install-sweep.sh" 2>&1)

if ((failures > 0)); then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all checks passed"
