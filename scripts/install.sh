#!/usr/bin/env bash
# kludge install script.
#
# Two install modes:
#
#   default   Full install — build (or reuse) release binary, install it,
#             print the next steps. Nothing is seeded: config lives in the
#             database, ~/.kludge/kludge.db is created the first time the
#             server starts, and unsaved documents use built-in defaults. A
#             pre-v3.8 ~/.kludge/*.toml is imported then, once, and moved
#             to ~/.kludge/imported/. Safe to re-run.
#
#   --upgrade Binary-only — install the binary and stop, without the
#             next-steps text. Pair with KLUDGE_BIN when running from a
#             release tarball.
#
# Sources for the binary (checked in order):
#
#   1. $KLUDGE_BIN          # explicit path; release tarballs set this to ./kludge
#   2. target/release/kludge # output of `cargo build --release`
#   3. cargo build --release # falls through to a fresh build when neither exists
#                            # (skipped if SKIP_BUILD=1)
#
# Override targets:
#   PREFIX=/usr/local      ./scripts/install.sh   # install to /usr/local/bin
#   SKIP_BUILD=1           ./scripts/install.sh   # reuse existing target/release/kludge
#   KLUDGE_BIN=./kludge    ./scripts/install.sh --upgrade   # release-tarball flow
#   KLUDGE_SKIP_SERVER_STOP=1 ./scripts/install.sh # leave a running server alone
#   KLUDGE_KEEP_IMAGE_PROTOCOL=1 ./scripts/install.sh # don't touch image_protocol
#
# v3 fixed inline images on daemon clients, so the `image_protocol =
# "halfblocks"` workaround this project previously recommended is no
# longer needed. If your existing config still carries it, this script
# rewrites it to "auto" (announced, reversible, opt out with
# KLUDGE_KEEP_IMAGE_PROTOCOL=1). Any other explicit value is left alone.
#
# kludge runs a daemon (one server, N terminal clients). Installing a new
# binary while an old server is still running would leave the two
# speaking different protocol versions, so this script stops the running
# server for you. Sessions checkpoint on the way out, and the next
# `kludge` starts a fresh server automatically.
#
# Inside a release tarball:
#   tar xzf kludge-1.1.0-aarch64-apple-darwin.tar.gz
#   cd kludge-1.1.0-aarch64-apple-darwin
#   KLUDGE_BIN=./kludge ./scripts/install.sh           # full install for a new user
#   KLUDGE_BIN=./kludge ./scripts/install.sh --upgrade # binary-only for an existing user

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,47p' "$0" | sed 's/^# \{0,1\}//'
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
KLUDGE_DIR="$HOME/.kludge"
# Only a pre-v3.8 install has this; the halfblocks migration below edits
# it before the new server imports it into the database.
LEGACY_CONFIG_FILE="$KLUDGE_DIR/config.toml"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Locate or build the binary. Priority: KLUDGE_BIN → existing
# target/release/kludge → fresh cargo build (unless SKIP_BUILD=1).
SOURCE_BIN=""
if [[ -n "${KLUDGE_BIN:-}" ]]; then
    # Accept either the binary itself or a directory containing it, so
    # both `KLUDGE_BIN=./kludge` and `KLUDGE_BIN=.` work from inside an
    # extracted release tarball.
    if [[ -d "$KLUDGE_BIN" ]]; then
        if [[ ! -x "$KLUDGE_BIN/kludge" ]]; then
            warn "KLUDGE_BIN=$KLUDGE_BIN is a directory but has no kludge binary in it"
            warn "(was the tarball extracted intact?)"
            exit 1
        fi
        SOURCE_BIN="$KLUDGE_BIN/kludge"
    elif [[ -x "$KLUDGE_BIN" ]]; then
        SOURCE_BIN="$KLUDGE_BIN"
    else
        warn "KLUDGE_BIN=$KLUDGE_BIN — not a directory or an executable file"
        exit 1
    fi
    info "using prebuilt binary at $SOURCE_BIN"
elif [[ -x "target/release/kludge" && "${SKIP_BUILD:-0}" == "1" ]]; then
    SOURCE_BIN="target/release/kludge"
    info "SKIP_BUILD=1 — reusing $SOURCE_BIN"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass KLUDGE_BIN=<path-to-kludge> to skip the build step"
        exit 1
    fi
    info "building release binary (this can take a couple of minutes)…"
    cargo build --release
    SOURCE_BIN="target/release/kludge"
    ok "built $SOURCE_BIN"
fi
if [[ ! -x "$SOURCE_BIN" ]]; then
    warn "binary not found at $SOURCE_BIN"
    exit 1
fi

