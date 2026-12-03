#!/usr/bin/env bash
# Scratch-HOME test of `scripts/install.sh --migrate` (docs/plans/klug-migrate.md,
# wave 2). Builds a debug tatami, lays out the three old folders in a
# scratch HOME (state.json, a profile, a desk, a keymap, the log, run/, the
# launchd plist), then:
#
#   1. KLUG_MIGRATE_FAIL_AFTER=rename, then =install: each fails and leaves
#      every file, the binaries and the plist exactly as they were;
#   2. --migrate: everything is under ~/.klugutils/data/tatami, unchanged,
#      the old folders are gone, the plist names the new log, and the
#      installed `tatami` resolves config, state and socket there;
#   3. --migrate again: nothing moves (idempotent);
#   4. the oldest layout (only ~/.tatami/config.toml): it joins config/;
#      with both, the unused oldest one is kept in run/;
#   5. megabox's layout on 2026-11-24: only ~/.config/tatami (a config and
#      a script beside it), ~/.klugutils already there for another
#      product, XDG_RUNTIME_DIR set, a hand-installed 1.3.6 not running.
#      Its config names the script (`[info] command =
#      "~/.config/tatami/sysinfo.sh"`) and an exec binding names another:
#      a failure after the rewrite puts the original back byte for byte;
#      the migrate points both at data/tatami/config, keeps the original
#      as config.toml.pre-1.6.1, and both commands run from there.
#
# Runs on macOS and on Linux (GNU stat and sha256sum; no plist or
# signing there). KLUG_SCRATCH=1 throughout: ad-hoc signing, no
# launchctl, no pgrep/pkill.
# tatamid is never started: it would manage the real desktop next to the
# user's own tatamid, so "answers on the new socket and loaded state.json"
# is not checked here, only the moves and where the binary looks.
#
# Usage: scripts/migrate-test.sh   (from anywhere; KEEP=1 keeps the scratch dir)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  { printf '  FAIL %s\n' "$*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

real_tatamid="$(pgrep -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)"
MAC=0; [[ "$(uname -s)" == "Darwin" ]] && MAC=1
# sha256 of stdin or files: shasum on macOS, coreutils' sha256sum where
# there is no shasum (Arch).
if command -v shasum >/dev/null 2>&1; then SHA=(shasum -a 256); else SHA=(sha256sum); fi
mode_of() { if [[ "$MAC" == "1" ]]; then stat -f %Lp "$1"; else stat -c %a "$1"; fi; }

step "build (debug)"
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build -q -p tatamid -p tatami
NEW_BIN="$ROOT/target/debug"
NEW_VERSION="$("$NEW_BIN/tatami" --version | awk '{print $2}')"
echo "built tatami $NEW_VERSION"

