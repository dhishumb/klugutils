#!/usr/bin/env bash
# macOS: scripts/install.sh and Plyterm.app (3.20.0), in scratch HOMEs.
#
# Nothing real is touched: KLUG_SCRATCH=1 throughout (ad-hoc signing, no
# certificate, never /Applications, no LaunchServices, no window), and no
# plyd is started: the real build is only asked `--version` (what the
# installer itself does), and the case that needs a key check installs
# stand-ins whose plyd answers `--version` and refuses `--check-key`.
# Cases:
#
#   1. a fresh install: Plyterm.app in ~/Applications with ply, plyd and
#      ply-ai inside (bundle id, executable, icon, usage strings, version),
#      signed and verified, plyd and ply-ai signed under their own names,
#      $BIN_DIR's three links into it, `ply --version` through its link;
#      run again unchanged, it leaves the app alone;
#   2. the first upgrade from 3.19's layout (bare binaries, the script
#      Plyterm.app): the real app, the script app kept as .Plyterm.app.prev,
#      the bare binaries kept as .<bin>.prev, the one-time grant note;
#   3. a changed build: a new app, the one before kept as .Plyterm.app.prev;
#   4. a new plyd that can't read the state's key (klug's restart path,
#      KLUG_PLY_RESTART=1): what the install replaced goes back, both from
#      an app (the two apps trade places) and from the bare layout (the
#      bare binaries over the links, the app aside);
#   5. PLY_NO_APP=1: bare binaries over the links, the app aside;
#   6. a scratch install refuses APP_DIR=/Applications.
#
# Usage: scripts/test-app.sh   (builds release binaries unless PLY_BIN=<dir>
# names them; KEEP=1 keeps the scratch dir)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "test-app: macOS only (Plyterm.app); skipped"
    exit 0
fi

pass=0
ok()   { printf '  ok   %s\n' "$*"; pass=$((pass + 1)); }
die()  {
    printf '  FAIL %s\n' "$*" >&2
    [[ -f "${OUT:-}" ]] && sed 's/^/       /' "$OUT" >&2
    exit 1
}
step() { printf '\n== %s\n' "$*"; }

SCR="$(mktemp -d "${TMPDIR:-/tmp}/ply-app-test.XXXXXX")"
SCR="$(cd "$SCR" && pwd -P)"
cleanup() {
    chmod -R u+w "$SCR" 2>/dev/null || true
    if [[ "${KEEP:-0}" == "1" ]]; then echo "kept $SCR"; else rm -rf "$SCR"; fi
}
trap cleanup EXIT

if [[ -n "${PLY_BIN:-}" ]]; then
    BUILD="$PLY_BIN"
else
    step "build (release)"
    (cd "$ROOT" && cargo build -q --release --workspace)
    BUILD="$ROOT/target/release"
fi
for b in ply plyd ply-ai; do
    [[ -x "$BUILD/$b" ]] || die "no $b in $BUILD"
done
VERSION="$("$BUILD/ply" --version | head -1 | awk '{print $2}')"
echo "ply $VERSION from $BUILD"

# Stand-ins: a plyd that answers --version and can't read the key.
FAKE="$SCR/fake"
mkdir -p "$FAKE"
cat > "$FAKE/main.rs" <<'EOF'
fn main() {
    let me = std::env::args().next().unwrap_or_default();
    let name = me.rsplit('/').next().unwrap_or("").to_string();
    match std::env::args().nth(1).as_deref() {
        Some("--version") if name == "plyd" => println!("plyd 9.9.9\nhandoff 1\nkeyfd 1"),
        Some("--version") => println!("{name} 9.9.9"),
        Some("--check-key") => { println!("plyd: no key (stand-in)"); std::process::exit(1) }
        _ => {}
    }
}
EOF
rustc -O -o "$FAKE/ply" "$FAKE/main.rs" 2>/dev/null || die "rustc"
cp "$FAKE/ply" "$FAKE/plyd" && cp "$FAKE/ply" "$FAKE/ply-ai"