# 2. Install binary.
mkdir -p "$BIN_DIR"
install -m 755 "$SOURCE_BIN" "$BIN_DIR/kludge"
ok "installed $BIN_DIR/kludge"
# 2a. Sign it with the stable kludge-codesign identity (7.0): the store
# key's Keychain item trusts this signature, so a rebuilt binary opens
# the store without a Keychain prompt. `kl` is a symlink to it, so it is
# covered. KLUDGE_SKIP_CODESIGN=1 / KLUDGE_CODESIGN_CERT=<name>: see
# scripts/codesign-lib.sh.
if [[ "$(uname -s)" == "Darwin" ]]; then
    # shellcheck source=scripts/codesign-lib.sh
    source "$REPO_ROOT/scripts/codesign-lib.sh"
    if ! sign_for_keychain "$BIN_DIR/kludge"; then
        warn "kludge is NOT signed with a stable identity: the Keychain will ask"
        warn "before it hands kludge its store key, again after every rebuild"
    fi
fi
# The second name: `kl` = `kludge`, `kl e` / `kl http` = a new session on
# that tab. A relative link, so it follows the binary it sits beside.
ln -sfn kludge "$BIN_DIR/kl"
ok "installed $BIN_DIR/kl -> kludge"

# 2b. Record the checkout this install came from, for the server's daily
# update check (`[ui] update_check`: `git ls-remote --tags` against this
# checkout's origin; `kludge --check-update` asks now). Only a git
# checkout is recorded - a release tarball has no remote to ask.
if [[ -e "$REPO_ROOT/.git" ]]; then
    mkdir -p "$KLUDGE_DIR"
    esc_root="${REPO_ROOT//\\/\\\\}"
    esc_root="${esc_root//\"/\\\"}"
    printf '{"checkout": "%s", "installed_at": "%s"}\n' \
        "$esc_root" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$KLUDGE_DIR/install.json"
    ok "recorded the checkout in $KLUDGE_DIR/install.json (update check)"
fi