SCR="$(mktemp -d "${TMPDIR:-/tmp}/tatami-migrate-test.XXXXXX")"
SCR="$(cd "$SCR" && pwd -P)"
cleanup() {
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT

# A scratch HOME with nothing of the user's in reach.
scratch_env() {
    export HOME="$SCR/$1/home"
    export KLUG_HOME="$HOME/.klugutils"
    export KLUG_SCRATCH=1
    export BIN_DIR="$SCR/$1/bin"
    export TATAMI_BIN="$NEW_BIN"
    unset XDG_CONFIG_HOME XDG_STATE_HOME XDG_RUNTIME_DIR XDG_DATA_HOME
    unset TATAMI_CONFIG TATAMI_STATE_DIR TATAMI_SOCK KLUG_MIGRATE_FAIL_AFTER
    unset SIGN_IDENTITY TATAMI_CODESIGN_CERT
    mkdir -p "$HOME" "$BIN_DIR"
    case "$HOME" in "$SCR"/*) ;; *) die "HOME is not in the scratch dir" ;; esac
}

# The binaries a previous release left: stand-ins, so a restore is visible.
old_binaries() {
    local b
    for b in tatamid tatami; do
        printf '#!/bin/sh\necho "%s 1.3.7"\n' "$b" > "$BIN_DIR/$b"
        chmod 755 "$BIN_DIR/$b"
        echo "old-$b" > "$BIN_DIR/.$b.sha256"
    done
}

plist_for() {
    [[ "$MAC" == "1" ]] || return 0
    mkdir -p "$HOME/Library/LaunchAgents"
    cat > "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>com.vgupta.tatami</string>
	<key>ProgramArguments</key><array><string>$BIN_DIR/tatamid</string></array>
	<key>StandardOutPath</key><string>$1</string>
	<key>StandardErrorPath</key><string>$1</string>
</dict>
</plist>
EOF
}

STATE_JSON='{"version":1,"saved_at":"2026-11-20T10:00:00Z","model":"tatami","monitors":[]}'

# Today's layout, as tatami 1.3.7 and its installer leave it.
old_layout() {
    local c="$HOME/.config/tatami" s="$HOME/.local/state/tatami" t="$HOME/.tatami"
    mkdir -p "$c/keymaps" "$s/profiles" "$s/desks" "$s/log" "$t/run"
    "$NEW_BIN/tatami" config-template > "$c/config.toml"
    printf '[keys]\npreset = "mine"\n' >> "$c/config.toml"
    printf 'extends = "tatami"\n[binds]\n"alt+z" = "fullscreen"\n' > "$c/keymaps/mine.toml"
    printf '%s\n' "$STATE_JSON" > "$s/state.json"
    printf '%s\n' "$STATE_JSON" > "$s/profiles/work.json"
    printf '%s\n' "$STATE_JSON" > "$s/desks/0123456789abcdef.json"
    printf '2026-11-20T10:00:00Z INFO tatamid 1.3.7\n' > "$s/log/tatamid.log"
    printf 'ok 1.3.7\n' > "$t/run/swap-status"
    chmod -R go-rwx "$c" "$s" "$t"
    plist_for "$s/log/tatamid.log"
}

# Every file under the scratch dir with its hash, for "nothing changed".
tree_hash() {
    (cd "$SCR/$1" && find . \( -type f -o -type l -o -type d \) -print0 | sort -z \
        | xargs -0 "${SHA[@]}" 2>/dev/null; find . -type d | sort) | "${SHA[@]}" | awk '{print $1}'
}

run_install() {
    : > "$SCR/out.log"
    "$ROOT/scripts/install.sh" "$@" > "$SCR/out.log" 2>&1
}

field() { "$BIN_DIR/tatami" paths | sed -n "s/^$1  *//p"; }

# ---------------------------------------------------------------------------
step "before: the new build reads the old folders"
scratch_env a
old_binaries
old_layout
[[ "$("$NEW_BIN/tatami" paths | sed -n 's/^state  *//p')" == "$HOME/.local/state/tatami" ]] \
    && ok "state resolves to ~/.local/state/tatami" || die "state before migrate"
[[ "$("$NEW_BIN/tatami" socket-path)" == "$HOME/.tatami/run/sock" ]] \
    && ok "socket resolves to ~/.tatami/run/sock" || die "socket before migrate"
cp -R "$HOME" "$SCR/a-original-home"
before="$(tree_hash a)"

for point in rename install; do
    step "--migrate with KLUG_MIGRATE_FAIL_AFTER=$point"
    if KLUG_MIGRATE_FAIL_AFTER="$point" run_install --migrate; then
        cat "$SCR/out.log"; die "--migrate succeeded with a failure injected after $point"
    fi
    ok "exits non-zero"
    grep -q "KLUG_MIGRATE_FAIL_AFTER=$point" "$SCR/out.log" && ok "says why" || die "no reason given"
    grep -q "rolling back" "$SCR/out.log" && ok "rolled back" || die "no rollback"
    [[ ! -e "$KLUG_HOME" ]] && ok "no ~/.klugutils left behind" || die "$KLUG_HOME left behind"
    after="$(tree_hash a)"
    if [[ "$before" != "$after" ]]; then
        cat "$SCR/out.log"
        diff -r "$SCR/a-original-home" "$HOME" || true
        die "the scratch HOME or bin dir changed"
    fi
    ok "every old folder, file, binary and the plist are as they were"
    [[ "$("$BIN_DIR/tatami")" == "tatami 1.3.7" ]] && ok "the previous tatami is back" || die "binary not restored"
done

step "--migrate"
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed"; }
ok "exits 0"
NEW="$KLUG_HOME/data/tatami"
for d in "$HOME/.config/tatami" "$HOME/.local/state/tatami" "$HOME/.tatami"; do
    [[ ! -e "$d" ]] && ok "gone: ${d#"$HOME"/}" || die "still there: $d"
done
[[ ! -e "$KLUG_HOME/data/.tatami.migrating" ]] && ok "no stage left" || die "stage left"
O="$SCR/a-original-home"
for pair in \
    ".config/tatami/config.toml:config/config.toml" \
    ".config/tatami/keymaps/mine.toml:config/keymaps/mine.toml" \
    ".local/state/tatami/state.json:state/state.json" \
    ".local/state/tatami/profiles/work.json:state/profiles/work.json" \
    ".local/state/tatami/desks/0123456789abcdef.json:state/desks/0123456789abcdef.json" \
    ".local/state/tatami/log/tatamid.log:state/log/tatamid.log" \
    ".tatami/run/swap-status:run/swap-status"; do
    from="${pair%%:*}" to="${pair#*:}"
    cmp -s "$O/$from" "$NEW/$to" && ok "arrived: $to" || die "missing or changed: $to"
done
[[ "$(mode_of "$NEW")" == "700" ]] && ok "data/tatami is 0700" || die "data/tatami mode $(mode_of "$NEW")"
[[ ! -e "$NEW/config/config.toml.pre-1.6.1" ]] && ok "no old path in the config: no backup" || die "a backup with nothing rewritten"
! grep -q "config.toml line" "$SCR/out.log" && ok "no rewrite reported" || die "a rewrite reported: $(grep 'config.toml line' "$SCR/out.log")"
[[ "$(field config)" == "$NEW/config/config.toml" ]] && ok "tatami paths: config" || die "config: $(field config)"
[[ "$(field keymaps)" == "$NEW/config/keymaps" ]] && ok "tatami paths: keymaps" || die "keymaps: $(field keymaps)"
[[ "$(field state)" == "$NEW/state" ]] && ok "tatami paths: state" || die "state: $(field state)"
[[ "$(field socket)" == "$NEW/run/sock" ]] && ok "tatami paths: socket" || die "socket: $(field socket)"
[[ "$("$BIN_DIR/tatami" keymap mine 2>/dev/null | grep -c 'alt+z')" -ge 1 ]] \
    && ok "the moved keymap loads from config/keymaps" || die "keymap 'mine' not found"
PL="$HOME/Library/LaunchAgents/com.vgupta.tatami.plist"
if [[ "$MAC" == "1" ]]; then
    grep -qF "$NEW/state/log/tatamid.log" "$PL" && ok "plist names the new log" || die "plist: $(cat "$PL")"
    ! grep -qF ".local/state" "$PL" && ok "plist names no old path" || die "plist still names the old log"
    # 1.8.0: $BIN_DIR/tatamid links into Tatami.app; the agent runs the app's.
    APP_EXE="$HOME/Applications/Tatami.app/Contents/MacOS/tatamid"
    grep -qF "<string>$APP_EXE</string>" "$PL" && ok "plist runs $APP_EXE" || die "plist daemon path: $(cat "$PL")"
else
    [[ ! -e "$PL" ]] && ok "no plist on Linux" || die "a plist appeared on Linux"
fi
[[ "$("$BIN_DIR/tatami" --version)" == "tatami $NEW_VERSION"* ]] && ok "installed tatami $NEW_VERSION" || die "version"
if [[ "$MAC" == "1" ]]; then
    # Captured first: under pipefail, `codesign | grep -q` fails whenever
    # grep stops reading before codesign is done (SIGPIPE), and an app's
    # longer output made that likely.
    sig="$(codesign -dv "$BIN_DIR/tatamid" 2>&1 || true)"
    [[ "$sig" == *"Signature=adhoc"* ]] && ok "signed ad hoc" || die "not ad-hoc signed: $sig"
fi

step "--migrate again"
snap="$(tree_hash a)"
run_install --migrate || { cat "$SCR/out.log"; die "second --migrate failed"; }
grep -q "already migrated" "$SCR/out.log" && ok "says it is already migrated" || die "no 'already migrated'"
for d in "$HOME/.config/tatami" "$HOME/.local/state/tatami" "$HOME/.tatami"; do
    [[ ! -e "$d" ]] || die "re-created: $d"
done
ok "no old folder re-created"
cmp -s "$O/.local/state/tatami/state.json" "$NEW/state/state.json" && ok "state.json untouched" || die "state.json changed"
[[ "$snap" == "$(tree_hash a)" ]] && ok "nothing in the scratch HOME or bin dir changed" || die "second run changed files"

# ---------------------------------------------------------------------------
step "oldest layout: only ~/.tatami/config.toml"
scratch_env b
old_binaries
mkdir -p "$HOME/.tatami/run" "$HOME/.tatami/keymaps" "$HOME/.local/state/tatami"
printf '[info]\ncommand = "~/.tatami/stats.sh"\n[keys]\npreset = "old"\n' > "$HOME/.tatami/config.toml"
printf '#!/bin/sh\necho stats\n' > "$HOME/.tatami/stats.sh"
chmod 700 "$HOME/.tatami/stats.sh"
printf 'extends = "tatami"\n' > "$HOME/.tatami/keymaps/old.toml"
printf '%s\n' "$STATE_JSON" > "$HOME/.local/state/tatami/state.json"
[[ "$("$NEW_BIN/tatami" paths | sed -n 's/^config  *//p')" == "$HOME/.tatami/config.toml" ]] \
    && ok "before: config resolves to ~/.tatami/config.toml" || die "oldest config not found before"
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed (oldest)"; }
NEW="$KLUG_HOME/data/tatami"
grep -q 'preset = "old"' "$NEW/config/config.toml" && ok "config.toml joined config/" || die "oldest config not in config/"
grep -qxF 'command = "~/.klugutils/data/tatami/run/stats.sh"' "$NEW/config/config.toml" \
    && ok "~/.tatami/stats.sh now names run/stats.sh, where it went" || die "oldest: $(cat "$NEW/config/config.toml")"
[[ "$(/bin/sh -c "$(sed -n 's/^command = "\(.*\)"$/\1/p' "$NEW/config/config.toml")")" == "stats" ]] \
    && ok "and runs from there" || die "run/stats.sh did not run"
[[ -f "$NEW/config/keymaps/old.toml" ]] && ok "its keymaps joined config/keymaps" || die "oldest keymaps lost"
[[ -d "$NEW/run" && ! -e "$HOME/.tatami" ]] && ok "the old .tatami is now run/" || die ".tatami not moved"
[[ "$(field config)" == "$NEW/config/config.toml" ]] && ok "tatami paths: config" || die "config: $(field config)"
[[ ! -e "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" ]] && ok "no plist made where there was none" || die "plist appeared"

step "both config.toml files: the one in use wins, the oldest is kept in run/"
scratch_env c
old_binaries
mkdir -p "$HOME/.tatami" "$HOME/.config/tatami"
printf '# oldest\n' > "$HOME/.tatami/config.toml"
printf '# current\n' > "$HOME/.config/tatami/config.toml"
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed (both)"; }
NEW="$KLUG_HOME/data/tatami"
grep -q '# current' "$NEW/config/config.toml" && ok "config/config.toml is the one in use" || die "wrong config won"
grep -q '# oldest' "$NEW/run/config.toml" && ok "the unused oldest is kept in run/" || die "oldest config lost"

step "already migrated, with an old folder that still holds files"
mkdir -p "$HOME/.local/state/tatami"
printf '{}\n' > "$HOME/.local/state/tatami/state.json"
if run_install --migrate; then die "--migrate went ahead with two copies"; fi
grep -q "Merge by hand" "$SCR/out.log" && ok "refuses, naming both" || die "no reason"
[[ -f "$HOME/.local/state/tatami/state.json" ]] && ok "touched neither" || die "moved something"
rm -rf "$HOME/.local/state/tatami"
mkdir -p "$HOME/.local/state/tatami/log"
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed on an empty leftover"; }
[[ ! -e "$HOME/.local/state/tatami" ]] && ok "an empty leftover is removed" || die "empty leftover stays"

# ---------------------------------------------------------------------------
step "megabox: only ~/.config/tatami, ~/.klugutils there for another product, 1.3.6 not running"
scratch_env d
for b in tatamid tatami; do
    printf '#!/bin/sh\necho "%s 1.3.6 (a27eb80)"\n' "$b" > "$BIN_DIR/$b"
    chmod 755 "$BIN_DIR/$b"
done
mkdir -p "$HOME/.config/tatami" "$KLUG_HOME/data/yoink" "$KLUG_HOME/logs"
# megabox's config.toml, with one more binding: a script beside it.
cat > "$HOME/.config/tatami/config.toml" <<'EOF'
# tatami on this Linux box. Everything not set here is tatami's default;
# `tatami keymap` prints the full preset this builds on.

[info]
command = "~/.config/tatami/sysinfo.sh"   # alt+i: system stats on the sheet

[keys]
preset = "tatami"
# What the preset leaves to each machine: a terminal, a launcher, a lock.
"alt+shift+enter" = "exec-and-forget ply-main"   # as in dwm
"alt+shift+c" = "close"                          # as in dwm
"alt+ctrl+l" = "exec-and-forget lock"            # ~/.local/bin/lock
"alt+shift+s" = "exec-and-forget ~/.config/tatami/shot.sh"   # ~/.config/tatami/shot.sh, beside this
EOF
printf '#!/bin/sh\nprintf "ran\\t%%s\\n" "$0"\n' > "$HOME/.config/tatami/sysinfo.sh"
printf '#!/bin/sh\nprintf "%%s\\n" "$0" > "$HOME/shot-ran"\n' > "$HOME/.config/tatami/shot.sh"
chmod 600 "$HOME/.config/tatami/config.toml"
chmod 700 "$HOME/.config/tatami" "$HOME/.config/tatami/sysinfo.sh" "$HOME/.config/tatami/shot.sh"
printf 'vault\n' > "$KLUG_HOME/data/yoink/vault.db"
printf 'registry\n' > "$KLUG_HOME/registry.db"
export XDG_RUNTIME_DIR="$SCR/d/run"
mkdir -p "$XDG_RUNTIME_DIR"
cp -R "$HOME" "$SCR/d-original-home"
O="$SCR/d-original-home"
NEW="$KLUG_HOME/data/tatami"
before="$(tree_hash d)"

for point in rewrite install; do
    step "megabox: --migrate with KLUG_MIGRATE_FAIL_AFTER=$point"
    if KLUG_MIGRATE_FAIL_AFTER="$point" run_install --migrate; then
        cat "$SCR/out.log"; die "--migrate succeeded with a failure injected after $point"
    fi
    ok "exits non-zero"
    grep -q "config.toml line 5: " "$SCR/out.log" && ok "the rewrite ran before the failure" || die "no rewrite before $point"
    grep -q "put back the original config.toml" "$SCR/out.log" && ok "says it put the original back" || die "no word on the config"
    cmp -s "$O/.config/tatami/config.toml" "$HOME/.config/tatami/config.toml" \
        && ok "config.toml is the original, byte for byte" || die "config.toml after rollback: $(cat "$HOME/.config/tatami/config.toml")"
    [[ "$(mode_of "$HOME/.config/tatami/config.toml")" == "600" ]] && ok "and still 0600" || die "config.toml mode"
    [[ ! -e "$HOME/.config/tatami/config.toml.pre-1.6.1" ]] && ok "no backup left behind" || die "backup left in the old folder"
    [[ ! -e "$NEW" && ! -e "$KLUG_HOME/data/.tatami.migrating" ]] && ok "no data/tatami, no stage" || die "data/tatami or the stage left"
    if [[ "$before" != "$(tree_hash d)" ]]; then
        cat "$SCR/out.log"; diff -r "$O" "$HOME" || true
        die "the scratch HOME or bin dir changed"
    fi
    ok "every file, the binaries and ~/.klugutils are as they were"
done

step "megabox: --migrate"
run_install --migrate || { cat "$SCR/out.log"; die "--migrate failed (megabox)"; }
ok "exits 0"
C="$NEW/config/config.toml"
cmp -s "$O/.config/tatami/config.toml" "$NEW/config/config.toml.pre-1.6.1" \
    && ok "the original is kept, byte for byte, as config/config.toml.pre-1.6.1" || die "backup missing or changed"
grep -qxF 'command = "~/.klugutils/data/tatami/config/sysinfo.sh"   # alt+i: system stats on the sheet' "$C" \
    && ok "[info] command names config/sysinfo.sh, comment kept" || die "info line: $(grep '^command' "$C")"
grep -qxF '"alt+shift+s" = "exec-and-forget ~/.klugutils/data/tatami/config/shot.sh"   # ~/.config/tatami/shot.sh, beside this' "$C" \
    && ok "the exec binding names config/shot.sh, its comment untouched" || die "binding: $(grep 'alt+shift+s' "$C")"
[[ "$(diff "$NEW/config/config.toml.pre-1.6.1" "$C" | grep -c '^[<>]')" == "4" ]] \
    && ok "only those two lines differ" || die "diff: $(diff "$NEW/config/config.toml.pre-1.6.1" "$C")"
[[ "$(grep -c 'config.toml line' "$SCR/out.log")" == "2" ]] && ok "one line printed per reference" || die "printed: $(grep 'config.toml line' "$SCR/out.log")"
grep -qF "config.toml line 5: ~/.config/tatami/sysinfo.sh → ~/.klugutils/data/tatami/config/sysinfo.sh" "$SCR/out.log" \
    && ok "printed: line 5" || die "line 5 not printed"
[[ "$(mode_of "$C")" == "600" ]] && ok "config.toml keeps 0600" || die "config.toml mode $(mode_of "$C")"
cmp -s "$O/.config/tatami/sysinfo.sh" "$NEW/config/sysinfo.sh" && ok "arrived: config/sysinfo.sh" || die "sysinfo.sh"
[[ "$(mode_of "$NEW/config/sysinfo.sh")" == "700" ]] && ok "sysinfo.sh keeps its mode (0700)" || die "sysinfo.sh mode $(mode_of "$NEW/config/sysinfo.sh")"
# Run both as tatamid does (/bin/sh -c, so ~ expands as before).
info_cmd="$(sed -n 's/^command = "\(.*\)" .*/\1/p' "$C")"
[[ "$(/bin/sh -c "$info_cmd")" == "ran	$NEW/config/sysinfo.sh" ]] \
    && ok "the info command runs config/sysinfo.sh" || die "info: $(/bin/sh -c "$info_cmd" 2>&1)"
exec_cmd="$(sed -n 's/^"alt+shift+s" = "exec-and-forget \(.*\)" .*/\1/p' "$C")"
/bin/sh -c "$exec_cmd" && [[ "$(cat "$HOME/shot-ran")" == "$NEW/config/shot.sh" ]] \
    && ok "the exec binding runs config/shot.sh" || die "exec: $exec_cmd"
rm -f "$HOME/shot-ran"
[[ ! -e "$HOME/.config/tatami" ]] && ok "gone: .config/tatami" || die ".config/tatami still there"
cmp -s "$O/.klugutils/data/yoink/vault.db" "$KLUG_HOME/data/yoink/vault.db" \
    && cmp -s "$O/.klugutils/registry.db" "$KLUG_HOME/registry.db" \
    && ok "the other product's data and klug's registry untouched" || die "something else under ~/.klugutils changed"
[[ -d "$NEW/state/log" && -d "$NEW/run" ]] && ok "state/ and run/ made" || die "state/ or run/ missing"
[[ "$(field config)" == "$NEW/config/config.toml" ]] && ok "tatami paths: config" || die "config: $(field config)"
[[ "$(field state)" == "$NEW/state" ]] && ok "tatami paths: state" || die "state: $(field state)"
[[ "$(field socket)" == "$XDG_RUNTIME_DIR/tatami/sock" ]] && ok "tatami paths: socket in XDG_RUNTIME_DIR" || die "socket: $(field socket)"
[[ "$("$BIN_DIR/tatami" --version)" == "tatami $NEW_VERSION"* ]] && ok "1.3.6 replaced by $NEW_VERSION" || die "version"
[[ "$(pgrep -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)" == "$real_tatamid" ]] && ok "started no tatamid" || die "a tatamid started"
if [[ "$MAC" == "0" ]]; then
    grep -q "X session starts it" "$SCR/out.log" && ok "says the X session starts it" || die "no word on starting"
fi
run_install --upgrade || { cat "$SCR/out.log"; die "--upgrade failed (megabox)"; }
ok "--upgrade after it exits 0"
unset XDG_RUNTIME_DIR

# ---------------------------------------------------------------------------
# macOS: a rollback with the agent loaded takes it out and must put it
# back. launchctl, pgrep and pkill are fakes first on PATH (they would
# see the real session); the fake's bootstrap fails as many times as
# $W/bootstrap-fails says, as launchd does for a label still on its way
# out.
if [[ "$MAC" == "1" ]]; then
    FAKES="$SCR/fakes"; W="$SCR/world"
    mkdir -p "$FAKES" "$W"
    cat > "$FAKES/launchctl" <<'EOF'
#!/bin/sh
W="$FAKE_WORLD"
echo "launchctl $*" >> "$W/calls.log"
case "$1" in
    print) [ -e "$W/loaded" ] || exit 113; printf '%s = {\n\tstate = not running\n}\n' "$2" ;;
    bootout) rm -f "$W/loaded" ;;
    bootstrap)
        n=$(cat "$W/bootstrap-fails" 2>/dev/null || echo 0)
        if [ "$n" -gt 0 ]; then echo $((n - 1)) > "$W/bootstrap-fails"; exit 5; fi
        touch "$W/loaded" ;;
    *) exit 0 ;;
