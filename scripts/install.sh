#!/usr/bin/env bash
# Ermine install script.
#
# Installs the Ermine browser for the current user, no sudo:
#
#   macOS   /Applications/Ermine.app  (the app bundle with the Chromium framework and
#           helpers inside) plus an `ermine` launcher in ~/.local/bin
#   Linux   ~/.local/lib/ermine/      (the binary, libcef.so and Chromium resources) plus an
#           `ermine` symlink in ~/.local/bin and a desktop entry
#
# Two install modes:
#
#   default   Full install: build (or reuse) the release bundle, install it, create
#             ~/.ermine/ and print the next steps. Safe to re-run.
#
#   --upgrade Bundle only: install the bundle and stop. ~/.ermine/ is not touched.
#
# A running Ermine is swapped, in both modes: when the Ermine installed here runs on this
# ERMINE_DIR, the script asks it over RPC (its bundled ermine-cli) to save every window to
# the session `_upgrade` and quit, waits for it to exit (15 s at most), installs the new
# bundle and starts it detached from this terminal with `:session-load _upgrade`: the
# same windows, where they were, with their tabs, panes, layouts and current tabs. Private
# windows are never saved, so they close. If the running Ermine does not answer or does
# not exit in time, nothing is replaced (it is never killed) and the script stops as
# before, with ERMINE_FORCE=1 as the way past it.
#
# Sources for the bundle (checked in order):
#
#   1. $ERMINE_BUNDLE            directory holding Ermine.app (macOS) or ermine/ (Linux);
#                                release tarballs set this to "."
#   2. bundle/                   output of `cargo xtask bundle --release`
#   3. cargo xtask bundle --release   fresh build (skipped if SKIP_BUILD=1)
#
# Overrides:
#   PREFIX=/usr/local            ./scripts/install.sh   # launcher in /usr/local/bin
#   ERMINE_APP_DIR=~/Applications ./scripts/install.sh  # macOS: where Ermine.app goes
#   ERMINE_DIR=~/somewhere       ./scripts/install.sh   # config/profile dir (default ~/.ermine)
#   ERMINE_SKIP_CODESIGN=1       ./scripts/install.sh   # macOS: leave the bundle unsigned
#   ERMINE_CODESIGN_CERT=name    ./scripts/install.sh   # macOS: sign with this identity
#   ERMINE_CODESIGN_KEYCHAIN=f   ./scripts/install.sh   # macOS, tests: keep the identity in this
#                                                       # keychain file, not the login keychain
#   ERMINE_FORCE=1               ./scripts/install.sh   # replace the bundle while Ermine runs
#   ERMINE_NO_RESTART=1          ./scripts/install.sh   # no swap: stop if Ermine runs (as before 1.4)
#   SKIP_BUILD=1                 ./scripts/install.sh   # reuse bundle/ as it is
#
# macOS signs the bundle with a stable self-signed identity (`ermine-codesign`, created in
# your login keychain on first run; one password prompt) so that macOS privacy grants such as
# Downloads, camera and microphone, and the Keychain item holding the store's key (2.0), keep
# trusting Ermine across upgrades. Unsigned builds get a fresh identity on every install and
# are asked again each time. The identity's private key is usable by codesign only (imported
# with `-T /usr/bin/codesign`; codesign asks once, "Always Allow"): a program that could sign
# with it could read the store key without a prompt.
#
# Inside a release tarball:
#   tar xzf ermine-0.1.0-aarch64-apple-darwin.tar.gz
#   cd ermine-0.1.0-aarch64-apple-darwin
#   ERMINE_BUNDLE=. ./scripts/install.sh            # full install for a new user
#   ERMINE_BUNDLE=. ./scripts/install.sh --upgrade  # bundle-only for an existing user

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

OS="$(uname -s)"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
LIB_DIR="$PREFIX/lib"
ERMINE_DIR="${ERMINE_DIR:-$HOME/.ermine}"
# ermine-cli and the relaunched Ermine find the socket and profile from it.
export ERMINE_DIR

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

