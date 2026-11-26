#!/usr/bin/env bash
# Linux: Ermine started while the login keyring is locked, under dwm. Run it in a
# throwaway container (podman, no host mounts but the source tree): it starts its own
# Xvfb, D-Bus session, GNOME Keyring and window manager.
#
#   cargo xtask bundle && tests/keyring-locked.sh [BUNDLE_DIR]
#   KEYRING_DISPLAY=:95 KEYRING_WM=dwm tests/keyring-locked.sh
#
# Needs Xvfb, dbus-run-session, gnome-keyring-daemon (with gcr's prompter), busctl,
# xdotool, python3 and the window manager (dwm by default: it gives the focus back to its
# selected window on every FocusIn elsewhere, which is what turned Ermine's focus handling
# into an endless loop). Checks, PASS/FAIL each:
#   - no unlock dialog: Ermine reads the collection's Locked property and asks nothing;
#   - the store is closed with the keyring line, Chromium runs with --password-store=basic
#     on a throwaway profile and leaves the real one (and its cookies) alone, the line is
#     in the statusbar;
#   - another window takes the focus (dwm) and Ermine moves focus into its page: no focus
#     fight (CPU and memory stay flat); before the fix the browser grew ~25 MB/s here;
#   - SIGTERM ends Ermine within a few seconds.
# KEYRING_TEST_FOCUS_ONLY=1 leaves the keyring unlocked and runs only the last two checks
# (they show the focus fight in builds without the fix too, which asked a locked keyring).
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
bundle=${1:-$root/bundle}
[[ -x $bundle/ermine && -x $bundle/ermine-cli ]] || {
    echo "FAIL no ermine + ermine-cli in $bundle"
    exit 1
}
bundle=$(cd "$bundle" && pwd)

