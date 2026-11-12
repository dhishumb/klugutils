#!/usr/bin/env bash
# ply install script.
#
# Installs three binaries: ply (GUI), plyd (daemon), ply-ai (sidecar).
#
# Two install modes:
#
#   default   Full install — build (or reuse) release binaries, install
#             them, and ensure ~/.ply/ exists. Safe to re-run.
#
#   --upgrade Binary-only — install the binaries and stop. No config
#             touched. Use this when ~/.ply/ is already set up and
#             you just want fresher binaries on $PATH.
#
# Either way, an install never ends a running shell. The daemon (plyd)
# owns every shell, so if plyd is unchanged only the plyterm window is
# relaunched on the new build and every shell keeps running. If plyd
# changed and the running one can hot-swap, it is told to (SIGUSR1): it
# execs the new plyd in place, keeping every shell, and then the window
# is relaunched. A daemon too old for that is left alone and keeps
# serving until you type `restart now` in plyterm's palette (⌘;), at a
# moment you choose. PLY_NO_RELAUNCH=1 leaves a running plyterm alone
# entirely.
#
# Sources for the binaries (checked in order):
#
#   1. $PLY_BIN              # directory containing ply/plyd/ply-ai;
#                             # release tarballs set this to "." so the
#                             # extracted bundle's binaries get used.
#   2. target/release/*       # output of `cargo build --release`
#   3. cargo build --release  # fresh build (skipped if SKIP_BUILD=1)
#
# Override targets:
#   PREFIX=/usr/local        ./scripts/install.sh   # install to /usr/local/bin
#   PLY_CONFIG_DIR=...      ./scripts/install.sh   # use a different config dir
#   SKIP_BUILD=1             ./scripts/install.sh   # reuse existing target/release/*
#   PLY_BIN=./bundle        ./scripts/install.sh --upgrade   # release-tarball flow
#
# Inside a release tarball:
#   tar xzf ply-0.1.0-aarch64-apple-darwin.tar.gz
#   cd ply-0.1.0-aarch64-apple-darwin
#   PLY_BIN=. ./scripts/install.sh           # full install for a new user
#   PLY_BIN=. ./scripts/install.sh --upgrade # binary-only for an existing user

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

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
CONFIG_DIR="${PLY_CONFIG_DIR:-$HOME/.ply}"

BINS=(ply plyd ply-ai)

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Locate or build the binaries. Priority: PLY_BIN → existing
# target/release/* → fresh cargo build (unless SKIP_BUILD=1).
SOURCE_DIR=""
if [[ -n "${PLY_BIN:-}" ]]; then
    # PLY_BIN can be a directory containing the binaries (release-
    # tarball flow) or a path to the GUI binary itself. Accept both.
    if [[ -d "$PLY_BIN" ]]; then
        SOURCE_DIR="$PLY_BIN"
    elif [[ -x "$PLY_BIN" ]]; then
        SOURCE_DIR="$(dirname "$PLY_BIN")"
    else
        warn "PLY_BIN=$PLY_BIN — not a dir or executable file"
        exit 1
    fi
    for b in "${BINS[@]}"; do
        if [[ ! -x "$SOURCE_DIR/$b" ]]; then
            warn "PLY_BIN dir is missing $b — was the tarball extracted intact?"
            exit 1
        fi
    done
    info "using prebuilt binaries from $SOURCE_DIR"
elif [[ "${SKIP_BUILD:-0}" == "1" ]]; then
    for b in "${BINS[@]}"; do
        if [[ ! -x "target/release/$b" ]]; then
            warn "SKIP_BUILD=1 but target/release/$b missing"
            exit 1
        fi
    done
    SOURCE_DIR="target/release"
    info "SKIP_BUILD=1 — reusing target/release/{ply,plyd,ply-ai}"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass PLY_BIN=<dir-with-binaries> to skip the build step"
        exit 1
    fi
    info "building release binaries (this can take a couple of minutes)…"
    cargo build --release --workspace
    SOURCE_DIR="target/release"
    ok "built target/release/{ply,plyd,ply-ai}"
fi
for b in "${BINS[@]}"; do
    if [[ ! -x "$SOURCE_DIR/$b" ]]; then
        warn "binary not found at $SOURCE_DIR/$b"
        exit 1
    fi
done

