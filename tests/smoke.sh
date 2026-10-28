#!/usr/bin/env bash
# Headless smoke test of a Linux bundle, driven over RPC with ermine-cli (no key events, so
# no window manager). Run by the CI job `app` and by hand:
#
#   cargo xtask bundle && tests/smoke.sh [BUNDLE_DIR]      # default: bundle/
#   SMOKE_DISPLAY=:98 tests/smoke.sh                       # when :99 is taken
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
export RUST_LOG=${RUST_LOG:-ermine=info}
# Two renamed settings under their old names (`config::DEPRECATED`): they must still apply.
# `tabs.layout` is retired (`config::RETIRED`): accepted, ignored, warned about.
mkdir -p "$ERMINE_DIR"
cat >"$ERMINE_DIR/config.toml" <<'TOML'
"auth.netrc" = false
"tabs.layout" = "tile"
[content.cookies]
persist_session = ["*://*.okta.com/*"]
TOML
unset ERMINE_RPC_SOCKET

# --- start; the scheduled quit is a safety net should `:quit` below never arrive
"$bundle/ermine" about:blank ':later 90000 quit' >"$log" 2>&1 &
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
if retry 60 has_tabs 1; then
    pass "first tab open after $((SECONDS - start)) s"
else
    fail "no tab after 60 s"
    exit 1
fi

# --- tabs and an ermine:// page
if cli :open -t ermine://version && retry 10 has_tabs 2 && [[ $(tab_count) -eq 2 ]]; then
    pass "open -t: 2 tabs"
else
    fail "open -t: expected 2 tabs, got: $(cli tabs)"
fi

page_loaded() { [[ -n $(cli eval 'document.title' 2>/dev/null) ]]; }
if retry 15 page_loaded; then
    pass "eval document.title on $(cli current | awk '{print $5}'): $(cli eval 'document.title')"
else
    fail "eval document.title: empty or error; current: $(cli current)"
fi
if [[ $(cli eval "document.body.innerText.includes('$version')") == true ]]; then
    pass "ermine://version shows $version"
else
    fail "ermine://version does not show $version"
fi

# --- panes: a tab owns its panes (dwm: master left, stack right). Widths tell them apart:
# the focused pane's innerWidth is the whole tab alone or zoomed, the master column's share
# when it is the master, the rest when it is in the stack.
width() { cli eval 'innerWidth' 2>/dev/null; }
width_is() { [[ $(width) == "$1" ]]; }
width_below() { local w; w=$(width) && [[ -n $w ]] && ((w < $1)); }
full=$(width)
if cli :pane-new ermine://version && retry 10 width_below "$full" && [[ $(tab_count) -eq 2 ]]; then
    stack=$(width)
    pass ":pane-new: still 2 tabs, focused pane in the stack ($stack of $full px)"
else
    fail ":pane-new: expected 2 tabs and a narrower pane; tabs: $(cli tabs); width $(width) of $full"
fi
cli :pane-focus left
master=$(width)
if [[ -n $master && -n ${stack:-} ]] && ((master > stack && master < full)); then
    pass ":pane-focus left: the master ($master px)"
else
    fail ":pane-focus left: expected a width between ${stack:-?} and $full, got $master"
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
if cli :pane-break && retry 5 has_tabs 3 && retry 5 width_is "$full"; then
    pass ":pane-break: 3 tabs, the pane alone in its tab"
else
    fail ":pane-break: expected 3 tabs and $full px; tabs: $(cli tabs); width $(width)"
fi
if cli :pane-move 2 && [[ $(tab_count) -eq 2 ]] && retry 5 width_is "$stack"; then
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

# Deprecated commands still work, with a warning (exit 0, the warning on stderr).
cli :pane-new ermine://version >/dev/null && retry 10 width_below "$full"
err=$(cli :tile-focus left 2>&1 >/dev/null)
code=$?
if ((code == 0)) && [[ $err == 'warning: tile-focus is now pane-focus'* ]] && retry 5 width_is "$master"; then
    pass ":tile-focus left: $err"
else
    fail ":tile-focus left: exit $code, stderr: $err, width $(width) (master $master)"
fi
cli :pane-close >/dev/null

out=$(cli :bind '<Alt-h>' 2>&1)
if [[ $out == *"'pane-focus left'"* ]]; then
    pass ":bind <Alt-h>: $out"
else
    fail ":bind <Alt-h>: expected pane-focus left, got: $out"
fi
w='tabs.layout is gone: a tab now has its own panes'
if grep -qF "$w" "$log"; then
    pass "startup warning: $w"
else
    fail "startup warning missing: $w"
fi

# --- renamed settings: old names in config.toml and in :set still work, with a warning
out=$(cli get auth.netrc.enabled)
if [[ $out == 'auth.netrc.enabled = false' ]]; then
    pass "config.toml auth.netrc -> $out"
else
    fail "config.toml auth.netrc: expected auth.netrc.enabled = false, got: $out"
fi
out=$(cli get auth.cookies.persist_session)
if [[ $out == *'*://*.okta.com/*'* ]]; then
    pass "config.toml content.cookies.persist_session -> ${out//$'\n'/ }"
else
    fail "config.toml content.cookies.persist_session: got: $out"
fi
for w in 'auth.netrc is now auth.netrc.enabled' \
    'content.cookies.persist_session is now auth.cookies.persist_session'; do
    if grep -qF "$w" "$log"; then
        pass "startup warning: $w"
    else
        fail "startup warning missing: $w"
    fi
done
# A warning, not an error: command.run succeeds (exit 0) and prints it on stderr.
err=$(cli :set auth.netrc true 2>&1 >/dev/null)
code=$?
out=$(cli get auth.netrc.enabled)
if ((code == 0)) && [[ $err == 'warning: auth.netrc is now auth.netrc.enabled'* &&
    $out == 'auth.netrc.enabled = true' ]]; then
    pass ":set auth.netrc true: $err; $out"
else
    fail ":set auth.netrc true: exit $code, stderr: $err; then: $out"
fi

# --- hints on local test pages (tools/testpages): shadow DOM, a portal menu, a modal
# dialog, a scroll-locked page. Served offline on a free port.
pages_port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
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
kill "$pages_pid" 2>/dev/null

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

if ((failures > 0)); then
    echo "$failures check(s) failed"
    exit 1
fi
echo "all checks passed"
