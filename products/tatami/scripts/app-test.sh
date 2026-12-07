#!/usr/bin/env bash
# macOS: scripts/install.sh and Tatami.app (1.10.0), in scratch HOMEs.
#
# Nothing real is touched: KLUG_SCRATCH=1 throughout (ad-hoc signing, no
# launchctl, pgrep or pkill, never /Applications, no LaunchServices), and
# tatamid is never run, not even `--version` (it would install a key tap
# beside the user's). The cases that need launchd use fakes of launchctl,
# pgrep and pkill first on PATH and stand-ins for both binaries
# (KLUG_SCRATCH_LAUNCHD=1), as scripts/launchd-swap-test.sh does. Cases:
#
#   1. a fresh install: Tatami.app in ~/Applications (bundle id, the daemon
#      as its executable, LSUIElement, the version), signed and verified,
#      both binaries links into it, the CLI working through its link, and
#      the agent `tatami service write-plist` writes runs the app's tatamid;
#      run again unchanged, it leaves the app and its .prev alone;
#   2. the first upgrade from the bare binaries of 1.9: the app, the bare
#      binaries kept as .tatamid.prev and .tatami.prev, the plist pointed
#      at the app's tatamid; with launchd (fakes): a quit, then the agent
#      out and in again, no hot swap, and launchd runs the app's tatamid;
#   3. --rollback: from the first app back to the bare binaries (the app
#      aside, the plist back on $BIN_DIR/tatamid), and from one app to the
#      one before and forward again; a build that does not run is never
#      installed;
#   4. the app folder: /Applications when writable (a stand-in, through
#      KLUG_SCRATCH_SYSTEM_APPS), else ~/Applications; APP_DIR wins; a
#      scratch install refuses /Applications.
#
# Usage: scripts/app-test.sh   (builds release binaries unless
# TATAMI_BIN=<dir> names them; KEEP=1 keeps the scratch dir)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "app-test: macOS only (Tatami.app); skipped"
    exit 0
fi

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  {
    printf '  FAIL %s\n' "$*" >&2
    [[ -f "${OUT:-}" ]] && sed 's/^/       /' "$OUT" >&2
    [[ -f "${W:-}/calls.log" ]] && sed 's/^/       call: /' "$W/calls.log" >&2
    exit 1
}
step() { printf '\n== %s\n' "$*"; }