# 2. Install binaries. Retire the pre-1.2 names (pyre / pyred / pyre-ai)
# so two daemons never fight over the state file; the old daemon itself
# is stopped by the first `ply` launch, which also moves ~/.pyre to ~/.ply.
mkdir -p "$BIN_DIR"
for old in pyre pyred pyre-ai; do
    if [[ -e "$BIN_DIR/$old" ]]; then
        rm -f "$BIN_DIR/$old" && info "removed old $BIN_DIR/$old (renamed to plyterm)"
    fi
done
if [[ -d /Applications/Pyre.app ]]; then
    rm -rf /Applications/Pyre.app && info "removed /Applications/Pyre.app (now Plyterm.app)"
fi

# Did this binary change since the last install? The installed copies
# are re-signed below, so their bytes never match a fresh build; compare
# the unsigned build with the hash recorded next to it last time. No
# record, or no shasum, counts as changed: the cautious answer, because
# a changed daemon is what makes the relaunch below hold back.
binary_changed() {
    local src="$1" sidecar="$2" new old
    new="$(shasum -a 256 "$src" 2>/dev/null | awk '{print $1}')" || return 0
    [[ -n "$new" && -r "$sidecar" ]] || return 0
    old="$(cat "$sidecar" 2>/dev/null)" || return 0
    [[ "$new" != "$old" ]]
}

# The plyd release installed last time, read before this install writes
# its own: it is what a daemon started since then is running.
PLYD_VERSION_FILE="$BIN_DIR/.plyd.version"
PREV_PLYD_VERSION="$(cat "$PLYD_VERSION_FILE" 2>/dev/null || true)"

PLY_CHANGED=0
PLYD_CHANGED=0
for b in "${BINS[@]}"; do
    sidecar="$BIN_DIR/.$b.sha256"
    changed=0
    if binary_changed "$SOURCE_DIR/$b" "$sidecar"; then changed=1; fi
    case "$b" in   # ply-ai needs no relaunch: each AI pane starts it afresh
        ply)  PLY_CHANGED=$changed ;;
        plyd) PLYD_CHANGED=$changed ;;
    esac
    # What was installed before, signed as it was, so a swap that leaves
    # the daemon worse off can go back to it (`swap_back`). All three: a
    # new `ply` meeting an old plyd would start the upgrade path again.
    if [[ -x "$BIN_DIR/$b" ]]; then
        cp -p "$BIN_DIR/$b" "$BIN_DIR/.$b.prev" 2>/dev/null || rm -f "$BIN_DIR/.$b.prev"
    fi
    install -m 755 "$SOURCE_DIR/$b" "$BIN_DIR/$b"
    if hash="$(shasum -a 256 "$SOURCE_DIR/$b" 2>/dev/null | awk '{print $1}')" \
        && [[ -n "$hash" ]]; then
        printf '%s\n' "$hash" > "$sidecar" || rm -f "$sidecar"
    else
        rm -f "$sidecar"
    fi
    if [[ "$b" == "plyd" ]]; then
        # `plyd 1.5.1` → `1.5.1`, for the next install's hot-swap check.
        if v="$("$SOURCE_DIR/plyd" --version 2>/dev/null | head -1 | awk '{print $2}')" \
            && [[ -n "$v" ]]; then
            printf '%s\n' "$v" > "$PLYD_VERSION_FILE" || rm -f "$PLYD_VERSION_FILE"
        else
            rm -f "$PLYD_VERSION_FILE"
        fi
    fi
    if [[ "$changed" == "1" ]]; then
        ok "installed $BIN_DIR/$b"
    else
        ok "installed $BIN_DIR/$b (unchanged)"
    fi
done

# Every running plyd, by pid. macOS pgrep (and pkill) leave out the
# caller's own ancestors, and a shell in a plyterm pane has plyd above
# it: run from there, `pgrep -x plyd` found nothing, so the installer
# thought no daemon was running, skipped the swap and said the daemon
# was unchanged — while the daemon swapped itself on the new window's
# handshake. `-a` puts the ancestors back. Linux pgrep never drops
# them, and its `-a` means something else.
plyd_pids() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        pgrep -a -x plyd 2>/dev/null || true
    else
        pgrep -x plyd 2>/dev/null || true
    fi
}

# Every running window, the same way. The window that started plyd is
# its parent, and so an ancestor of every shell in a pane: after a cold
# start, `pgrep -x ply` from inside plyterm missed it, and the install
# said nothing about the window and never relaunched it.
ply_pids() {
    if [[ "$(uname -s)" == "Darwin" ]]; then
        pgrep -a -x ply 2>/dev/null || true
    else
        pgrep -x ply 2>/dev/null || true
    fi
}

