#!/usr/bin/env bash
# earwig install script (what `klug install` / `klug update` run).
#
# Installs ~/.local/bin/earwig (BIN_DIR), one file: the interposer library
# and the Python agent are inside it and written to earwig's folder when a
# program is started under it. No sudo, no daemon, no LaunchAgent, no
# Keychain item, no macOS privacy grant, and no shell file is edited.
# macOS and Linux (x86_64/aarch64; the build needs libpcap's headers:
# `pacman -S libpcap`, `apt install libpcap-dev`). On Linux nothing is
# signed and there is no interposer.
#
#   default, --upgrade  (the same: earwig runs no daemon)
#     1. build (cargo build --locked --release -p earwig; it needs the
#        system clang for the interposer), or take EARWIG_BIN;
#     2. stage it as <bin dir>/earwig.new and sign it (below); the
#        interposer library was signed with the same identity when it was
#        built (EARWIG_SIGN_IDENTITY, crates/earwig-core/build.rs);
#     3. check the staged build: `--version` names this version and
#        `shell-init zsh` prints its shell code;
#     4. swap: earwig -> earwig.prev, earwig.new -> earwig. A running
#        earwig (the window, or the shared proxy) keeps the file it started
#        from; it runs the new build once you start it again;
#     5. say where things stand: the shell integration block, if you
#        installed one, and whether it and the code file it loads are this
#        earwig's (`earwig install --shell-only` refreshes them; the
#        installer never edits them; under klug, KLUG=1, nothing is said:
#        klug's step right after this script refreshes them and says so), and
#        packet capture (the one step that needs an administrator: klug
#        setup/update run it after this script at a terminal, `./klug
#        admin earwig` by hand; never run from here).
#     A failure before the swap leaves everything as it was; a failure
#     after it puts the previous binary back.
#   --uninstall  removes ~/.local/bin/earwig (and earwig.prev); asks a
#     running shared proxy to stop (`earwig proxy off`) so every shell gets
#     its own variables back; removes the shell integration block
#     (`earwig uninstall --shell-only`). earwig's folder
#     (~/.klugutils/data/earwig, its CA included) is kept: remove it by hand
#     for a clean slate. Packet capture (under /Library on macOS, the
#     capture helper in /usr/local/lib/earwig on Linux) is not touched (it
#     needs sudo): `./klug admin earwig --undo` first.
#
# Earwig 0.1.0's folder (~/Library/Application Support/earwig) is moved
# into ~/.klugutils/data/earwig by earwig itself, once, on its first start
# (the CA kept); the installer does not touch it.
#
# Knobs:
#   PREFIX=dir / BIN_DIR=dir   where earwig goes (default ~/.local/bin)
#   EARWIG_BIN=path            install this binary instead of building
#   SKIP_BUILD=1               reuse target/release/earwig
#   SIGN_IDENTITY=name         sign with this identity (`klug` passes
#                              klugutils-codesign); `-` is ad hoc. Unset:
#                              klugutils-codesign when that identity
#                              exists, else ad hoc. Earwig keeps no
#                              Keychain item, so it never makes a
#                              certificate of its own.
#   EARWIG_SKIP_CODESIGN=1     sign nothing (the linker's ad-hoc signature)
#   KLUG_HOME=dir              the klugutils root (default ~/.klugutils)
#   KLUG_SCRATCH=1             an install into a scratch HOME (klugutils'
#                              tests): refused when HOME is the real home;
#                              ad-hoc signing; no identity looked up
# For the installer's own tests (never for an install):
#   EARWIG_INSTALL_FAIL_AT=stage|check|swap

set -euo pipefail

MODE="install"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="install" ;;
        --uninstall) MODE="uninstall" ;;
        -h|--help)
            sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf 'earwig install: unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

[[ -n "${HOME:-}" ]] || { warn "HOME is not set"; exit 1; }
OS="$(uname -s)"
if [[ "$OS" != "Darwin" && "$OS" != "Linux" ]]; then
    warn "earwig is for macOS and Linux (klug.toml platforms); nothing done on $OS"
    exit 1
fi
SCRATCH="${KLUG_SCRATCH:-0}"

# This uid's home from the password database, never $HOME.
passwd_home() {
    if [[ "$OS" == "Darwin" ]]; then
        dscl . -read "/Users/$(id -un)" NFSHomeDirectory 2>/dev/null | sed -n 's/^NFSHomeDirectory: //p'
    else
        getent passwd "$(id -un)" 2>/dev/null | cut -d: -f6
    fi
}
if [[ "$SCRATCH" == "1" ]]; then
    REAL_HOME_P="$(cd "$(passwd_home)" 2>/dev/null && pwd -P || true)"
    HOME_P="$(cd "$HOME" 2>/dev/null && pwd -P || true)"
    if [[ -z "$REAL_HOME_P" || -z "$HOME_P" || "$HOME_P" == "$REAL_HOME_P" ]]; then
        warn "KLUG_SCRATCH=1 needs a scratch HOME, and HOME=$HOME is your real home (or it could not be told): nothing done"
        exit 1
    fi
    if [[ "$OS" == "Darwin" ]]; then
        info "KLUG_SCRATCH=1: scratch install into HOME=$HOME (ad-hoc signing)"
    else
        info "KLUG_SCRATCH=1: scratch install into HOME=$HOME"
    fi