real_tatamid="$(pgrep -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)"
REAL_PATH="$PATH"
SCR="$(mktemp -d "${TMPDIR:-/tmp}/tatami-app-test.XXXXXX")"
SCR="$(cd "$SCR" && pwd -P)"
cleanup() {
    chmod -R u+w "$SCR" 2>/dev/null || true
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT

if [[ -n "${TATAMI_BIN:-}" ]]; then
    BUILD="$TATAMI_BIN"
else
    step "build (release)"
    (cd "$ROOT" && cargo build -q --release --locked -p tatamid -p tatami)
    BUILD="$ROOT/target/release"
fi
[[ -x "$BUILD/tatamid" && -x "$BUILD/tatami" ]] || die "no tatamid and tatami in $BUILD"
VERSION="$("$BUILD/tatami" --version | awk '{print $2}')"
echo "tatami $VERSION from $BUILD"

# A scratch HOME and bin dir, named $1; the build to install in TATAMI_BIN.
scratch() {
    local d="$SCR/$1"
    export HOME="$d/home" BIN_DIR="$d/bin" KLUG_HOME="$d/home/.klugutils"
    export KLUG_SCRATCH=1 TATAMI_BIN="$BUILD"
    unset KLUG_SCRATCH_LAUNCHD KLUG_SCRATCH_SYSTEM_APPS APP_DIR TATAMI_NO_APP TATAMI_NO_RELAUNCH
    unset TATAMI_NO_SERVICE XDG_RUNTIME_DIR XDG_CONFIG_HOME XDG_STATE_HOME TATAMI_SOCK TATAMI_CONFIG
    unset TATAMI_STATE_DIR SIGN_IDENTITY TATAMI_CODESIGN_CERT KLUG KLUG_GRANT
    mkdir -p "$HOME/Library/LaunchAgents" "$BIN_DIR"
    case "$HOME" in "$SCR"/*) ;; *) die "HOME is not in the scratch dir" ;; esac
    APP="$HOME/Applications/Tatami.app"
    OUT="$d/out.log"
}
run() {
    "$ROOT/scripts/install.sh" "$@" > "$OUT" 2>&1
}
said() { grep -qF "$1" "$OUT"; }
plist_program() {
    /usr/bin/plutil -extract ProgramArguments.0 raw -o - "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" 2>/dev/null
}
info_key() { /usr/bin/plutil -extract "$2" raw -o - "$1/Contents/Info.plist" 2>/dev/null; }
is_link_to() { [[ -L "$1" && "$(readlink "$1")" == "$2" ]]; }
hash_of() { shasum -a 256 "$1" | awk '{print $1}'; }
tree_of() { (cd "$1" && find . -print0 | sort -z | xargs -0 shasum -a 256 2>/dev/null; find . | sort) | shasum -a 256 | awk '{print $1}'; }
# The bare layout of 1.9: both binaries as files, their hashes beside them,
# and the plist their CLI writes (it names $BIN_DIR/tatamid).
bare_layout() {
    local b
    for b in tatamid tatami; do
        install -m 755 "$BUILD/$b" "$BIN_DIR/$b"
        codesign --force --sign - --identifier com.vgupta.tatami "$BIN_DIR/$b" 2>/dev/null
        hash_of "$BUILD/$b" > "$BIN_DIR/.$b.sha256"
    done
    "$BIN_DIR/tatami" service write-plist >/dev/null || die "the bare CLI could not write the plist"
    [[ "$(plist_program)" == "$BIN_DIR/tatamid" ]] || die "the bare plist names $(plist_program)"
}

# ---------------------------------------------------------------------------
step "1. a fresh install"
scratch fresh
run || die "install failed"
ok "exits 0"
[[ -d "$APP" ]] && ok "Tatami.app is in ~/Applications" || die "no $APP"
for b in tatamid tatami; do
    [[ -x "$APP/Contents/MacOS/$b" ]] || die "no Contents/MacOS/$b"
    cmp -s "$BUILD/$b" "$APP/Contents/MacOS/$b" && die "Contents/MacOS/$b is unsigned (same bytes as the build)"
    is_link_to "$BIN_DIR/$b" "$APP/Contents/MacOS/$b" || die "$BIN_DIR/$b is not a link into the app: $(ls -l "$BIN_DIR/$b")"
done
ok "both binaries are in Contents/MacOS, and $BIN_DIR has links to them"
[[ "$(info_key "$APP" CFBundleIdentifier)" == "com.vgupta.tatami" ]] && ok "bundle id com.vgupta.tatami" || die "bundle id"
[[ "$(info_key "$APP" CFBundleExecutable)" == "tatamid" ]] && ok "the daemon is the bundle's executable" || die "executable"
[[ "$(info_key "$APP" LSUIElement)" == "true" ]] && ok "LSUIElement: no Dock icon, no window" || die "LSUIElement"
[[ "$(info_key "$APP" CFBundleShortVersionString)" == "$VERSION" ]] && ok "version $VERSION" || die "version $(info_key "$APP" CFBundleShortVersionString)"
[[ "$(info_key "$APP" CFBundleName)" == "Tatami" ]] && ok "named Tatami (what System Settings lists)" || die "name"
codesign --verify --strict "$APP" 2>/dev/null && ok "the signature verifies (--strict)" || die "codesign --verify: $(codesign --verify --strict --verbose "$APP" 2>&1)"
sig="$(codesign -dvv "$APP" 2>&1)"
[[ "$sig" == *"Identifier=com.vgupta.tatami"* && "$sig" == *"Format=app bundle"* && "$sig" == *"Signature=adhoc"* ]] \
    && ok "signed ad hoc as the app com.vgupta.tatami" || die "codesign -dvv: $sig"
[[ "$(codesign -dvv "$BIN_DIR/tatamid" 2>&1)" == *"Format=app bundle"* ]] \
    && ok "the link is the app to the Security framework" || die "the link is not seen as the app"
[[ "$(codesign -dvv "$APP/Contents/MacOS/tatami" 2>&1)" == *"Identifier=com.vgupta.tatami.cli"* ]] \
    && ok "the CLI inside is signed as com.vgupta.tatami.cli" || die "CLI identifier"
[[ "$("$BIN_DIR/tatami" --version)" == "tatami $VERSION"* ]] && ok "tatami --version through the link" || die "CLI through link"
[[ ! -e "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" ]] && ok "no agent in a scratch install" || die "a plist appeared"
"$BIN_DIR/tatami" service write-plist >/dev/null || die "write-plist"
[[ "$(plist_program)" == "$APP/Contents/MacOS/tatamid" ]] \
    && ok "the agent the CLI writes runs the app's tatamid, not the link" || die "plist runs $(plist_program)"
[[ "$(/usr/bin/plutil -extract AssociatedBundleIdentifiers.0 raw -o - "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" 2>/dev/null)" == "com.vgupta.tatami" ]] \
    && ok "the agent names the app (Login Items lists it as Tatami)" || die "no AssociatedBundleIdentifiers"
/usr/bin/plutil -lint -s "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" && ok "the plist lints" || die "plist lint"
[[ ! -e "$HOME/Applications/.Tatami.app.new" && ! -e "$HOME/Applications/.Tatami.app.prev" ]] \
    && ok "no stage and no .prev left" || die "stage or .prev left"
before="$(tree_of "$APP")"
run --upgrade || die "second --upgrade failed"
said "Tatami.app is unchanged" && ok "an unchanged build leaves the app alone" || die "rebuilt an unchanged app"
[[ "$(tree_of "$APP")" == "$before" && ! -e "$HOME/Applications/.Tatami.app.prev" ]] \
    && ok "same bytes, no .prev made" || die "the app changed"

# ---------------------------------------------------------------------------
step "2. the first upgrade from the bare binaries (no launchd)"
scratch bare
bare_layout
bare_d="$(hash_of "$BIN_DIR/tatamid")" bare_c="$(hash_of "$BIN_DIR/tatami")"
run --upgrade || die "--upgrade failed"
ok "exits 0"
for b in tatamid tatami; do
    is_link_to "$BIN_DIR/$b" "$APP/Contents/MacOS/$b" || die "$BIN_DIR/$b: $(ls -l "$BIN_DIR/$b")"
    [[ -f "$BIN_DIR/.$b.prev" && ! -L "$BIN_DIR/.$b.prev" ]] || die "no $BIN_DIR/.$b.prev"
done
[[ "$(hash_of "$BIN_DIR/.tatamid.prev")" == "$bare_d" && "$(hash_of "$BIN_DIR/.tatami.prev")" == "$bare_c" ]] \
    && ok "the bare binaries are kept, byte for byte, as .tatamid.prev and .tatami.prev" || die "the kept binaries differ"
ok "links into the app in their place"
[[ "$(plist_program)" == "$APP/Contents/MacOS/tatamid" ]] && ok "the plist now runs the app's tatamid" || die "plist runs $(plist_program)"
said "launchd's agent runs $BIN_DIR/tatamid" && ok "says the agent ran the bare binary" || die "no word on the old agent"
said "the agent is not loaded" && ok "and, not loaded, that launchd reads it at the next login" || die "no word on loading"
[[ ! -e "$HOME/Applications/.Tatami.app.prev" ]] && ok "no app before it: no .Tatami.app.prev" || die ".prev without an app before"

step "3a. --rollback to the bare binaries"
run --rollback || die "--rollback failed"
for b in tatamid tatami; do
    [[ -f "$BIN_DIR/$b" && ! -L "$BIN_DIR/$b" && ! -e "$BIN_DIR/.$b.prev" ]] || die "$BIN_DIR/$b not back"
done
[[ "$(hash_of "$BIN_DIR/tatamid")" == "$bare_d" && "$(hash_of "$BIN_DIR/tatami")" == "$bare_c" ]] \
    && ok "the bare binaries are back, byte for byte" || die "different bytes back"
[[ ! -e "$APP" && -d "$HOME/Applications/.Tatami.app.prev" ]] && ok "the app went aside as .Tatami.app.prev" || die "the app is still there"
[[ "$(plist_program)" == "$BIN_DIR/tatamid" ]] && ok "the plist runs $BIN_DIR/tatamid again" || die "plist runs $(plist_program)"
run --rollback && die "a second --rollback from the bare layout succeeded"
said "nothing to roll back" && ok "a second --rollback says there is nothing to roll back" || die "no word"
run --upgrade || die "--upgrade after the rollback failed"
is_link_to "$BIN_DIR/tatamid" "$APP/Contents/MacOS/tatamid" && [[ "$(plist_program)" == "$APP/Contents/MacOS/tatamid" ]] \
    && ok "the next upgrade moves to the app again" || die "not back on the app"
TATAMI_NO_APP=1 run --upgrade || die "TATAMI_NO_APP=1 --upgrade failed"
[[ -f "$BIN_DIR/tatamid" && ! -L "$BIN_DIR/tatamid" && ! -e "$APP" && "$(plist_program)" == "$BIN_DIR/tatamid" ]] \
    && ok "TATAMI_NO_APP=1 installs the bare binaries, the app aside, the plist on them" || die "TATAMI_NO_APP=1: $(ls -la "$BIN_DIR")"

step "3b. --rollback from one app to the one before, and forward again"
scratch apps
STANDIN="$SCR/standin"
mkdir -p "$STANDIN/v1" "$STANDIN/v2" "$STANDIN/broken"
for v in v1 v2; do
    # `paths` as a build from 1.9 on answers it (data/tatami): a build
    # that can't would have the installer seed the old folders, which the
    # next run refuses (migration ended).
    printf '#!/bin/sh\n[ "$1" = --version ] && echo "tatami 9.%s.0 (protocol 1)" && exit 0\n[ "$1" = paths ] && echo "config  $KLUG_HOME/data/tatami/config/config.toml" && echo "state  $KLUG_HOME/data/tatami/state" && exit 0\nexit 0\n' "${v#v}" > "$STANDIN/$v/tatami"
    printf '#!/bin/sh\necho "EXEC tatamid $*" >> "%s/exec.log"\n' "$SCR" > "$STANDIN/$v/tatamid"
done
printf '#!/bin/sh\nexit 1\n' > "$STANDIN/broken/tatami"
cp "$STANDIN/v2/tatamid" "$STANDIN/broken/tatamid"
chmod 755 "$STANDIN"/*/*
TATAMI_BIN="$STANDIN/v1" run || die "v1 install failed"
TATAMI_BIN="$STANDIN/v2" run --upgrade || die "v2 upgrade failed"
[[ "$("$BIN_DIR/tatami" --version)" == "tatami 9.2.0"* ]] && ok "v2 installed" || die "not v2"
[[ "$(info_key "$HOME/Applications/.Tatami.app.prev" CFBundleShortVersionString)" == "9.1.0" ]] \
    && ok "v1 is kept as .Tatami.app.prev" || die "no v1 kept"
v2tree="$(tree_of "$APP")"
TATAMI_BIN="$STANDIN/broken" run --upgrade && die "a build whose tatami does not run was installed"
[[ "$(tree_of "$APP")" == "$v2tree" && ! -e "$HOME/Applications/.Tatami.app.new" ]] \
    && ok "a build that does not run is not installed: the app, byte for byte, and no stage left" || die "the app changed"
[[ "$(info_key "$HOME/Applications/.Tatami.app.prev" CFBundleShortVersionString)" == "9.1.0" ]] \
    && ok "and the .prev is still v1" || die ".prev lost"
run --rollback || die "--rollback failed"
[[ "$("$BIN_DIR/tatami" --version)" == "tatami 9.1.0"* ]] && ok "--rollback: v1 runs" || die "not v1 after --rollback"
[[ "$(info_key "$HOME/Applications/.Tatami.app.prev" CFBundleShortVersionString)" == "9.2.0" ]] \
    && ok "v2 is now the .prev" || die "v2 not kept"
is_link_to "$BIN_DIR/tatamid" "$APP/Contents/MacOS/tatamid" && ok "the links still name the app" || die "links"
run --rollback || die "second --rollback failed"
[[ "$("$BIN_DIR/tatami" --version)" == "tatami 9.2.0"* ]] && ok "a second --rollback goes forward to v2" || die "not v2"
[[ ! -e "$SCR/exec.log" ]] && ok "tatamid was never run" || die "tatamid ran: $(cat "$SCR/exec.log")"

# ---------------------------------------------------------------------------
step "2b. the first upgrade from the bare binaries, launchd running tatamid (fakes)"
scratch launchd
FAKES="$SCR/fakes" W="$SCR/world"
mkdir -p "$FAKES" "$W" "$W/run" "$W/state/log"
cat > "$FAKES/launchctl" <<'EOF'
#!/bin/sh
W="$FAKE_WORLD"
echo "launchctl $*" >> "$W/calls.log"
case "$1" in
    print)
        [ -e "$W/loaded" ] || exit 113
        printf '%s = {\n\tstate = running\n\tprogram = %s\n\tpid = %s\n}\n' "$2" "$(cat "$W/program")" "$(cat "$W/launchd_pid")" ;;
    bootout) rm -f "$W/loaded"; : > "$W/pids"; : > "$W/launchd_pid" ;;
    bootstrap)
        touch "$W/loaded"
        /usr/bin/plutil -extract ProgramArguments.0 raw -o - "$3" > "$W/program"
        echo 4242 > "$W/launchd_pid"; echo 4242 > "$W/pids" ;;
    kickstart) echo "unexpected kickstart" >> "$W/calls.log" ;;