# A plyd that was running when a different plyd was installed keeps
# running the old code until it restarts, and the *next* install may
# find plyd unchanged against its record. Remember those daemons by pid
# (pruning any that have since gone) so a later install still treats
# the running daemon as old and doesn't relaunch a window onto it.
STALE_DAEMONS="$BIN_DIR/.plyd.stale-pids"
note_stale_daemons() {
    local running pid keep=""
    running="$(plyd_pids)"
    for pid in $running; do
        if [[ "$PLYD_CHANGED" == "1" ]] || grep -qx "$pid" "$STALE_DAEMONS" 2>/dev/null; then
            keep+="$pid"$'\n'
        fi
    done
    if [[ -n "$keep" ]]; then
        printf '%s' "$keep" > "$STALE_DAEMONS" || true
    else
        rm -f "$STALE_DAEMONS"
    fi
}
# Daemons already stale before this install run code older than the
# last install, of no known version: never hot-swapped (see below).
PREV_STALE_PIDS="$(cat "$STALE_DAEMONS" 2>/dev/null || true)"
note_stale_daemons

# 2a-pre. macOS-only: code-sign the binaries with a stable self-signed
# identity so TCC permission grants (Documents/Downloads/Desktop access)
# persist across rebuilds. Without this, every new build has a fresh
# cdhash and macOS re-prompts the user every single time.
#
# We auto-create the cert on first run via openssl + `security import`.
# The trust step uses user-domain `add-trusted-cert`, which on modern
# macOS prompts for Touch ID / password once and then sticks.
# `PLY_SKIP_CODESIGN=1` opts out entirely.

create_codesign_cert() {
    local cert="$1"
    info "creating '$cert' self-signed code-signing cert (one-time)…"
    info "macOS may ask for your password to mark it as trusted."

    # macOS-bundled LibreSSL produces a PKCS#12 that `security import`
    # accepts; Homebrew's OpenSSL 3.x defaults break unless you pin
    # specific algorithms. Prefer /usr/bin/openssl when present.
    local ossl="openssl"
    if [[ -x /usr/bin/openssl ]]; then ossl="/usr/bin/openssl"; fi

    local tmpdir
    tmpdir="$(mktemp -d)"
    local conf="$tmpdir/openssl.cnf"
    # Cert shape that codesign + Apple's keychain actually accept:
    # - keyUsage = digitalSignature, NON-critical. Marking it critical
    #   or adding keyCertSign makes `find-identity` annotate "Invalid
    #   Key Usage for policy" and codesign refuses.
    # - extendedKeyUsage = codeSigning, NON-critical for the same
    #   reason.
    # - basicConstraints = CA:FALSE (no critical flag).
    cat > "$conf" <<EOF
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
EOF

    if ! "$ossl" req -x509 -newkey rsa:2048 -nodes -days 3650 \
            -keyout "$tmpdir/key.pem" -out "$tmpdir/cert.pem" \
            -config "$conf" >/dev/null 2>&1; then
        warn "openssl req failed — cert NOT created"
        rm -rf "$tmpdir"
        return 1
    fi

    # PKCS#12 bundle so `security import` can take both halves at once.
    # NB: empty PKCS#12 passwords trigger "MAC verification failed"
    # on macOS — `security import` has a long-standing bug there. We
    # pick a fixed local-only password; the bundle is deleted right
    # after import so the password never escapes this function.
    local p12_pass="ply-codesign-installer"
    if ! "$ossl" pkcs12 -export \
            -inkey "$tmpdir/key.pem" -in "$tmpdir/cert.pem" \
            -out "$tmpdir/bundle.p12" \
            -password "pass:$p12_pass" -name "$cert" \
            >/dev/null 2>&1; then
        warn "openssl pkcs12 failed — cert NOT created"
        rm -rf "$tmpdir"
        return 1
    fi

    local login_kc="$HOME/Library/Keychains/login.keychain-db"
    # Only codesign may use the private key (it asks once; pick Always
    # Allow). Not -A: the state key's keychain item trusts plyd as signed
    # by this identity, so an app that could sign with it could sign its
    # own "plyd" and read the state key without a prompt.
    if ! security import "$tmpdir/bundle.p12" \
            -k "$login_kc" -P "$p12_pass" \
            -T /usr/bin/codesign \
            >/dev/null 2>&1; then
        warn "security import failed — cert NOT created"
        rm -rf "$tmpdir"
        return 1
    fi

    # Trust step: without this, `find-identity -p codesigning -v` won't
    # list the cert and `codesign --sign` refuses to use it. User-domain
    # trust (no -d flag) avoids needing sudo on modern macOS but does
    # surface a one-time auth prompt. We don't fail the install if this
    # bombs — `sign_for_tcc` will just skip and the user can re-run.
    security add-trusted-cert -r trustRoot -p codeSign \
        -k "$login_kc" "$tmpdir/cert.pem" >/dev/null 2>&1 \
        || warn "trust setup didn't complete (you can re-run install.sh to retry)"

    rm -rf "$tmpdir"

    if security find-identity -p codesigning -v 2>/dev/null \
            | grep -q "\"$cert\""; then
        ok "created '$cert' in your login keychain"
        return 0
    else
        warn "cert imported but not visible as a code-signing identity"
        warn "(see docs/CODE_SIGNING.md → Troubleshooting)"
        return 1
    fi
}