# 3a. Stop a server left running by the previous install.
#
# kludge is a daemon plus thin clients, and the two handshake on a
# protocol version. A server still running the old binary refuses the
# new client outright ("run kludge server restart") — correct, but a
# lousy first impression right after an install. Stopping it here means
# the next `kludge` just spawns a fresh one.
#
# Safe to do with the *new* binary: `server stop` reads the pid from
# ~/.kludge/run/server.json and sends SIGTERM, so it never speaks the
# protocol and can't mismatch. Sessions checkpoint on the way out.
#
# Gated on the socket actually existing, so this is a no-op on a fresh
# machine and when upgrading from a pre-daemon kludge (which never
# created one).
stop_running_server() {
    if [[ "${KLUDGE_SKIP_SERVER_STOP:-0}" == "1" ]]; then
        info "KLUDGE_SKIP_SERVER_STOP=1 — leaving any running server alone"
        return
    fi
    # Mirrors crates/kludge-core/src/paths.rs. Note this is always
    # ~/.kludge/run — the runtime dir is fixed.
    local sock
    if [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
        sock="$XDG_RUNTIME_DIR/kludge/server.sock"
    else
        sock="$HOME/.kludge/run/server.sock"
    fi
    [[ -S "$sock" ]] || return 0

    info "a kludge server is running — stopping it so the new binary takes over"
    if "$BIN_DIR/kludge" server stop >/dev/null 2>&1; then
        ok "stopped the running kludge server"
    else
        warn "couldn't stop the running server automatically"
        warn "run \`kludge server restart\` before attaching, or you'll get a"
        warn "protocol-mismatch refusal from the old daemon"
    fi
}
stop_running_server

# 3a2. Retire the `image_protocol = "halfblocks"` workaround.
#
# Inline images were blank on daemon clients until v3 (ratatui's diff
# dropped the image's skip cells before they reached the wire), and the
# fix INSTALL.md / the changelog recommended was to force halfblocks.
# That's now undoing our own advice, so an upgrade clears it back to
# "auto". Narrow on purpose: only the exact halfblocks value is
# touched — a deliberate "kitty"/"sixel"/"iterm2" choice is never
# changed — and KLUDGE_KEEP_IMAGE_PROTOCOL=1 skips it entirely.
#
# Since v3.8 the config lives in the database, so this only ever finds a
# legacy file an upgrade from <= v3.7 left behind — edited here, then
# imported by the new server on its first start.
migrate_image_protocol() {
    [[ "${KLUDGE_KEEP_IMAGE_PROTOCOL:-0}" == "1" ]] && return 0
    local CONFIG_FILE="$LEGACY_CONFIG_FILE"
    [[ -f "$CONFIG_FILE" ]] || return 0
    # Match `image_protocol = "halfblocks"` with any surrounding
    # whitespace; leave commented lines and other values untouched.
    if grep -Eq '^[[:space:]]*image_protocol[[:space:]]*=[[:space:]]*"halfblocks"' "$CONFIG_FILE"; then
        # In-place, portable across GNU/BSD sed (no -i arg differences):
        # write to a temp and move back, preserving the rest verbatim.
        local tmp
        tmp="$(mktemp)"
        sed -E 's/^([[:space:]]*image_protocol[[:space:]]*=[[:space:]]*)"halfblocks"/\1"auto"/' \
            "$CONFIG_FILE" > "$tmp" && mv "$tmp" "$CONFIG_FILE"
        ok "image_protocol: halfblocks → auto (v3 renders images on daemon clients)"
        info "  keep halfblocks? \`kludge config edit\` after the first start, or KLUDGE_KEEP_IMAGE_PROTOCOL=1"
    fi
}
migrate_image_protocol

# 3b. Smoke-test the freshly-installed binary. `--version` is a pure
# `println!` — no store / tokio / TUI bring-up — so a clean exit
# confirms the binary spawns end-to-end.
if version_out="$("$BIN_DIR/kludge" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/kludge --version\` did not run cleanly"
fi

# 4. Upgrade mode stops here.
if [[ "$MODE" == "upgrade" ]]; then
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
    echo
    bold "kludge upgraded."
    echo "Run \`kludge\` to attach — a server on the new binary starts automatically."
    if [[ ! -e "$KLUDGE_DIR/kludge.db" ]] && [[ -d "$KLUDGE_DIR/lance" || -f "$KLUDGE_DIR/db/conf" ]]; then
        echo
        warn "This build no longer reads the old store in $KLUDGE_DIR (lance/ or db/)"
        echo "and will not start over it. Install v6.0.1 once to convert it"
        echo "(git checkout v6.0.1 && ./scripts/install.sh --upgrade && kludge server start;"
        echo "a sled db/ also needs \`kludge migrate-sled\`), then upgrade again."
    fi
    exit 0
fi

# 5. Nothing to seed: the server creates ~/.kludge/kludge.db on its first
# start, unsaved config documents use built-in defaults (and a pre-v3.8
# ~/.kludge/*.toml once, moving the files to ~/.kludge/imported/). A 3.x
# ~/.kludge/lance/ (or a pre-v2 sled ~/.kludge/db/) is converted only by
# v6.0.1; this build refuses to start over one with no kludge.db.

# 6. Tell the user what to do next.
echo
bold "kludge installed."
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

  - Try it:               kludge          (attaches a client; starts the
                                           server on first run)
  - Sessions:             kludge --list
                          kludge --attach <id>    reattach after a terminal dies
  - The daemon:           kludge server status | stop | restart
                          kludge --standalone     one-off, no server
  - Edit your config:     kludge config edit            (\$EDITOR; validated)
                          kludge config list | export [doc] | import <doc> <file>
                          through a running server, import / edit reload it
                          for you; otherwise \`!reload\` in the chat pane
  - Set up a real chat agent, a routing strategy or coder-loop rules:
      see docs/guides/agents.md, docs/guides/chat.md and docs/guides/rules.md
  - Configure repos for the Git tab:
      set [git] repos = [...] with \`kludge config edit\`
  - Optional helpers (auto-detected):
      fzf · fd · rg          — Files-tab fuzzy search (f / /)
      rust-analyzer / gopls / pyright-langserver / typescript-language-server
                              — Editor LSP completion + hover + diagnostics
      gh                     — Git tab PR popup (H key)
      ollama + nomic-embed-text — !index repo RAG for the chat coder loop

kludge runs one server and a thin client per terminal, Emacs-style.
Ten terminals share one database, one language server per project and
one chat conversation — and a session outlives the terminal it was
launched from, so a closed or crashed terminal reattaches with
\`kludge --attach\`.

Layout under $KLUDGE_DIR (created on first run):
  kludge.db            the database (SQLCipher, keyed from the Keychain item
                       dev.dhishumb.kludge / db-key): config documents
                       (config, keymaps, debug, rules, profile:<name>) with
                       history, HTTP collections, transcripts, workspaces,
                       the index. \`kludge db export\` moves it to a new Mac
  models/              bundled embedding model (\`kludge fetch-models\`)
  run/                 server socket + pid (0700; \$XDG_RUNTIME_DIR/kludge
                       instead when your platform sets it)
  server.log           daemon stdout/stderr — first place to look if
                       \`kludge\` can't reach a server it just started
  imported/            pre-v3.8 *.toml files, moved here after import
                       (7.0: everything here is 0700 / 0600; the encryption
                       on first start removes any lance.bak-<time>/ copy)

Uninstall: kludge server stop && rm $BIN_DIR/kludge $BIN_DIR/kl
           (and $KLUDGE_DIR if you want a clean slate)
EOF