esac
EOF
cat > "$FAKES/pgrep" <<'EOF'
#!/bin/sh
for a in "$@"; do last="$a"; done
[ "$last" = tatamid ] || exit 1
[ -s "$FAKE_WORLD/pids" ] || exit 1
cat "$FAKE_WORLD/pids"
EOF
cat > "$FAKES/pkill" <<'EOF'
#!/bin/sh
echo "pkill $*" >> "$FAKE_WORLD/calls.log"
: > "$FAKE_WORLD/pids"
EOF
SRC="$SCR/fake-src"
mkdir -p "$SRC"
cat > "$SRC/tatami" <<'EOF'
#!/bin/sh
W="$FAKE_WORLD"
echo "tatami $*" >> "$W/calls.log"
case "$1" in
    --version) echo "tatami 1.10.0 (protocol 1)" ;;
    paths) printf 'config  %s\nkeymaps %s\nstate   %s\nlog     %s\nsocket  %s\n' \
        "$W/cfg/config.toml" "$W/cfg/keymaps" "$W/state" "$W/state/log/tatamid.log" "$W/run/sock" ;;
    socket-path) echo "$W/run/sock" ;;
    ping) [ -s "$W/pids" ] || exit 1; echo "pong: tatamid 1.10.0, Accessibility NOT granted, 0 windows on 1 workspaces" ;;
    quit) : > "$W/pids"; echo ok ;;
    service)
        if [ "$2" = write-plist ]; then
            d="$(dirname "$0")/tatamid"; [ -L "$d" ] && d="$(readlink "$d")"
            printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>Label</key><string>com.vgupta.tatami</string><key>ProgramArguments</key><array><string>%s</string></array></dict></plist>\n' "$d" \
                > "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist"
        fi ;;