sign_for_tcc() {
    if [[ "$(uname -s)" != "Darwin" ]]; then return; fi
    if [[ "${PLY_SKIP_CODESIGN:-0}" == "1" ]]; then
        info "PLY_SKIP_CODESIGN=1 — skipping signing"
        return
    fi
    # Default identity: keep using a `pyre-codesign` cert from a pre-1.2
    # install when one exists (no new trust prompt, TCC grants carry
    # over), else `ply-codesign`.
    local default_cert="ply-codesign"
    if security find-identity -p codesigning -v 2>/dev/null | grep -q '"pyre-codesign"'; then
        default_cert="pyre-codesign"
    fi
    local cert="${PLY_CODESIGN_CERT:-$default_cert}"
    if ! security find-identity -p codesigning -v 2>/dev/null \
            | grep -q "\"$cert\""; then
        # Only auto-create the default cert. If the user explicitly set
        # PLY_CODESIGN_CERT to something else, assume they manage that
        # cert themselves and don't surprise them with creation.
        if [[ "$cert" == "ply-codesign" ]]; then
            if ! create_codesign_cert "$cert"; then
                return
            fi
        else
            info "no '$cert' code-signing identity in your login keychain"
            info "(skipping signing — set PLY_CODESIGN_CERT or see docs/CODE_SIGNING.md)"
            return
        fi
    fi
    info "signing binaries with '$cert' (TCC grants will persist)…"
    local failed=0
    for b in "${BINS[@]}"; do
        if ! codesign --force --sign "$cert" "$BIN_DIR/$b" 2>/dev/null; then
            warn "codesign failed for $BIN_DIR/$b"
            failed=1
        fi
    done
    if [[ "$failed" == "0" ]]; then
        ok "signed binaries with '$cert'"
    fi
}
sign_for_tcc

# 2a. Smoke-test the freshly-installed ply. `--version` is cheap.
if version_out="$("$BIN_DIR/ply" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/ply --version\` did not run cleanly"
fi

# 2a'. The one we installed has to be the one `ply` runs. Being *on*
# PATH isn't enough — an older copy earlier on PATH (a previous prefix,
# a tarball directory, /usr/local/bin) silently wins every command,
# and an old enough one treats unknown arguments as a session name and
# opens a window. Report the shadow by path rather than running it.
if resolved="$(command -v ply 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/ply" ]]; then
    echo
    warn "\`ply\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/ply"
    warn "Put $BIN_DIR earlier in PATH, or remove the other copy."
fi

# 2b. macOS-only: build & install Plyterm.app so the Dock / Launchpad /
# Cmd-Tab show the real ply icon. The .app is a thin shim around
# the binary we just installed, so updates flow through automatically.
maybe_install_macapp() {
    if [[ "${PLY_SKIP_MACAPP:-0}" == "1" ]]; then
        info "PLY_SKIP_MACAPP=1 — skipping Plyterm.app build"
        return
    fi
    if [[ "$(uname -s)" != "Darwin" ]]; then return; fi
    if [[ ! -x "$REPO_ROOT/scripts/macapp.sh" ]]; then return; fi
    if [[ ! -f "$REPO_ROOT/assets/plyterm.icns" ]]; then
        info "no assets/plyterm.icns in tree — skipping Plyterm.app build"
        info "(rebuild it with \`iconutil -c icns assets/plyterm.iconset -o assets/plyterm.icns\`)"
        return
    fi
    info "building Plyterm.app for the Dock + Launchpad…"
    if "$REPO_ROOT/scripts/macapp.sh" --install >/dev/null 2>&1; then
        ok "installed /Applications/Plyterm.app (drag onto Dock to pin)"
    else
        warn "Plyterm.app build/install failed — ply still works from CLI"
        warn "(run \`./scripts/macapp.sh\` directly for the error)"
    fi
}