esac
EOF
    printf '#!/bin/sh\nexit 1\n' > "$FAKES/pgrep"
    printf '#!/bin/sh\nexit 1\n' > "$FAKES/pkill"
    chmod 755 "$FAKES"/*
    for fails in 1 9; do
        step "--migrate rolls back with the agent loaded; its bootstrap fails $fails time(s)"
        scratch_env "agent$fails"
        old_binaries
        old_layout
        rm -f "$W"/*; touch "$W/loaded"; echo "$fails" > "$W/bootstrap-fails"
        if PATH="$FAKES:$PATH" FAKE_WORLD="$W" KLUG_SCRATCH_LAUNCHD=1 \
            KLUG_MIGRATE_FAIL_AFTER=rename run_install --migrate; then
            cat "$SCR/out.log"; die "--migrate succeeded with a failure injected"
        fi
        grep -q "launchctl bootout gui/$(id -u)/com.vgupta.tatami" "$W/calls.log" \
            && ok "took the agent out" || { cat "$SCR/out.log"; die "no bootout"; }
        plist="$HOME/Library/LaunchAgents/com.vgupta.tatami.plist"
        if [[ "$fails" == "1" ]]; then
            [[ -e "$W/loaded" ]] && ok "tried again and the agent is back" \
                || { cat "$SCR/out.log"; die "the agent was left unloaded"; }
            grep -q "launchd started the old tatamid" "$SCR/out.log" && ok "says so" || die "no word"
        else
            [[ ! -e "$W/loaded" ]] || die "the fake loaded it after all"
            grep -q "NOT loaded" "$SCR/out.log" && ok "says loudly the agent is not loaded" \
                || { cat "$SCR/out.log"; die "an unloaded agent went unsaid"; }
            grep -qF "launchctl bootstrap gui/$(id -u) $plist" "$SCR/out.log" \
                && ok "with the exact command" || { cat "$SCR/out.log"; die "no command given"; }
        fi
    done
fi

# ---------------------------------------------------------------------------
step "the user's tatamid"
now="$(pgrep -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)"
[[ "$now" == "$real_tatamid" ]] && ok "same pid(s) as before: ${now:-none}" || die "tatamid pids changed: '$real_tatamid' → '$now'"

printf '\n%d checks passed\n' "$pass"