# A scratch HOME and bin dir, named $1; the build to install in PLY_BIN.
scratch() {
    local d="$SCR/$1"
    export HOME="$d/home" BIN_DIR="$d/bin" KLUG_HOME="$d/home/.klugutils"
    export KLUG_SCRATCH=1 PLY_BIN="$BUILD" PLY_NO_RELAUNCH=1
    unset APP_DIR PLY_NO_APP KLUG KLUG_GRANT KLUG_PLY_RESTART SIGN_IDENTITY PLY_CODESIGN_CERT
    unset XDG_RUNTIME_DIR XDG_DATA_HOME PLY_STATE_DIR PLY_CONFIG_DIR PLY_SKIP_CODESIGN PLY_SKIP_MACAPP
    mkdir -p "$HOME" "$BIN_DIR"
    case "$HOME" in "$SCR"/*) ;; *) die "HOME is not in the scratch dir" ;; esac
    APPS="$HOME/Applications"
    APP="$APPS/Plyterm.app"
    OUT="$d/out.log"
}
run() { "$ROOT/scripts/install.sh" "$@" > "$OUT" 2>&1; }
said() { grep -qF "$1" "$OUT"; }
info_key() { /usr/bin/plutil -extract "$2" raw -o - "$1/Contents/Info.plist" 2>/dev/null; }
is_link_to() { [[ -L "$1" && "$(readlink "$1")" == "$2" ]]; }
hash_of() { shasum -a 256 "$1" | awk '{print $1}'; }
tree_of() { (cd "$1" && find . -type f -print0 | sort -z | xargs -0 shasum -a 256; find . | sort) | shasum -a 256 | awk '{print $1}'; }
real_app() { [[ -f "$1/Contents/MacOS/plyd" ]] && ! head -c 2 "$1/Contents/MacOS/ply" | grep -q '#!'; }
# 3.19's layout: three bare binaries with their hashes beside them, the
# plyd release, and the script app that exec'd $BIN_DIR/ply.
old_layout() {
    local b
    for b in ply plyd ply-ai; do
        install -m 755 "$BUILD/$b" "$BIN_DIR/$b"
        codesign --force --sign - "$BIN_DIR/$b" 2>/dev/null
        hash_of "$BUILD/$b" > "$BIN_DIR/.$b.sha256"
    done
    echo "3.19.0" > "$BIN_DIR/.plyd.version"
    mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
    printf '#!/usr/bin/env bash\nexec "%s/ply" "$@"\n' "$BIN_DIR" > "$APP/Contents/MacOS/ply"
    chmod 755 "$APP/Contents/MacOS/ply"
    printf '<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.dhishumb.plyterm</string><key>CFBundleExecutable</key><string>ply</string></dict></plist>' \
        > "$APP/Contents/Info.plist"
}
links_ok() {
    local b
    for b in ply plyd ply-ai; do
        is_link_to "$BIN_DIR/$b" "$APP/Contents/MacOS/$b" || return 1
    done
}

# ---------------------------------------------------------------------------
step "1. a fresh install"
scratch fresh
run || die "install failed"
ok "exits 0"
real_app "$APP" && ok "Plyterm.app in ~/Applications holds the binaries" || die "no real $APP"
for b in ply plyd ply-ai; do
    [[ -x "$APP/Contents/MacOS/$b" && ! -L "$APP/Contents/MacOS/$b" ]] || die "no Contents/MacOS/$b"
    cmp -s "$BUILD/$b" "$APP/Contents/MacOS/$b" && die "Contents/MacOS/$b is unsigned (same bytes as the build)"
done
links_ok && ok "$BIN_DIR/{ply,plyd,ply-ai} are links into Contents/MacOS" || die "links: $(ls -l "$BIN_DIR")"
[[ "$(info_key "$APP" CFBundleIdentifier)" == "com.dhishumb.plyterm" ]] && ok "bundle id com.dhishumb.plyterm" || die "bundle id"
[[ "$(info_key "$APP" CFBundleExecutable)" == "ply" ]] && ok "the window is the bundle's executable" || die "executable"
[[ "$(info_key "$APP" CFBundleShortVersionString)" == "$VERSION" ]] && ok "version $VERSION" || die "version $(info_key "$APP" CFBundleShortVersionString)"
[[ -f "$APP/Contents/Resources/$(info_key "$APP" CFBundleIconFile).icns" ]] && ok "the icon file the plist names is there" || die "icon"
[[ -n "$(info_key "$APP" NSAppleEventsUsageDescription)" && -n "$(info_key "$APP" NSCameraUsageDescription)" ]] \
    && ok "usage strings for what programs in panes ask" || die "usage strings"
/usr/bin/plutil -lint -s "$APP/Contents/Info.plist" && ok "Info.plist lints" || die "plutil -lint"
codesign --verify --deep --strict "$APP" 2>/dev/null && ok "the signature verifies (--deep --strict)" \
    || die "codesign --verify: $(codesign --verify --deep --strict --verbose=2 "$APP" 2>&1)"
sig="$(codesign -dvv "$APP" 2>&1)"
[[ "$sig" == *"Identifier=com.dhishumb.plyterm"* && "$sig" == *"Format=app bundle"* && "$sig" == *"Signature=adhoc"* ]] \
    && ok "signed ad hoc as the app com.dhishumb.plyterm" || die "codesign -dvv: $sig"
[[ "$(codesign -dvv "$APP/Contents/MacOS/plyd" 2>&1)" == *"Identifier=plyd"* ]] \
    && ok "plyd inside is still signed as plyd (the state key's item trusts that name)" || die "plyd identifier"
[[ "$(codesign -dvv "$APP/Contents/MacOS/ply-ai" 2>&1)" == *"Identifier=ply-ai"* ]] && ok "ply-ai signed as ply-ai" || die "ply-ai identifier"
[[ "$("$BIN_DIR/ply" --version | head -1)" == "ply $VERSION"* ]] && ok "ply --version through the link" || die "ply through link"
[[ "$(cat "$BIN_DIR/.plyd.version")" == "$VERSION" ]] && ok ".plyd.version is $VERSION" || die ".plyd.version"
[[ "$(cat "$BIN_DIR/.plyd.sha256")" == "$(hash_of "$BUILD/plyd")" ]] && ok "the unsigned build's hash is beside the link" || die "sidecar"
[[ ! -e "$APPS/.Plyterm.app.new" && ! -e "$APPS/.Plyterm.app.prev" ]] && ok "no stage and no .prev left" || die "stage or .prev left"
said "Plyterm is now a real app" && ok "the one-time grant note (no app was here)" || die "no first-app note"
before="$(tree_of "$APP")"
run --upgrade || die "second --upgrade failed"
said "is unchanged" && ok "an unchanged build leaves the app alone" || die "rebuilt an unchanged app"
[[ "$(tree_of "$APP")" == "$before" ]] && ok "not a byte of it changed" || die "the app changed"
! said "Plyterm is now a real app" && ok "the note is said once" || die "the note again"

# ---------------------------------------------------------------------------
step "2. the first upgrade from 3.19's layout"
scratch first
old_layout
echo "stale" > "$BIN_DIR/.ply.sha256"     # the window changed: the app is built
run --upgrade || die "--upgrade failed"
real_app "$APP" && ok "the script app became the real one" || die "no real app"
[[ -f "$APPS/.Plyterm.app.prev/Contents/MacOS/ply" ]] && head -c 2 "$APPS/.Plyterm.app.prev/Contents/MacOS/ply" | grep -q '#!' \
    && ok "the script app is kept as .Plyterm.app.prev" || die "no script .prev"
links_ok && ok "the bare binaries became links" || die "links"
for b in ply plyd ply-ai; do
    [[ -f "$BIN_DIR/.$b.prev" && ! -L "$BIN_DIR/.$b.prev" ]] || die "no bare .$b.prev"
    [[ "$(codesign -dvv "$BIN_DIR/.$b.prev" 2>&1)" == *"Identifier=$b"* ]] || die ".$b.prev is not the bare build"
done
ok "the bare binaries are kept as .{ply,plyd,ply-ai}.prev"
said "Plyterm is now a real app" && ok "the one-time grant note" || die "no note"
said "tccutil reset All com.dhishumb.plyterm" && ok "it names the scoped reset, never a bare one" || die "no scoped reset"
codesign --verify --deep --strict "$APP" 2>/dev/null && ok "verifies" || die "verify"

# ---------------------------------------------------------------------------
step "3. a changed build"
before="$(tree_of "$APP")"
echo "stale" > "$BIN_DIR/.plyd.sha256"
run --upgrade || die "--upgrade failed"
real_app "$APPS/.Plyterm.app.prev" && ok "the app before is kept as .Plyterm.app.prev" || die "prev is not the real app"
[[ "$(tree_of "$APPS/.Plyterm.app.prev")" == "$before" ]] && ok "byte for byte" || die "prev differs"
links_ok && ok "the links name the new app" || die "links"
! said "Plyterm is now a real app" && ok "no note: the app was here" || die "note again"

# ---------------------------------------------------------------------------
step "4. a new plyd that can't read the state's key goes back (KLUG_PLY_RESTART=1)"
scratch back-app
run || die "first install"
before="$(tree_of "$APP")"
export PLY_BIN="$FAKE" KLUG_PLY_RESTART=1
if run --upgrade; then die "exit 0 with an unreadable key"; fi
said "klug-signal: ply-key-unreadable restored=1" && ok "says so to klug, restored=1" || die "no signal"
[[ "$(tree_of "$APP")" == "$before" ]] && ok "the app before is back, byte for byte" || die "the app was not put back"
[[ "$("$BIN_DIR/ply" --version | head -1)" == "ply $VERSION"* ]] && ok "ply through its link is $VERSION again" || die "ply"
[[ "$("$APPS/.Plyterm.app.prev/Contents/MacOS/ply" --version)" == "ply 9.9.9" ]] && ok "the refused build is .Plyterm.app.prev" || die "prev"
[[ ! -e "$BIN_DIR/.plyd.sha256" ]] && ok "the next install counts it as changed" || die "sidecar kept"
[[ "$(cat "$BIN_DIR/.plyd.version")" == "$VERSION" ]] && ok ".plyd.version back to $VERSION" || die ".plyd.version $(cat "$BIN_DIR/.plyd.version")"

scratch back-bare
old_layout
export PLY_BIN="$FAKE" KLUG_PLY_RESTART=1
if run --upgrade; then die "exit 0 with an unreadable key"; fi
said "restored=1" && ok "from the bare layout: restored=1" || die "no signal"
for b in ply plyd ply-ai; do
    [[ -f "$BIN_DIR/$b" && ! -L "$BIN_DIR/$b" ]] || die "$BIN_DIR/$b is not a file again"
    cmp -s "$BIN_DIR/$b" "$BIN_DIR/.$b.prev" || die "$BIN_DIR/$b is not the bare build"
done
ok "the bare binaries are back over the links"
head -c 2 "$APP/Contents/MacOS/ply" | grep -q '#!' && ok "the script app is back in place" || die "app not back"
[[ "$("$APPS/.Plyterm.app.prev/Contents/MacOS/ply" --version)" == "ply 9.9.9" ]] && ok "the refused app is aside" || die "prev"
unset KLUG_PLY_RESTART

# ---------------------------------------------------------------------------
step "5. PLY_NO_APP=1"
scratch noapp
run || die "first install"
export PLY_NO_APP=1
run --upgrade || die "--upgrade with PLY_NO_APP=1 failed"
for b in ply plyd ply-ai; do
    [[ -f "$BIN_DIR/$b" && ! -L "$BIN_DIR/$b" ]] || die "$BIN_DIR/$b is not a file"
done
ok "bare binaries over the links"
[[ ! -e "$APP" ]] && real_app "$APPS/.Plyterm.app.prev" && ok "the app is aside (one plyd only)" || die "app not aside"
unset PLY_NO_APP

# ---------------------------------------------------------------------------
step "6. a scratch install never uses /Applications"
scratch sysapps
export APP_DIR=/Applications
if run --upgrade; then die "a scratch install used /Applications"; fi
said "never installs into /Applications" && ok "refused, nothing installed" || die "no refusal"
[[ ! -e "$BIN_DIR/ply" ]] && ok "nothing in the bin dir" || die "installed anyway"
unset APP_DIR

echo
echo "test-app: $pass checks passed"