fi

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="${BIN_DIR:-$PREFIX/bin}"
BIN="$BIN_DIR/earwig"
NEW_BIN="$BIN_DIR/earwig.new"
PREV_BIN="$BIN_DIR/earwig.prev"
KLUG_ROOT="${KLUG_HOME:-${HOME%/}/.klugutils}"
DATA_DIR="${KLUG_ROOT%/}/data/earwig"
WANT_VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

# --- uninstall -------------------------------------------------------------
if [[ "$MODE" == "uninstall" ]]; then
    if [[ -x "$BIN" ]]; then
        # The shared proxy: a stop request file it reads (no signal).
        "$BIN" proxy off </dev/null >/dev/null 2>&1 || true
        if "$BIN" uninstall --shell-only </dev/null 2>&1 | sed 's/^/    /'; then
            ok "the shell integration block is gone (if there was one)"
        else
            warn "the shell integration block could not be removed: \`$BIN uninstall --shell-only\` says why"
        fi
    fi
    rm -f "$BIN" "$PREV_BIN" "$NEW_BIN"
    ok "removed $BIN"
    if [[ -e "/Library/LaunchDaemons/local.earwig.ChmodBPF.plist" || -e "/Library/Application Support/earwig" ]]; then
        warn "packet capture is still set up under /Library (it needs sudo to remove):"
        warn "    ./klug admin earwig --undo   (before uninstalling), or: earwig uninstall"
    fi
    if [[ -e "/usr/local/lib/earwig" ]]; then
        warn "packet capture's helper is still in /usr/local/lib/earwig (it needs sudo to remove):"
        warn "    ./klug admin earwig --undo   (before uninstalling), or: sudo rm -r /usr/local/lib/earwig"
    fi
    echo "earwig's folder is kept: $DATA_DIR (its CA included); remove it for a clean slate."
    exit 0
fi

# --- state, for the way back ----------------------------------------------
ACTIVE=0          # something changed: a failure rolls back
STAGED=0
HAD_BIN=0
SWAPPED=0

fail() {
    warn "install failed: $*"
    exit 1
}
fail_at() {
    if [[ "${EARWIG_INSTALL_FAIL_AT:-}" == "$1" ]]; then
        fail "EARWIG_INSTALL_FAIL_AT=$1 (failing on purpose)"
    fi
}
rollback() {
    set +e
    warn "rolling back: earwig goes back to how it was"
    if [[ "$SWAPPED" == "1" ]]; then
        rm -f "$BIN"
        if [[ "$HAD_BIN" == "1" ]]; then
            mv -f "$PREV_BIN" "$BIN" && info "the previous $BIN is back"
        fi
    elif [[ "$STAGED" == "1" ]]; then
        rm -f "$NEW_BIN"
    fi
}
on_exit() {
    local rc=$?
    if [[ "$ACTIVE" == "1" && "$rc" != "0" ]]; then
        ACTIVE=0
        rollback
        warn "earwig is as it was before this install"
    fi
    exit "$rc"
}
trap on_exit EXIT

# --- signing: the identity -------------------------------------------------
# Earwig keeps no Keychain item, so a stable identity only keeps its
# signature the same as the other products'; ad hoc is fine. Never a new
# certificate; never the real identity in a scratch run.
IDENTITY=""
if [[ "$OS" != "Darwin" ]]; then
    :   # Linux: nothing is signed.
elif [[ "${EARWIG_SKIP_CODESIGN:-0}" == "1" ]]; then
    info "EARWIG_SKIP_CODESIGN=1: not signing"
elif [[ "$SCRATCH" == "1" ]]; then
    IDENTITY="-"
elif [[ -n "${SIGN_IDENTITY:-}" ]]; then
    IDENTITY="$SIGN_IDENTITY"
elif security find-identity -p codesigning -v 2>/dev/null | grep -q '"klugutils-codesign"'; then
    IDENTITY="klugutils-codesign"
else
    IDENTITY="-"
fi

# --- 1. the binary ---------------------------------------------------------
SOURCE_BIN=""
if [[ -n "${EARWIG_BIN:-}" ]]; then
    [[ -x "$EARWIG_BIN" ]] || fail "EARWIG_BIN=$EARWIG_BIN is not an executable"
    SOURCE_BIN="$EARWIG_BIN"
    if [[ "$OS" == "Darwin" ]]; then
        info "using the binary at $SOURCE_BIN (its interposer is signed as it was built)"
    else
        info "using the binary at $SOURCE_BIN"
    fi
elif [[ "${SKIP_BUILD:-0}" == "1" && -x target/release/earwig ]]; then
    SOURCE_BIN="target/release/earwig"
    info "SKIP_BUILD=1: reusing $SOURCE_BIN"
