#!/usr/bin/env bash
# install.sh stops the Chromium helpers an earlier Ermine left running from the bundle it
# replaces, and nothing else. No CEF needed: a fake installed bundle in a scratch prefix
# runs fake processes (a small C program copied to its paths, `--type=` in their command
# line as Chromium's helpers have), then `install.sh --upgrade` installs a fake new bundle.
#
#   tests/install-sweep.sh          # macOS or Linux (needs cc); tests/smoke.sh runs it too
#
# Expected: an orphaned helper (parent init, after a double fork) and one that ignores
# SIGTERM are stopped, and one line says 2; a fake browser (no `--type=`, also an orphan)
# and its helper, and an orphaned helper of another bundle path, keep running.
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/install-sweep.XXXXXX")
failures=0
pids=()
pass() { echo "PASS $*"; }
fail() {
    echo "FAIL $*"
    failures=$((failures + 1))
}
cleanup() {
    local p
    # Only the processes this test started (the survivors it expects).
    for p in "${pids[@]}"; do kill -KILL "$p" 2>/dev/null; done
    rm -rf "$work"
}
trap cleanup EXIT

# The fake process: sleeps 10 minutes; FAKE_IGNORE_TERM ignores SIGTERM; FAKE_CHILD (with
# FAKE_CHILD_ARGV0, FAKE_CHILD_PIDFILE) first starts a child that stays under it, as a
# browser's helpers do. A copy of the system's sleep or bash does not do: macOS kills
# copies of its platform binaries.
cat >"$work/fake.c" <<'C'
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
int main(void) {
    if (getenv("FAKE_IGNORE_TERM")) signal(SIGTERM, SIG_IGN);
    const char *child = getenv("FAKE_CHILD");
    if (child) {
        pid_t p = fork();
        if (p == 0) {
            unsetenv("FAKE_CHILD");
            char *argv[] = {getenv("FAKE_CHILD_ARGV0"), NULL};
            execv(child, argv);
            _exit(127);
        }
        FILE *f = fopen(getenv("FAKE_CHILD_PIDFILE"), "w");
        if (f) { fprintf(f, "%d\n", (int)p); fclose(f); }
    }
    sleep(600);
    return 0;
}
C
if ! cc -o "$work/fake" "$work/fake.c" 2>"$work/cc.log"; then
    fail "cannot compile the fake process: $(cat "$work/cc.log")"
    exit 1
fi

# A fake bundle at $1: an `ermine` that answers --version and `store unlock`.
make_bundle() {
    local b="$1" exe
    if [[ $(uname -s) == Darwin ]]; then
        exe=$b/Ermine.app/Contents/MacOS/ermine
        mkdir -p "$b/Ermine.app/Contents/MacOS" "$b/Ermine.app/Contents/Frameworks/ermine Helper.app/Contents/MacOS"
    else
        exe=$b/ermine/ermine
        mkdir -p "$b/ermine"
        : >"$b/ermine/libcef.so"
    fi
    printf '#!/bin/sh\ncase "$1" in --version) echo "ermine 0.0.0-sweep";; esac\nexit 0\n' >"$exe"
    chmod 755 "$exe"
}
# Where the helpers of the bundle at $1 run from.
helper_dir() {
    if [[ $(uname -s) == Darwin ]]; then
        echo "$1/Ermine.app/Contents/Frameworks/ermine Helper.app/Contents/MacOS"
    else
        echo "$1/ermine"
    fi
}

export HOME=$work/home ERMINE_DIR=$work/home/.ermine PREFIX=$work/prefix
export ERMINE_APP_DIR=$work/apps ERMINE_SKIP_CODESIGN=1 XDG_DATA_HOME=$work/home/share
unset ERMINE_RPC_SOCKET ERMINE_FORCE ERMINE_NO_RESTART
mkdir -p "$ERMINE_DIR" "$ERMINE_APP_DIR" "$PREFIX/lib"
make_bundle "$work/new"
make_bundle "$work/other"
# The installed (old) bundle.
make_bundle "$work/old"
if [[ $(uname -s) == Darwin ]]; then
    mv "$work/old/Ermine.app" "$ERMINE_APP_DIR/Ermine.app"
    installed=$ERMINE_APP_DIR/Ermine.app/Contents/MacOS/ermine
    old_helpers=$(helper_dir "$ERMINE_APP_DIR")
else
    mv "$work/old/ermine" "$PREFIX/lib/ermine"
    installed=$PREFIX/lib/ermine/ermine
    old_helpers=$PREFIX/lib/ermine
fi
other_helpers=$(helper_dir "$work/other")
H="$old_helpers/ermine Helper"
for f in "$H" "$old_helpers/ermine-fake-browser" "$other_helpers/ermine Helper"; do
    cp "$work/fake" "$f"