case "$OS" in
    Darwin|Linux) ;;
    *) warn "unsupported platform: $OS (macOS and Linux only)"; exit 1 ;;
esac

# 1. Locate or build the bundle. Priority: ERMINE_BUNDLE -> existing bundle/ -> fresh build.
#    On macOS the bundle is the directory holding Ermine.app; on Linux it is the directory
#    holding the `ermine` executable next to libcef.so (a tarball puts that in ermine/).
SRC=""
locate_bundle() {
    local dir="$1"
    if [[ "$OS" == "Darwin" ]]; then
        [[ -d "$dir/Ermine.app" ]] && SRC="$dir"
    else
        if [[ -d "$dir/ermine" && -x "$dir/ermine/ermine" ]]; then
            SRC="$dir/ermine"
        elif [[ -x "$dir/ermine" && -f "$dir/libcef.so" ]]; then
            SRC="$dir"
        fi
    fi
}
if [[ -n "${ERMINE_BUNDLE:-}" ]]; then
    locate_bundle "$(cd "$ERMINE_BUNDLE" && pwd)"
    if [[ -z "$SRC" ]]; then
        warn "ERMINE_BUNDLE=$ERMINE_BUNDLE holds no Ermine.app (macOS) / ermine + libcef.so (Linux)"
        exit 1
    fi
    info "using bundle from ERMINE_BUNDLE=$ERMINE_BUNDLE"
else
    if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
        if ! command -v cargo >/dev/null 2>&1; then
            warn "cargo not found on PATH; install Rust via https://rustup.rs, or point"
            warn "ERMINE_BUNDLE at an extracted release tarball"
            exit 1
        fi
        info "building the release bundle (cargo xtask bundle --release; the first build"
        info "downloads CEF, ~200 MB, and compiles its C++ wrapper)…"
        cargo xtask bundle --release
    fi
    locate_bundle "$REPO_ROOT/bundle"
    if [[ -z "$SRC" ]]; then
        warn "no bundle under $REPO_ROOT/bundle; run \`cargo xtask bundle --release\`"
        exit 1
    fi
fi

# 2. Refuse to replace the bundle under a running Ermine: Chromium spawns helper processes
#    from the bundle on demand (new tabs, GPU restarts) and would launch mismatched ones.
#    Only an Ermine started from the copy being replaced counts; a build running from a
#    source tree or another prefix does not use these files.
refuse_if_running() {
    local exe="$1"
    if pgrep -f "^${exe}( |\$)" >/dev/null 2>&1 && [[ "${ERMINE_FORCE:-0}" != "1" ]]; then
        warn "Ermine is running from $exe. Quit it (:quit) and re-run, or set ERMINE_FORCE=1"
        warn "to replace it anyway (the running instance keeps working until it opens a new process)."
        exit 1
    fi
}

# 2b. ...unless it can be swapped (see the header): save, quit, replace, relaunch, restore.
#     `swap_out` runs before the bundle is replaced and sets SWAPPED=1 when the running
#     Ermine saved its windows and exited; `swap_in` starts the new one afterwards.
SWAPPED=0
SWAP_CLI=""
SWAP_FROM=""
SWAP_WINDOWS=0
SWAP_TABS=0
SWAP_PRIVATE=0

# Run "$@" (an executable, not a function) for at most $1 seconds. Only the command
# itself is stopped on a timeout: it is ermine-cli, never the browser.
with_timeout() {
    local secs="$1"; shift
    "$@" &
    local pid=$! ticks=0
    while kill -0 "$pid" 2>/dev/null; do
        if (( ticks >= secs * 10 )); then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
            return 124
        fi
        sleep 0.1
        ticks=$((ticks + 1))
    done
    wait "$pid"
}

# Ask the running Ermine through ermine-cli (ERMINE_DIR picks the socket).
ask_ermine() { with_timeout "${ASK_SECS:-10}" "$SWAP_CLI" "$@"; }