else
    command -v cargo >/dev/null 2>&1 || fail "cargo not found (or pass EARWIG_BIN=<path>)"
    if [[ "$OS" == "Darwin" ]]; then
        command -v clang >/dev/null 2>&1 || command -v "${EARWIG_CLANG:-clang}" >/dev/null 2>&1 \
            || warn "no clang: this build has no interposer (requests of programs started under earwig need capture, the tap or the proxy). xcode-select --install adds it."
    elif ! { ldconfig -p 2>/dev/null | grep -q 'libpcap\.so'; } && ! ls /usr/lib/libpcap.so /usr/lib/*/libpcap.so /usr/lib64/libpcap.so >/dev/null 2>&1; then
        warn "libpcap not found: the build needs it (Arch: sudo pacman -S libpcap; Debian/Ubuntu: sudo apt install libpcap-dev)"
    fi
    info "building earwig (release; a few minutes the first time)…"
    EARWIG_SIGN_IDENTITY="$IDENTITY" cargo build --locked --release -p earwig
    SOURCE_BIN="target/release/earwig"
fi

mkdir -p "$BIN_DIR"
install -m 755 "$SOURCE_BIN" "$NEW_BIN"
STAGED=1
ACTIVE=1
if [[ -n "$IDENTITY" ]]; then
    if [[ "$IDENTITY" == "-" ]]; then
        codesign --force --sign - "$NEW_BIN" 2>/dev/null || fail "ad-hoc codesign of $NEW_BIN failed"
        ok "signed earwig ad hoc"
    elif codesign --force --sign "$IDENTITY" "$NEW_BIN" 2>/dev/null; then
        ok "signed earwig with '$IDENTITY'"
    else
        warn "codesign with '$IDENTITY' failed: signing ad hoc instead (earwig keeps no Keychain item, so nothing asks)"
        codesign --force --sign - "$NEW_BIN" 2>/dev/null || fail "ad-hoc codesign of $NEW_BIN failed"
    fi
fi
fail_at stage

# --- 3. check the staged build ----------------------------------------------
version_out="$("$NEW_BIN" --version </dev/null 2>&1)" || fail "\`$NEW_BIN --version\` did not run"
case "$version_out" in
    "earwig $WANT_VERSION"*) ;;
    *) fail "\`$NEW_BIN --version\` says \"$version_out\"; this checkout is $WANT_VERSION" ;;
esac
# A throwaway state folder: the check touches nothing of earwig's own.
CHECK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/earwig-install.XXXXXX")"
init_out="$(EARWIG_STATE_DIR="$CHECK_DIR" "$NEW_BIN" shell-init zsh </dev/null 2>/dev/null)" || { rm -rf "$CHECK_DIR"; fail "\`$NEW_BIN shell-init zsh\` did not run"; }
rm -rf "$CHECK_DIR"
[[ "$init_out" == "# earwig shell integration"* ]] || fail "\`$NEW_BIN shell-init zsh\` printed no shell code"
ok "staged $NEW_BIN ($version_out)"
fail_at check

# --- 4. swap -------------------------------------------------------------------
if [[ -e "$BIN" ]]; then
    mv -f "$BIN" "$PREV_BIN"
    HAD_BIN=1
fi
mv -f "$NEW_BIN" "$BIN"
SWAPPED=1
fail_at swap
ok "installed $BIN"
ACTIVE=0

# --- 5. where things stand ------------------------------------------------------
status="$("$BIN" install --status --json </dev/null 2>/dev/null || true)"
# Under klug (KLUG=1) the shell integration is klug's step right after this
# script: it refreshes a block that is not this earwig's and says what it
# did, or why not. Nothing is said about it here, so a refresh klug is
# about to do is never announced as a problem first.
if [[ "${KLUG:-}" != "1" ]] && grep -Eq '"installed": *true' <<<"$status"; then
    if grep -Eq '"current": *false' <<<"$status"; then
        warn "your shell integration is another earwig's, or an older one's:"
        warn "    earwig install --shell-only   (refreshes it; klug runs it after this; the installer never edits your shell files)"
    else
        ok "the shell integration block names this earwig"
    fi
fi
state="$(grep -Eo '"state": *"[a-z_]+"' <<<"$status" | head -1 | sed 's/.*"\([a-z_]*\)"$/\1/')"
case "$state" in
    ready) ok "packet capture is set up" ;;
    needs_relogin) info "packet capture is set up; log out and back in for it to apply" ;;
    *) info "packet capture is off (reduced mode): klug sets it up next at a terminal, or \`./klug admin earwig\`, with your administrator password, once" ;;
esac
if resolved="$(command -v earwig 2>/dev/null)" && [[ -n "$resolved" ]] && ! [[ "$resolved" -ef "$BIN" ]]; then
    warn "\`earwig\` on your PATH is not the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN"
fi
case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) warn "$BIN_DIR is not on your PATH. Add it: export PATH=\"$BIN_DIR:\$PATH\"" ;;
esac
echo
bold "earwig installed ($version_out)."
echo "Its folder: $DATA_DIR (made on first use)."
if [[ "$HAD_BIN" == "1" ]]; then
    echo "The previous binary stays at $PREV_BIN; a running earwig keeps it until you start it again."
fi