done

# orphan PIDFILE ARGV0 PROGRAM: start PROGRAM with ARGV0 as an orphan (double fork: its
# parent exits, init adopts it); its pid in PIDFILE. ARGV0 names the program's own path
# first, as Chromium's processes do. Environment through `env` before it.
orphan() {
    local file="$1"
    shift
    (
        "$@" </dev/null >/dev/null 2>&1 &
        echo $! >"$file"
    )
    for _ in $(seq 50); do [[ -s $file ]] && break; sleep 0.1; done
    pids+=("$(cat "$file")")
}
with_argv0() { exec -a "$1" "$2"; }
orphan "$work/orphan.pid" with_argv0 "$H --type=renderer" "$H"
FAKE_IGNORE_TERM=1 orphan "$work/stubborn.pid" with_argv0 "$H --type=utility" "$H"
FAKE_CHILD=$H FAKE_CHILD_ARGV0="$H --type=gpu-process" FAKE_CHILD_PIDFILE=$work/child.pid \
    orphan "$work/browser.pid" with_argv0 "$old_helpers/ermine-fake-browser" "$old_helpers/ermine-fake-browser"
orphan "$work/other.pid" with_argv0 "$other_helpers/ermine Helper --type=renderer" "$other_helpers/ermine Helper"
for _ in $(seq 50); do [[ -s $work/child.pid ]] && break; sleep 0.1; done
child=$(cat "$work/child.pid" 2>/dev/null)
[[ -n $child ]] && pids+=("$child")
orphan_pid=$(cat "$work/orphan.pid") stubborn_pid=$(cat "$work/stubborn.pid")
browser_pid=$(cat "$work/browser.pid") other_pid=$(cat "$work/other.pid")
sleep 0.5

args_of() { ps -ww -o args= -p "$1" 2>/dev/null; }
ppid_of() { ps -o ppid= -p "$1" 2>/dev/null | tr -d ' '; }
alive() { kill -0 "$1" 2>/dev/null; }
state() { alive "$1" && echo alive || echo gone; }
if [[ $(args_of "$orphan_pid") == "$H --type=renderer" && $(args_of "$stubborn_pid") == "$H --type=utility" &&
    $(ppid_of "$child") == "$browser_pid" && $(args_of "$child") == *" --type=gpu-process" &&
    $(args_of "$browser_pid") != *--type=* && $(ppid_of "$orphan_pid") != "$$" ]]; then
    pass "fakes: orphan $orphan_pid (ppid $(ppid_of "$orphan_pid")), stubborn $stubborn_pid, browser $browser_pid (ppid $(ppid_of "$browser_pid")) with helper $child, other bundle's orphan $other_pid"
else
    fail "fakes did not start as planned: orphan '$(args_of "$orphan_pid")', stubborn '$(args_of "$stubborn_pid")', child $child '$(args_of "$child")' of $(ppid_of "$child") (browser $browser_pid '$(args_of "$browser_pid")')"
fi

out=$(ERMINE_BUNDLE=$work/new bash "$root/scripts/install.sh" --upgrade </dev/null 2>&1)
status=$?
out=$(printf '%s\n' "$out" | sed 's/\x1b\[[0-9;]*m//g')
if [[ $status == 0 && $out == *"stopped 2 helper processes an earlier Ermine left running"* ]] &&
    ! alive "$orphan_pid" && ! alive "$stubborn_pid" && [[ -x $installed ]]; then
    pass "install.sh stopped the 2 orphaned helpers of the replaced bundle (one ignored SIGTERM)"
else
    fail "install.sh (status $status): orphan $(state "$orphan_pid"), stubborn $(state "$stubborn_pid"); output:"
    printf '%s\n' "$out" | sed 's/^/    /'
fi
if alive "$browser_pid" && alive "$child" && alive "$other_pid"; then
    pass "install.sh left the browser, its helper and the other bundle's orphan alone"
else
    fail "install.sh stopped too much: browser $(state "$browser_pid"), its helper $(state "$child"), other bundle's orphan $(state "$other_pid")"
fi

# Again, with nothing left over: no line, and nothing stopped.
out=$(ERMINE_BUNDLE=$work/new bash "$root/scripts/install.sh" --upgrade </dev/null 2>&1)
if [[ $out != *"helper process"* ]] && alive "$browser_pid" && alive "$child" && alive "$other_pid"; then
    pass "a second upgrade finds nothing to stop and says nothing about it"
else
    fail "second upgrade: $(printf '%s' "$out" | grep -i helper)"
fi

echo "install-sweep: $failures failure(s)"
exit $((failures > 0))