# Whether process $1 runs the executable $2.
pid_runs() {
    local pid="$1" exe="$2"
    [[ "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null || return 1
    if [[ -e "/proc/$pid/exe" ]]; then
        [[ "/proc/$pid/exe" -ef "$exe" ]]
        return
    fi
    local args
    args="$(ps -o args= -p "$pid" 2>/dev/null)" || return 1
    [[ "$args" == "$exe" || "$args" == "$exe "* ]]
}

# Main processes of executable $1 (Linux helpers are the same file with --type=).
main_pids() {
    local exe="$1" pid
    for pid in $(pgrep -f "^${exe}( |\$)" 2>/dev/null); do
        [[ "$(ps -o args= -p "$pid" 2>/dev/null)" == *" --type="* ]] || echo "$pid"
    done
}

# The browser process that holds ERMINE_DIR's Chromium profile: its SingletonLock is a
# symlink to "host-pid".
profile_pid() {
    local lock target
    for lock in "$ERMINE_DIR/cache/cef/default/SingletonLock" "$ERMINE_DIR/cache/cef/SingletonLock"; do
        if target="$(readlink "$lock" 2>/dev/null)"; then
            echo "${target##*-}"
            return
        fi
    done
}

# Windows, tabs and private windows from `window.list` (compact JSON, one flat object per
# window), into SWAP_WINDOWS/SWAP_TABS/SWAP_PRIVATE.
count_windows() {
    local json="$1" w tabs
    SWAP_WINDOWS=0 SWAP_TABS=0 SWAP_PRIVATE=0
    while IFS= read -r w; do
        [[ -n "$w" ]] || continue
        if [[ "$w" == *'"private":true'* ]]; then
            SWAP_PRIVATE=$((SWAP_PRIVATE + 1))
            continue
        fi
        tabs="$(printf '%s' "$w" | sed -n 's/.*"tabs":\([0-9]*\).*/\1/p')"
        SWAP_WINDOWS=$((SWAP_WINDOWS + 1))
        SWAP_TABS=$((SWAP_TABS + ${tabs:-0}))
    done < <(printf '%s' "$json" | grep -o '{[^{}]*}')
}

plural() { if [[ "$1" == 1 ]]; then echo "$1 $2"; else echo "$1 ${2}s"; fi; }

# $1 the installed executable, then candidate ermine-cli paths (the installed copy's, the
# new bundle's: RPC protocol 1 since 1.0, so either can talk to either).
swap_out() {
    local exe="$1"; shift
    if [[ "${ERMINE_NO_RESTART:-0}" == "1" ]]; then
        refuse_if_running "$exe"
        return
    fi
    local pid mains
    mains="$(main_pids "$exe")"
    pid="$(profile_pid)"
    if ! pid_runs "$pid" "$exe"; then
        # The profile is not held by this copy: Ermine runs from elsewhere (a source tree,
        # another prefix) or on another ERMINE_DIR. As before: refuse only for this copy.
        pid=""
        [[ "$(printf '%s\n' "$mains" | grep -c .)" == 1 ]] && pid="$mains"
        if [[ -z "$pid" ]]; then
            refuse_if_running "$exe"
            return
        fi
    fi
    if [[ "$(printf '%s\n' "$mains" | grep -c .)" -gt 1 ]]; then
        warn "several Ermines run from $exe (other ERMINE_DIRs): not restarting them."
        refuse_if_running "$exe"
        return
    fi
    local c
    for c in "$@"; do
        if [[ -x "$c" ]]; then SWAP_CLI="$c"; break; fi
    done
    local sock version list
    if [[ -z "$SWAP_CLI" ]] \
        || ! sock="$("$SWAP_CLI" socket 2>/dev/null)" \
        || ! version="$(ASK_SECS=5 ask_ermine --json call version 2>/dev/null)"; then
        warn "Ermine (pid $pid) is running but does not answer on its RPC socket; it is left alone."
        refuse_if_running "$exe"
        return
    fi
    SWAP_FROM="$(printf '%s' "$version" | sed -n 's/.*"ermine":"\([^"]*\)".*/\1/p')"
    list="$(ask_ermine --json call window.list 2>/dev/null || true)"
    count_windows "$list"
    info "Ermine ${SWAP_FROM:-?} is running (pid $pid, socket $sock): saving its windows to restart it after the upgrade"
    if [[ "$SWAP_PRIVATE" -gt 0 ]]; then
        warn "$(plural "$SWAP_PRIVATE" "private window") will close: private windows are never saved."
    fi
    # Before 2.0 the session is a file; since 2.0 it is in the encrypted store, and the
    # command's own answer (an error exits non-zero) is what tells.
    if ! ask_ermine ':session-save --force --quiet _upgrade' >/dev/null \
        || [[ ! -f "$ERMINE_DIR/sessions/_upgrade.toml" && ! -f "$ERMINE_DIR/store.db" ]]; then
        warn "Ermine could not save its windows (session _upgrade); it is left running."
        refuse_if_running "$exe"
        return
    fi
    # `quit` closes the socket at once, so its answer may never come; the pid tells.
    ASK_SECS=5 ask_ermine call quit >/dev/null 2>&1 || true
    local ticks=0
    while kill -0 "$pid" 2>/dev/null; do
        if (( ticks >= 150 )); then
            warn "Ermine (pid $pid) did not exit within 15 s; nothing was replaced and it was not killed."
            warn "Its windows are saved: once it is gone, re-run this script, or restore them with"
            warn "    ermine ':session-load --force --delete _upgrade'"
            exit 1
        fi
        sleep 0.1
        ticks=$((ticks + 1))
    done
    # Chromium's helpers go with the browser; give them a moment before their files do.
    ticks=0
    while pgrep -f "^${exe%/*}/" >/dev/null 2>&1 && (( ticks < 50 )); do
        sleep 0.1
        ticks=$((ticks + 1))
    done
    SWAPPED=1
    ok "Ermine ${SWAP_FROM:-?} saved $(plural "$SWAP_WINDOWS" window), $(plural "$SWAP_TABS" tab) and quit"
}

# Start the new Ermine ($1) detached from this terminal, as `:restart` does: by path (Launch
# Services might pick another copy), its own process group, no inherited bundle id, the
# log in ERMINE_DIR. It loads `_upgrade` instead of the start page and deletes it. $2 is
# its ermine-cli, to wait for it and report.
swap_in() {
    [[ "$SWAPPED" == 1 ]] || return 0
    local exe="$1" cli="$2" log="$ERMINE_DIR/ermine.log"
    (
        set -m
        # Appended to (Ermine keeps its last hour), and created 0600 if it is new.
        umask 077
        env -u __CFBundleIdentifier ERMINE_NEW_INSTANCE=1 ERMINE_FOREGROUND=1 \
            "$exe" ':session-load --force --temp --delete _upgrade' \
            </dev/null >>"$log" 2>&1 &
    ) 2>/dev/null
    SWAP_CLI="$cli"
    local ticks=0
    until ASK_SECS=2 ask_ermine --json call version >/dev/null 2>&1; do
        if (( ticks >= 30 )); then
            warn "the new Ermine did not answer within 30 s (log: $log). Your windows are saved:"
            warn "    ermine ':session-load --force --delete _upgrade'"
            return 0
        fi
        sleep 1
        ticks=$((ticks + 1))
    done
    # The session is loaded (and deleted) once the first tab exists; further windows open
    # right after. A 1.x session file is moved into the store at start, so the tab count
    # tells, not the file.
    local before_w="$SWAP_WINDOWS" before_t="$SWAP_TABS" to
    ticks=0
    while (( ticks < 100 )); do
        count_windows "$(ask_ermine --json call window.list 2>/dev/null || true)"
        (( SWAP_TABS >= before_t )) && break
        sleep 0.1
        ticks=$((ticks + 1))
    done
    sleep 1
    count_windows "$(ask_ermine --json call window.list 2>/dev/null || true)"
    to="$("$exe" --version 2>/dev/null | sed 's/^ermine //')"
    ok "restarted Ermine ${SWAP_FROM:-?} → ${to:-?} with $(plural "$SWAP_WINDOWS" window), $(plural "$SWAP_TABS" tab)"
    if [[ "$SWAP_WINDOWS" != "$before_w" || "$SWAP_TABS" != "$before_t" ]]; then
        warn "before the upgrade it had $(plural "$before_w" window), $(plural "$before_t" tab) (log: $log)"
    fi
}

# 3. Install the bundle.
mkdir -p "$BIN_DIR"
if [[ "$OS" == "Darwin" ]]; then
    APP_DIR="${ERMINE_APP_DIR:-/Applications}"
    if [[ ! -w "$APP_DIR" ]]; then
        info "$APP_DIR is not writable; installing to ~/Applications instead"
        APP_DIR="$HOME/Applications"
    fi
    mkdir -p "$APP_DIR"
    APP="$APP_DIR/Ermine.app"
    swap_out "$APP/Contents/MacOS/ermine" "$APP/Contents/MacOS/ermine-cli" \
        "$SRC/Ermine.app/Contents/MacOS/ermine-cli"
    rm -rf "$APP"
    # ditto keeps the framework's symlinks and resource layout intact; cp -R is fine too
    # but ditto is what Apple's own tooling uses for bundles.
    ditto "$SRC/Ermine.app" "$APP"
    ok "installed $APP ($(du -sh "$APP" | cut -f1))"
    # Register this copy with Launch Services so `open -a Ermine` and Spotlight resolve to it
    # rather than to a bundle/Ermine.app left in a source tree (same bundle id).
    LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister
    [[ -x "$LSREGISTER" ]] && "$LSREGISTER" -f "$APP" >/dev/null 2>&1 || true

    # The launcher execs the bundled executable so `ermine URL` from a terminal and the Dock
    # icon run the same code; ~/.local/bin stays the canonical PATH entry.
    cat > "$BIN_DIR/ermine" <<LAUNCHER
#!/bin/sh
exec "$APP/Contents/MacOS/ermine" "\$@"
LAUNCHER
    chmod 755 "$BIN_DIR/ermine"
    ok "installed launcher $BIN_DIR/ermine"
    cat > "$BIN_DIR/ermine-cli" <<LAUNCHER
#!/bin/sh
exec "$APP/Contents/MacOS/ermine-cli" "\$@"
LAUNCHER
    chmod 755 "$BIN_DIR/ermine-cli"
    ok "installed launcher $BIN_DIR/ermine-cli"
else
    mkdir -p "$LIB_DIR"
    DEST="$LIB_DIR/ermine"
    swap_out "$DEST/ermine" "$DEST/ermine-cli" "$SRC/ermine-cli"
    rm -rf "$DEST"
    cp -a "$SRC" "$DEST"
    ok "installed $DEST ($(du -sh "$DEST" | cut -f1))"
    # The binary carries an $ORIGIN rpath and the loader resolves it through the symlink, so
    # libcef.so and the resources are found next to the real file.
    ln -sfn "$DEST/ermine" "$BIN_DIR/ermine"
    ok "linked $BIN_DIR/ermine -> $DEST/ermine"
    if [[ -x "$DEST/ermine-cli" ]]; then
        ln -sfn "$DEST/ermine-cli" "$BIN_DIR/ermine-cli"
        ok "linked $BIN_DIR/ermine-cli -> $DEST/ermine-cli"
    fi

    DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    mkdir -p "$DESKTOP_DIR"
    cat > "$DESKTOP_DIR/ermine.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Ermine
Comment=Keyboard-driven web browser
Exec=$BIN_DIR/ermine %u
Icon=$DEST/ermine.png
Terminal=false
Categories=Network;WebBrowser;
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
StartupWMClass=ermine
DESKTOP
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
    ok "installed desktop entry $DESKTOP_DIR/ermine.desktop"
fi

# 4. macOS: sign the bundle with a stable self-signed identity so privacy (TCC) grants and
#    the store key's Keychain ACL survive upgrades. The cert is created once in the login
#    keychain (ERMINE_CODESIGN_KEYCHAIN: a test keychain file instead).
codesign_keychain() {
    printf '%s' "${ERMINE_CODESIGN_KEYCHAIN:-$HOME/Library/Keychains/login.keychain-db}"
}

# Whether identity $1 is in the signing keychain: valid (trusted) in the login keychain; in a
# test keychain present at all, since its trust step is skipped (see create_codesign_cert).
has_codesign_identity() {
    local cert="$1" kc
    kc="$(codesign_keychain)"
    if [[ -n "${ERMINE_CODESIGN_KEYCHAIN:-}" ]]; then
        security find-identity -p codesigning "$kc" 2>/dev/null | grep -q "\"$cert\""
    else
        security find-identity -p codesigning -v "$kc" 2>/dev/null | grep -q "\"$cert\""
    fi
}

create_codesign_cert() {
    local cert="$1"
    info "creating '$cert' self-signed code-signing certificate (one-time)…"
    info "macOS may ask for your password to mark it as trusted."
    local ossl="openssl"
    [[ -x /usr/bin/openssl ]] && ossl="/usr/bin/openssl"
    local tmpdir
    tmpdir="$(mktemp -d)"
    cat > "$tmpdir/openssl.cnf" <<CNF
[req]
distinguished_name = req_dn
prompt = no
x509_extensions = v3_codesign

[req_dn]
CN = $cert

[v3_codesign]
basicConstraints = CA:FALSE
keyUsage = digitalSignature
extendedKeyUsage = codeSigning
subjectKeyIdentifier = hash
CNF
    if ! "$ossl" req -x509 -newkey rsa:2048 -nodes -days 3650 \
            -keyout "$tmpdir/key.pem" -out "$tmpdir/cert.pem" \
            -config "$tmpdir/openssl.cnf" >/dev/null 2>&1; then
        warn "openssl req failed; certificate not created"; rm -rf "$tmpdir"; return 1
    fi
    # An empty PKCS#12 password trips `security import` ("MAC verification failed"); the
    # bundle is deleted right after import, so this password never leaves the function.
    local p12_pass="ermine-codesign-installer"
    if ! "$ossl" pkcs12 -export -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" -password "pass:$p12_pass" -name "$cert" >/dev/null 2>&1; then
        warn "openssl pkcs12 failed; certificate not created"; rm -rf "$tmpdir"; return 1
    fi
    local kc
    kc="$(codesign_keychain)"
    # The private key trusts codesign only: never -A (every app) and never
    # -T /usr/bin/security (which can export it), since the store key's Keychain item
    # trusts whatever this identity signs.
    if ! security import "$tmpdir/bundle.p12" -k "$kc" -P "$p12_pass" \
            -T /usr/bin/codesign >/dev/null 2>&1; then
        warn "security import failed; certificate not created"; rm -rf "$tmpdir"; return 1
    fi
    # Trust is a user setting outside any keychain file (and asks for the password): a
    # test keychain skips it, so a test never changes the user's trust settings.
    if [[ -z "${ERMINE_CODESIGN_KEYCHAIN:-}" ]]; then
        security add-trusted-cert -r trustRoot -p codeSign -k "$kc" "$tmpdir/cert.pem" \
            >/dev/null 2>&1 || warn "trust setup did not complete (re-run install.sh to retry)"
    fi
    rm -rf "$tmpdir"
    if has_codesign_identity "$cert"; then
        ok "created '$cert' in $kc"
    else
        warn "certificate imported but not usable for code signing"; return 1
    fi
}

sign_bundle() {
    [[ "$OS" == "Darwin" ]] || return 0
    if [[ "${ERMINE_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "ERMINE_SKIP_CODESIGN=1: leaving the bundle unsigned"
        return 0
    fi
    local cert="${ERMINE_CODESIGN_CERT:-ermine-codesign}" kc
    kc="$(codesign_keychain)"
    if ! has_codesign_identity "$cert"; then
        if [[ "$cert" == "ermine-codesign" ]]; then
            create_codesign_cert "$cert" || return 0
        else
            warn "no '$cert' code-signing identity in $kc; the bundle is installed unsigned"
            return 0
        fi
    fi
    info "signing $APP with '$cert'…"
    # --deep signs the Chromium framework, its libraries and the five helper apps too.
    if codesign --force --deep --keychain "$kc" --sign "$cert" "$APP" 2>/dev/null; then
        ok "signed with '$cert' (privacy grants persist across upgrades)"
    else
        warn "codesign failed; the bundle is installed unsigned"
    fi
}
sign_bundle

# 4b. macOS: every new build is a new program to the Keychain item that holds the store's key
#     (no team ID, so macOS partitions the item by cdhash, signed or not): its first read
#     asks once. Read it now, in the foreground, so that prompt comes here ("Always Allow")
#     and not at Ermine's start or in a headless `ermine store` call. A fresh install has no
#     store yet; its first start makes the key, which needs no prompt.
unlock_store() {
    [[ "$OS" == "Darwin" && -s "$ERMINE_DIR/store.db" ]] || return 0
    info "reading the store key once with the new build (macOS may ask: choose Always Allow)…"
    if ! ERMINE_DIR="$ERMINE_DIR" "$APP/Contents/MacOS/ermine" store unlock; then
        warn "the store key was not read; Ermine will ask at its next start, or run: ermine store unlock"
    fi
}
unlock_store

# 5. Smoke test and PATH checks.
if version_out="$("$BIN_DIR/ermine" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed: \`$BIN_DIR/ermine --version\` did not run cleanly"
fi
if resolved="$(command -v ermine 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/ermine" ]]; then
    warn "\`ermine\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/ermine"
fi
case ":${PATH}:" in
    *":$BIN_DIR:"*) ;;
    *)
        warn "$BIN_DIR is not on your PATH. Add it:"
        echo "    export PATH=\"$BIN_DIR:\$PATH\""
        ;;
esac

# 5b. The Ermine that swap_out stopped comes back, new version, same windows.
if [[ "$OS" == "Darwin" ]]; then
    swap_in "$APP/Contents/MacOS/ermine" "$APP/Contents/MacOS/ermine-cli"
else
    swap_in "$DEST/ermine" "$DEST/ermine-cli"
fi

if [[ "$MODE" == "upgrade" ]]; then
    ok "upgrade done"
    exit 0
fi

# 6. Full install: the home directory. Config, the Chromium profile (cache/), sessions and
#    logs all live here; nothing is seeded until config.toml lands. It is yours alone
#    (0700; Ermine makes everything in it 0600/0700 at every start).
mkdir -p "$ERMINE_DIR"
chmod 700 "$ERMINE_DIR"
ok "home directory $ERMINE_DIR (0700)"

echo
bold "Ermine is installed."
echo
cat <<EOT
  Launch:      ermine [URL]$( [[ "$OS" == "Darwin" ]] && printf '   (or: open -a Ermine)' )
  Home dir:    $ERMINE_DIR   (ERMINE_DIR=... to relocate)
  Keys:        qutebrowser's: o / : open the command line, j k scroll, yy yank,
               / search, i insert mode, Esc back to normal, :quit
  Upgrade:     ERMINE_BUNDLE=. ./scripts/install.sh --upgrade   (from a release tarball;
               a running Ermine restarts on the new version with its windows)
  Extras:      :jump (<Space>o), :prs (<Space>p), :term (<Space>T) are built in;
               extras.enabled = false in config.toml turns them off
  Plugins:     :tab-search, :pass, :reader and more ship in the bundle, off; their
               startup lines are in config.toml (or config.example.toml)
EOT