esac
EOF
printf '#!/bin/sh\n[ "$1" = --version ] && printf "tatamid 1.10.0\\nhandoff 1\\n" && exit 0\necho "EXEC tatamid $*" >> "$FAKE_WORLD/calls.log"\n' > "$SRC/tatamid"
chmod 755 "$FAKES"/* "$SRC"/*
export FAKE_WORLD="$W" KLUG_SCRATCH_LAUNCHD=1 TATAMI_BIN="$SRC"
PATH="$FAKES:$PATH"
[[ "$(command -v launchctl)" == "$FAKES/launchctl" && "$(command -v pgrep)" == "$FAKES/pgrep" ]] \
    || die "the fakes are not first on PATH; refusing to go on"
# 1.9.0 as launchd runs it: bare binaries, the plist and the job on them.
for b in tatamid tatami; do install -m 755 "$SRC/$b" "$BIN_DIR/$b"; echo old > "$BIN_DIR/.$b.sha256"; done
"$BIN_DIR/tatami" service write-plist
: > "$W/calls.log"
touch "$W/loaded"; echo "$BIN_DIR/tatamid" > "$W/program"; echo 500 > "$W/launchd_pid"; echo 500 > "$W/pids"
run --upgrade || die "--upgrade failed"
grep -qxF "tatami quit" "$W/calls.log" && ok "quits the bare tatamid (layout saved, windows un-parked)" || die "no quit"
! grep -qF "hot-swap" "$W/calls.log" && ok "no hot swap (launchd would keep the old program)" || die "asked for a hot swap"
grep -n "launchctl bootout gui/$(id -u)/com.vgupta.tatami" "$W/calls.log" >/dev/null \
    && grep -n "launchctl bootstrap gui/$(id -u) $HOME/Library/LaunchAgents/com.vgupta.tatami.plist" "$W/calls.log" >/dev/null \
    && ok "the agent goes out and in again" || die "no reload"
[[ "$(cat "$W/program")" == "$APP/Contents/MacOS/tatamid" ]] && ok "launchd now runs the app's tatamid" || die "launchd runs $(cat "$W/program")"
[[ "$(cat "$W/pids")" == "4242" ]] && ok "only launchd's tatamid runs" || die "pids: $(cat "$W/pids")"
! grep -qF "unexpected kickstart" "$W/calls.log" && ok "no kickstart of the old definition" || die "kickstarted"
said "Tatami.app is a new app" && ok "says the app asks for Accessibility once" || die "no word on the grant"
! grep -qF "EXEC tatamid" "$W/calls.log" && ok "never ran tatamid itself" || die "ran tatamid"
: > "$W/calls.log"
run --upgrade || die "second --upgrade failed"
! grep -qE "bootout|bootstrap|tatami quit" "$W/calls.log" && ok "the next upgrade leaves the agent alone" || die "reloaded again"
unset KLUG_SCRATCH_LAUNCHD FAKE_WORLD
PATH="$REAL_PATH"

# ---------------------------------------------------------------------------
step "4. where the app goes"
scratch sysw
export KLUG_SCRATCH_SYSTEM_APPS="$SCR/sysw/Applications"
mkdir -p "$KLUG_SCRATCH_SYSTEM_APPS"
run || die "install failed"
[[ -d "$KLUG_SCRATCH_SYSTEM_APPS/Tatami.app" && ! -e "$APP" ]] && ok "/Applications when writable" || die "not in the system folder"
is_link_to "$BIN_DIR/tatamid" "$KLUG_SCRATCH_SYSTEM_APPS/Tatami.app/Contents/MacOS/tatamid" && ok "linked there" || die "link"
scratch sysro
export KLUG_SCRATCH_SYSTEM_APPS="$SCR/sysro/Applications"
mkdir -p "$KLUG_SCRATCH_SYSTEM_APPS"
chmod 555 "$KLUG_SCRATCH_SYSTEM_APPS"
run || die "install failed"
[[ -d "$APP" && ! -e "$KLUG_SCRATCH_SYSTEM_APPS/Tatami.app" ]] && ok "\$HOME/Applications when /Applications is not writable" || die "wrong folder"
is_link_to "$BIN_DIR/tatamid" "$APP/Contents/MacOS/tatamid" && ok "linked there" || die "link"
scratch given
export APP_DIR="$SCR/given/apps"
run || die "install failed"
[[ -d "$APP_DIR/Tatami.app" ]] && ok "APP_DIR wins (klug passes the folder it recorded)" || die "APP_DIR ignored"
export APP_DIR=/Applications
# The real Tatami.app may be installed there: it must be left as it was.
real_before="$(stat -f '%i %m' /Applications/Tatami.app 2>/dev/null || echo none)"
run && die "a scratch install used /Applications"
said "never uses /Applications" && ok "a scratch install refuses /Applications" || die "no refusal"
[[ "$(stat -f '%i %m' /Applications/Tatami.app 2>/dev/null || echo none)" == "$real_before" ]] \
    && ok "/Applications/Tatami.app is as it was" || die "/Applications/Tatami.app changed"
unset APP_DIR KLUG_SCRATCH_SYSTEM_APPS

# ---------------------------------------------------------------------------
step "the user's tatamid"
now="$(pgrep -x tatamid 2>/dev/null | sort | tr '\n' ' ' || true)"
[[ "$now" == "$real_tatamid" ]] && ok "same pid(s) as before: ${now:-none}" || die "tatamid pids changed: '$real_tatamid' → '$now'"

printf '\n%d checks passed\n' "$pass"