# Re-run inside a private D-Bus session with a scratch home, once.
if [[ -z ${KEYRING_TEST_INNER:-} ]]; then
    display=${KEYRING_DISPLAY:-:95}
    wm=${KEYRING_WM:-dwm}
    for tool in Xvfb dbus-run-session gnome-keyring-daemon busctl xdotool python3 "$wm"; do
        command -v "$tool" >/dev/null || {
            echo "FAIL $tool is not installed"
            exit 1
        }
    done
    if [[ -e /tmp/.X11-unix/X${display#:} || -e /tmp/.X${display#:}-lock ]]; then
        echo "FAIL display $display is in use (set KEYRING_DISPLAY)"
        exit 1
    fi
    work=$(mktemp -d)
    mkdir -p "$work/home" "$work/run"
    chmod 700 "$work/run"
    Xvfb "$display" -screen 0 1600x1000x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
    xvfb_pid=$!
    for _ in $(seq 50); do [[ -S /tmp/.X11-unix/X${display#:} ]] && break; sleep 0.1; done
    DISPLAY=$display HOME=$work/home "$wm" >"$work/wm.log" 2>&1 &
    wm_pid=$!
    env -i PATH="$PATH" USER="${USER:-tester}" HOME="$work/home" XDG_RUNTIME_DIR="$work/run" \
        XDG_DATA_HOME="$work/home/.local/share" XDG_CONFIG_HOME="$work/home/.config" \
        XDG_CACHE_HOME="$work/home/.cache" DISPLAY="$display" KEYRING_TEST_INNER="$work" \
        KEYRING_TEST_FOCUS_ONLY="${KEYRING_TEST_FOCUS_ONLY:-}" RUST_LOG="${RUST_LOG:-}" \
        KEYRING_TEST_SOAK="${KEYRING_TEST_SOAK:-}" \
        dbus-run-session -- "$0" "$bundle"
    status=$?
    kill "$wm_pid" "$xvfb_pid" 2>/dev/null
    rm -rf "$work"
    exit $status
fi

work=$KEYRING_TEST_INNER
log=$work/ermine.log
failures=0
ermine_pid=
pass() { echo "PASS $*"; }
fail() {
    echo "FAIL $*"
    failures=$((failures + 1))
}
retry() {
    local deadline=$((SECONDS + $1))
    shift
    until "$@"; do
        ((SECONDS >= deadline)) && return 1
        sleep 0.5
    done
}
cli() { timeout 20 "$bundle/ermine-cli" "$@"; }
prompts() { xdotool search --name 'Keyring|keyring|Unlock' 2>/dev/null | wc -l; }
# CPU ticks (user + system) and RSS (kB) of a process.
ticks() { awk '{print $14 + $15}' "/proc/$1/stat"; }
rss() { awk '/^VmRSS/ {print $2}' "/proc/$1/status"; }
cleanup() {
    [[ -n $ermine_pid ]] && kill -9 "$ermine_pid" 2>/dev/null
    if ((failures > 0)) && [[ -f $log ]]; then
        echo "--- last 40 lines of $log"
        tail -n 40 "$log"
    fi
}
trap cleanup EXIT

# Activated services (the keyring, its prompter) need the display and the scratch home.
dbus-update-activation-environment HOME XDG_RUNTIME_DIR XDG_DATA_HOME XDG_CONFIG_HOME \
    XDG_CACHE_HOME DISPLAY

# --- a login keyring with a password, then locked: the daemon stops and the next
# request starts it again through D-Bus, without the password.
locked() {
    busctl --user get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default \
        org.freedesktop.Secret.Collection Locked 2>/dev/null
}
printf 'keyring-test' | gnome-keyring-daemon --foreground --unlock --components=secrets \
    >"$work/gkd.log" 2>&1 &
gkd=$!
retry 10 test -n "$(locked)"
focus_only=${KEYRING_TEST_FOCUS_ONLY:-}

# Ermine, as a user starts it (no test overrides for the store or the cookie key).
export ERMINE_DIR=$work/ermine ERMINE_FOREGROUND=1 ERMINE_NEW_INSTANCE=1
export RUST_LOG=${RUST_LOG:-ermine=info}
unset ERMINE_TEST_KEY ERMINE_TEST_MOCK_KEYCHAIN ERMINE_RPC_SOCKET
mkdir -p "$ERMINE_DIR"
printf '"content.safety.lists" = []\n"content.blocking.enabled" = false\n' >"$ERMINE_DIR/config.toml"
# A page that sets a persistent cookie named after its path (/set/NAME).
port=$(python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -I - "$port" >/dev/null 2>&1 <<'PY' &
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        if self.path.startswith("/set/"):
            self.send_header("Set-Cookie", self.path[5:] + "=1; Max-Age=86400; Path=/")
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"<title>ok</title>ok")
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
PY
pages=$!
# The cookie names in Chromium's database of the real profile (names are not encrypted).
cookie_names() {
    python3 -I -c 'import sqlite3, sys
try:
    c = sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True)
    print(" ".join(sorted(r[0] for r in c.execute("select name from cookies"))))
except Exception:
    print("")' "$ERMINE_DIR/cache/cef/Default/Cookies"
}

if [[ -z $focus_only ]]; then
    # --- an unlocked run saves cookie "kept" under the keyring's key, then the keyring locks
    timeout 60 "$bundle/ermine" "http://127.0.0.1:$port/set/kept" ':later 6000 quit' >"$work/unlocked.log" 2>&1
    if [[ $(cookie_names) == *kept* ]]; then
        pass "an unlocked run saved a cookie"
    else
        fail "the unlocked run saved no cookie: '$(cookie_names)'"
    fi
    kill "$gkd"
    wait "$gkd" 2>/dev/null
    if [[ $(locked) == "b true" ]]; then
        pass "the login keyring is locked"
    else
        fail "the login keyring did not lock: $(locked)"
        exit 1
    fi
else
    pass "the login keyring stays unlocked (KEYRING_TEST_FOCUS_ONLY)"
fi

"$bundle/ermine" "http://127.0.0.1:$port/set/dropped" >"$log" 2>&1 &
ermine_pid=$!
if retry 60 cli version >/dev/null 2>&1; then
    pass "rpc answers"
else
    fail "rpc never answered"
    exit 1
fi
sleep 3

if [[ -z $focus_only ]]; then
    if (($(prompts) == 0)); then
        pass "no unlock dialog"
    else
        fail "an unlock dialog came up ($(prompts) windows)"
    fi
    version=$(cli --json call version 2>/dev/null | grep -o '"store":{[^}]*}')
    if [[ $version == *'"state":"closed"'* && $version == *'login keyring is locked'* ]]; then
        pass "the store is closed with the keyring line"
    else
        fail "store state: $version"
    fi
    if grep -q 'switch: --password-store=basic' "$log"; then
        pass "Chromium runs with --password-store=basic"
    else
        fail "Chromium's --password-store: $(grep -o 'switch: --password-store=[a-z-]*' "$log")"
    fi
    if grep -q 'login keyring is locked, so this run keeps' "$log"; then
        pass "the keyring line was shown"
    else
        fail "the keyring line is not in the log"
    fi
fi

# --- another window takes the focus, then Ermine moves the focus into its page
python3 -I - $((${KEYRING_TEST_SOAK:-10} + 20)) >/dev/null 2>&1 <<'PY' &
import ctypes, sys, time
x = ctypes.cdll.LoadLibrary("libX11.so.6")
x.XOpenDisplay.restype = ctypes.c_void_p
x.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
x.XDefaultRootWindow.restype = ctypes.c_ulong
x.XCreateSimpleWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
                                  ctypes.c_uint, ctypes.c_uint, ctypes.c_uint, ctypes.c_ulong, ctypes.c_ulong]
x.XCreateSimpleWindow.restype = ctypes.c_ulong
x.XStoreName.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_char_p]
x.XMapWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
x.XFlush.argtypes = [ctypes.c_void_p]
d = x.XOpenDisplay(None)
w = x.XCreateSimpleWindow(d, x.XDefaultRootWindow(d), 0, 0, 400, 300, 0, 0, 0xffffff)
x.XStoreName(d, w, b"focus holder")
x.XMapWindow(d, w)
x.XFlush(d)
time.sleep(float(sys.argv[1]))
PY
holder=$!
sleep 2
cli ':open -t about:blank' >/dev/null 2>&1
cli ':tab-focus 1' >/dev/null 2>&1
sleep 2
# KEYRING_TEST_SOAK=SECONDS measures that long instead of 10 s, printing the RSS every
# 10 s (stopped at 8 GB).
soak=${KEYRING_TEST_SOAK:-10}
t0=$(ticks "$ermine_pid") r0=$(rss "$ermine_pid")
for ((i = 10; i <= soak; i += 10)); do
    sleep 10
    r=$(rss "$ermine_pid" 2>/dev/null) || break
    ((soak > 10)) && echo "RSS ${i} s: $((r / 1024)) MB, $(($(ticks "$ermine_pid") - t0)) ticks"
    ((r > 8 * 1024 * 1024)) && { echo "RSS over 8 GB: stopped"; break; }
done
t1=$(ticks "$ermine_pid") r1=$(rss "$ermine_pid")
kill "$holder" 2>/dev/null
cpu=$((t1 - t0)) grew=$(((r1 - r0) / 1024))
# Idle is a few ticks; the focus fight took 40+ ticks a second and grew 25 MB a second.
if ((cpu < 30 * soak && grew < 10 * soak)); then
    pass "no focus fight: ${cpu} ticks of CPU and ${grew} MB in $soak s"
else
    fail "focus fight: ${cpu} ticks of CPU and ${grew} MB in $soak s"
fi

# --- SIGTERM
kill -TERM "$ermine_pid"
start=$SECONDS
if retry 8 bash -c "! kill -0 $ermine_pid 2>/dev/null"; then
    pass "SIGTERM ended Ermine in $((SECONDS - start)) s"
    ermine_pid=
else
    fail "Ermine still runs 8 s after SIGTERM"
fi

if [[ -z $focus_only ]]; then
    # Chromium on the real profile with its fixed key would have dropped "kept".
    names=$(cookie_names)
    if [[ $names == *kept* && $names != *dropped* ]]; then
        pass "the real profile's cookies are untouched: $names"
    else
        fail "the real profile's cookies after the locked run: '$names'"
    fi
    if ! ls -d "$XDG_RUNTIME_DIR"/ermine-*/profile-* >/dev/null 2>&1; then
        pass "the throwaway profile is gone"
    else
        fail "the throwaway profile is still there: $(ls -d "$XDG_RUNTIME_DIR"/ermine-*/profile-*)"
    fi
fi
kill "$pages" 2>/dev/null

if ((failures == 0)); then
    echo "ALL PASS"
else
    echo "$failures FAILED"
fi
exit $((failures > 0))