# 2.0.0 is the first plyd release that hot-swaps on SIGUSR1; a 1.x plyd
# treats SIGUSR1 as fatal (default action: terminate) and dies instead
# of swapping. SIGUSR1 is only ever sent to a daemon known to be at
# least this.
HOTSWAP_SINCE="2.0.0"

# `a >= b` for dotted versions (numeric per field; a pre-release suffix
# like `-rc1` is ignored, so it counts as its release).
version_ge() {
    local IFS=. i
    local -a a b
    read -r -a a <<< "${1%%-*}"
    read -r -a b <<< "${2%%-*}"
    for i in 0 1 2; do
        local x="${a[i]:-0}" y="${b[i]:-0}"
        [[ "$x" =~ ^[0-9]+$ && "$y" =~ ^[0-9]+$ ]] || return 1
        if (( 10#$x > 10#$y )); then return 0; fi
        if (( 10#$x < 10#$y )); then return 1; fi
    done
    return 0
}

# Where plyd keeps its socket, and the swap-status file next to it. The
# same lookup as plyd's own (`sock.rs`).
ply_runtime_dir() {
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
        printf '%s\n' "$XDG_RUNTIME_DIR/ply"
    elif [[ -n "${HOME:-}" ]]; then
        printf '%s\n' "$HOME/.ply/run"
    else
        printf '%s\n' "/tmp/ply-${USER:-anon}"
    fi
}

# Run "$@" for at most $1 seconds; its output on stdout, and 124 if it
# had to be stopped. macOS has no timeout(1).
run_with_timeout() {
    local secs="$1" out p i=0 rc
    shift
    out="$(mktemp)"
    "$@" >"$out" 2>&1 &
    p=$!
    while kill -0 "$p" 2>/dev/null && (( i < secs * 10 )); do
        sleep 0.1
        i=$((i + 1))
    done
    if kill -0 "$p" 2>/dev/null; then
        kill "$p" 2>/dev/null
        wait "$p" 2>/dev/null
        cat "$out"
        echo "no answer within ${secs}s"
        rm -f "$out"
        return 124
    fi
    wait "$p"
    rc=$?
    cat "$out"
    rm -f "$out"
    return "$rc"
}

# Before a swap: the new plyd must read the session state's key itself.
# A new build is a new binary to the keychain, so its first read brings
# up macOS's prompt for it — here, in the foreground, where the user can
# answer it (Always Allow), never in a daemon with every shell waiting.
# The swap then hands the key over anyway; this is what lets the next
# cold start open the state. A build that can't read it isn't swapped in.
check_new_build_key() {
    local out
    info "checking the new plyd can read the session state's key (macOS may ask once: Always Allow)…"
    if out="$(run_with_timeout 120 "$BIN_DIR/plyd" --check-key)"; then
        ok "$out"
        return 0
    fi
    warn "the new plyd can't read the session state's key: ${out#plyd: }"
    warn "the daemon was left on the old build, with every shell, layout and the state as they were"
    return 1
}

# `pid` runs the installed build (it swapped, or the build it runs was
# put back): no longer one to hold back for.
unmark_stale() {
    [[ -f "$STALE_DAEMONS" ]] || return 0
    grep -vx "$1" "$STALE_DAEMONS" > "$STALE_DAEMONS.tmp" || true
    if [[ -s "$STALE_DAEMONS.tmp" ]]; then
        mv "$STALE_DAEMONS.tmp" "$STALE_DAEMONS"
    else
        rm -f "$STALE_DAEMONS.tmp" "$STALE_DAEMONS"
    fi
}

# Put the binaries installed before this run back, so what is installed
# is what the daemon runs: left in place, the new `ply` meeting the old
# daemon would have it swap itself without the checks above. Returns 1
# when there is no previous build to put back.
restore_previous_build() {
    local b
    for b in "${BINS[@]}"; do
        [[ -x "$BIN_DIR/.$b.prev" ]] || return 1
    done
    for b in "${BINS[@]}"; do
        cp -p "$BIN_DIR/.$b.prev" "$BIN_DIR/.$b.back" && mv -f "$BIN_DIR/.$b.back" "$BIN_DIR/$b"
        # The next install must see this build as changed again.
        rm -f "$BIN_DIR/.$b.sha256"
    done
    printf '%s\n' "$PREV_PLYD_VERSION" > "$PLYD_VERSION_FILE"
}

# The swap went through but the new image couldn't open the state: put
# the previous build back (all three binaries) and swap the daemon onto
# it. Returns 0 when the daemon is on the previous build again.
swap_back() {
    local pid="$1" dir="$2" status i=0
    if ! restore_previous_build; then
        warn "no previous build to go back to; the daemon stays on this one, locked"
        return 1
    fi
    rm -f "$dir/swap-status"
    kill -USR1 "$pid" 2>/dev/null || return 1
    while [[ ! -s "$dir/swap-status" && "$i" -lt 150 ]]; do
        sleep 0.1
        i=$((i + 1))
    done
    status="$(head -1 "$dir/swap-status" 2>/dev/null || true)"
    [[ "$status" == ok\ * ]]
}

# Swap the running daemon onto the plyd just installed, keeping every
# shell. Only when that is known to be safe: exactly one plyd, running
# the installed binary, started since the last install (so it runs the
# version that install recorded), and that version hot-swaps. Anything
# else returns 1 and the caller falls back to "restart when ready".
# On success the daemon is no longer stale.
hot_swap_daemon() {
    local running pid exe dir status i=0
    [[ -n "$PREV_PLYD_VERSION" ]] || return 1
    version_ge "$PREV_PLYD_VERSION" "$HOTSWAP_SINCE" || return 1
    # Only daemons running the installed binary count: a leftover test
    # plyd from `target/debug` (integration tests spawn them) must not
    # make the user's one look like one of several.
    running=""
    for pid in $(plyd_pids); do
        exe="$(ps -o comm= -p "$pid" 2>/dev/null || true)"
        [[ "$exe" == "$BIN_DIR/plyd" ]] && running+="$pid"$'\n'
    done
    running="${running%$'\n'}"
    [[ -n "$running" && "$(printf '%s\n' "$running" | wc -l | tr -d ' ')" == "1" ]] || return 1
    pid="$running"
    if printf '%s\n' "$PREV_STALE_PIDS" | grep -qx "$pid"; then
        return 1   # running something older than the last install
    fi
    if ! check_new_build_key; then
        if restore_previous_build; then
            unmark_stale "$pid"
            warn "this build was not installed: the previous one is back in $BIN_DIR"
            warn "run the installer again where you can answer the keychain prompt"
            return 2
        fi
        return 1
    fi
    dir="$(ply_runtime_dir)"
    rm -f "$dir/swap-status"
    info "switching the running daemon (pid $pid) to the new build in place…"
    kill -USR1 "$pid" 2>/dev/null || return 1
    # The new image writes `ok <version>` once every pane is adopted; the
    # old one writes `failed <why>` if it refused and is still serving.
    while [[ ! -s "$dir/swap-status" && "$i" -lt 150 ]]; do
        sleep 0.1
        i=$((i + 1))
    done
    status="$(head -1 "$dir/swap-status" 2>/dev/null || true)"
    case "$status" in
        ok\ *)
            ok "daemon is now plyd ${status#ok }, same pid; every shell kept running"
            unmark_stale "$pid"
            # Safe now that the daemon is this build: a client of another
            # version would start the upgrade path. The old image handed
            # the key over, so the state should be open; if it isn't, the
            # previous build had it open, so go back to that.
            if "$BIN_DIR/ply" store status 2>/dev/null | grep -q '^state: locked'; then
                warn "the new daemon couldn't open the session state:"
                "$BIN_DIR/ply" store status 2>/dev/null | head -1 >&2 || true
                if swap_back "$pid" "$dir"; then
                    unmark_stale "$pid"
                    warn "switched back to plyd $PREV_PLYD_VERSION; every shell, layout and the state are as they were"
                    warn "this build is not installed; the previous one is back in $BIN_DIR"
                    return 2
                fi
                warn "nothing is being saved until  ply store unlock"
            fi
            return 0
            ;;
        failed\ *)
            warn "the daemon declined the switch: ${status#failed }"
            warn "it is still running the old build, with every shell"
            return 1
            ;;
        *)
            if kill -0 "$pid" 2>/dev/null; then
                warn "the daemon didn't report back on the switch within 15s"
            else
                warn "the daemon (pid $pid) is gone — reopen plyterm; sessions return from disk"
            fi
            return 1
            ;;
    esac
}

# Put a running plyterm on the new build without ending a shell. plyd
# owns every PTY, so restarting it ends every shell; the window (`ply`)
# can restart freely, and the new one reattaches to the same daemon.
#
#   - Nothing running: nothing to do; the next launch uses the new build.
#   - plyd unchanged: relaunch only the window. Every shell keeps running.
#   - plyd changed, and the daemon can hot-swap (`hot_swap_daemon`): it
#     execs the new plyd in place, keeping every shell, and then this
#     goes on as if plyd were unchanged.
#   - plyd changed (now, or at an install whose daemon is still running)
#     and the daemon can't hot-swap: restart nothing. A new window
#     meeting the old daemon over a changed version or protocol would
#     replace the daemon on the spot, ending every shell at a moment
#     nobody chose. Say so, and leave the moment to the user: `restart
#     now` in the palette.
#
# This script is usually run *inside* plyterm, so the shell it is
# running in dies with the old window. The relaunch therefore happens in
# a nohup'd helper that outlives this shell: SIGTERM the window, wait
# for it to go, and `open` the app — via launchd, so the Dock keeps the
# real icon. The helper's `-a` is `ply_pids`'s: the window can be its
# ancestor, and macOS pkill would spare it.
relaunch_running_app() {
    if [[ "$(uname -s)" != "Darwin" ]]; then return; fi
    if [[ -n "${PLY_NO_RELAUNCH:-}" ]]; then return; fi
    local gui=0 daemon=0
    if [[ -n "$(ply_pids)" ]]; then gui=1; fi
    if [[ -n "$(plyd_pids)" ]]; then daemon=1; fi
    if [[ "$gui" == "0" && "$daemon" == "0" ]]; then
        return   # nothing running; the next launch picks up the new binaries
    fi
    local swapped=0 rc=1
    if [[ -s "$STALE_DAEMONS" && "$daemon" == "1" ]]; then
        hot_swap_daemon && rc=0 || rc=$?
    fi
    if [[ "$rc" == "0" ]]; then
        swapped=1   # from here on, as if plyd were unchanged
    elif [[ "$rc" == "2" ]]; then
        return   # rolled back: the window is already on the build it had
    fi
    if [[ -s "$STALE_DAEMONS" ]]; then
        echo
        bold "The daemon changed; the running one was left alone, and so was every shell."
        echo "  Shells keep running on the old build until you restart. When you're ready,"
        echo "  open plyterm's palette (⌘;) and type \`restart now\`: every shell ends,"
        echo "  and sessions, tabs, layout and scrollback come back."
        echo "  Quitting plyterm and opening it again replaces the daemon too when its"
        echo "  version or protocol changed, ending every shell the same way — so quit"
        echo "  only when you're ready. If the palette doesn't know \`restart\` yet (a window"
        echo "  from before this build): quit plyterm (⌘q), run \`pkill -TERM -x plyd\` from"
        echo "  another terminal, then open Plyterm."
        return
    fi
    if [[ "$PLY_CHANGED" != "1" ]]; then
        echo
        if [[ "$swapped" == "1" ]]; then
            info "the window is unchanged and has reconnected — nothing to relaunch"
        else
            info "the window and the daemon are unchanged — nothing to relaunch"
        fi
        return
    fi
    if [[ "$gui" == "0" ]]; then
        return   # only the daemon is running; the next window is the new one
    fi
    local app=""
    for cand in "/Applications/Plyterm.app" "$HOME/Applications/Plyterm.app"; do
        if [[ -d "$cand" ]]; then app="$cand"; break; fi
    done
    if [[ -z "$app" ]]; then
        warn "plyterm is running but Plyterm.app wasn't found — quit and relaunch it by hand"
        warn "(the daemon is unchanged, so every shell survives that)"
        return
    fi
    echo
    bold "Relaunching the window on the new build…"
    if [[ "$swapped" == "1" ]]; then
        echo "  The daemon switched to the new build in place, so every shell keeps running."
    else
        echo "  The daemon is unchanged, so every shell keeps running."
    fi
    echo "  (PLY_NO_RELAUNCH=1 skips this.)"
    nohup /bin/sh -c '
        sleep 1
        pkill -TERM -a -x ply 2>/dev/null
        for _ in $(seq 1 40); do
            pgrep -a -x ply >/dev/null 2>&1 || break
            sleep 0.25
        done
        exec /usr/bin/open -a "$0"
    ' "$app" >/dev/null 2>&1 &
    disown 2>/dev/null || true
}

# 3. Upgrade mode stops here — leave config alone (but still refresh
# the Mac .app so its shim points at the new binary).
if [[ "$MODE" == "upgrade" ]]; then
    maybe_install_macapp
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
    echo
    bold "ply upgraded."
    relaunch_running_app
    exit 0
fi

# 4. Seed config dir (empty by default — ply falls back to baked-in
# defaults when config.toml is missing, so we just create the dir
# and leave a stub the user can edit).
mkdir -p "$CONFIG_DIR" "$CONFIG_DIR/ai_history"
ok "ensured $CONFIG_DIR exists"

CONFIG_FILE="$CONFIG_DIR/config.toml"
if [[ -f "$CONFIG_FILE" ]]; then
    info "$CONFIG_FILE already exists — leaving it alone"
else
    cat > "$CONFIG_FILE" <<EOF
# ply configuration. Every section is optional — missing fields
# fall back to baked-in defaults. See docs/USER_GUIDE.md for the
# full reference.

[font]
size        = 14.0
line_height = 18.0
# family    = "Iosevka"      # an installed monospace face; skips the fallback scan

[theme]
preset      = "dracula"      # "ply", "one_dark", or any Ghostty theme name
bg_opacity  = 0.92

[window]
decorations = true
maximized   = false
# blur      = 20             # macOS blur behind a translucent window
# cols = 100                 # initial grid size when not maximized
# rows = 32

[cursor]
blink_ms = 500

[keys]
preset = "ply"              # "zellij" for Ctrl+p/t/n/h/s/o/g modes
# "cmd+d" = "split down"     # any chord → palette action(s)

[shell]
integration = true           # zsh prompt marks + cwd via a ZDOTDIR shim

[ai]
default = "ollama"

[ai.providers.ollama]
kind  = "ollama"
url   = "http://localhost:11434"
# model = "llama3.2"   # omit to auto-detect from \`ollama list\`

# Uncomment to wire up paid providers:
#
# [ai.providers.claude]
# kind        = "anthropic"
# api_key_env = "ANTHROPIC_API_KEY"
# model       = "claude-sonnet-4-6"
#
# [ai.providers.gpt]
# kind        = "openai"
# api_key_env = "OPENAI_API_KEY"
# model       = "gpt-4o"
#
# [ai.providers.copilot]
# kind  = "copilot"          # GitHub Copilot via a logged-in gh CLI
# model = "gpt-4o-mini"
#
# [ai.providers.aalpaca]
# kind = "aalpaca"           # local, policy-gated, Ollama-compatible
# url  = "http://127.0.0.1:11435"
EOF
    ok "wrote default config to $CONFIG_FILE"
fi

# 4b. Build & install Plyterm.app (macOS only — silently no-ops elsewhere).
maybe_install_macapp

# 5. Tell the user what to do next.
echo
bold "ply installed."
echo

case ":${PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        warn "$BIN_DIR is not on your PATH. Add it:"
        echo "    export PATH=\"$BIN_DIR:\$PATH\""
        echo
        ;;
esac

cat <<EOF
Next steps:

  - Try it:                 ply        (macOS: open -a Plyterm)
  - Help overlay:           ⌘?  inside ply — the live key bindings
  - Edit your config:       \$EDITOR $CONFIG_FILE
                            (zellij keys: [keys] preset = "zellij")
  - Optional helpers (auto-detected):
      fd · rg               — \`⌘e\` / \`⌘f\` finder backends
      ollama                — local AI sidecar (\`⌘i\` inside ply):
                              brew install ollama && ollama serve
                              ollama pull llama3.2
      chafa · ffmpeg        — non-image previews in TUI file managers
                              like yazi
      delta · gtrash        — copy-mode \`d\` / \`t\` actions

Layout under $CONFIG_DIR:
  config.toml          live config (theme/font reload live; keys on relaunch)
  state.db             sessions, encrypted (key in the login keychain; ply store status)
  shell/               zsh integration shim (written by the daemon)
  run/                 AI sidecar context + keymap files (transient)
  ai_history/          per-session JSONL chat logs (created on use)
  last_session         name of the most-recently-attached session

Full reference: docs/USER_GUIDE.md

Uninstall: rm $BIN_DIR/{ply,plyd,ply-ai}   (and $CONFIG_DIR for a clean slate)
EOF
relaunch_running_app
