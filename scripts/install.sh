#!/usr/bin/env bash
# kludge install script.
#
# Two install modes:
#
#   default   Full install — build (or reuse) release binary, install it,
#             seed ~/.kludge/{config.toml,db,*.example/}. Safe to re-run:
#             config.toml is left alone if it already exists; example dirs
#             are always refreshed (they're reference snippets, not live).
#
#   --upgrade Binary-only — install the binary and stop. No config touched,
#             no examples refreshed, no db dir created. Use this when you
#             already have a working ~/.kludge/ and just want a newer
#             kludge on $PATH. Pair with KLUDGE_BIN when running from a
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
#   KLUDGE_CONFIG_DIR=...  ./scripts/install.sh   # use a different config dir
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
            sed -n '2,41p' "$0" | sed 's/^# \{0,1\}//'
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
CONFIG_DIR="${KLUDGE_CONFIG_DIR:-$HOME/.kludge}"
DB_DIR="$CONFIG_DIR/db"
CONFIG_FILE="$CONFIG_DIR/config.toml"
DEFAULT_CONFIG="$REPO_ROOT/examples/config.default.toml"
EXAMPLES_INDEX_SRC="$REPO_ROOT/examples/README.md"
EXAMPLES_INDEX_DST="$CONFIG_DIR/examples.README.md"

# (sample dir name in the repo, sample dir name in the config dir)
SAMPLE_DIRS=(
    "agents:agents.example"
    "rules:rules.example"
    "routing:routing.example"
)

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

# 2. Sanity checks for full mode. (Upgrade mode skips config seeding so
# the default-config sentinel doesn't matter — we want this script
# usable inside a slimmer release tarball that may not ship examples.)
if [[ "$MODE" == "full" && ! -f "$DEFAULT_CONFIG" ]]; then
    warn "default config missing at $DEFAULT_CONFIG"
    warn "run from the repo root, or use --upgrade to skip config seeding"
    exit 1
fi

# 3. Install binary.
mkdir -p "$BIN_DIR"
install -m 755 "$SOURCE_BIN" "$BIN_DIR/kludge"
ok "installed $BIN_DIR/kludge"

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
    # ~/.kludge/run, not $KLUDGE_CONFIG_DIR — the runtime dir is fixed.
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
migrate_image_protocol() {
    [[ "${KLUDGE_KEEP_IMAGE_PROTOCOL:-0}" == "1" ]] && return 0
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
        info "  keep halfblocks? set image_protocol in $CONFIG_FILE, or KLUDGE_KEEP_IMAGE_PROTOCOL=1"
    fi
}
migrate_image_protocol

# 3b. Smoke-test the freshly-installed binary. `--version` is a pure
# `println!` — no LanceDB / tokio / TUI bring-up — so a clean exit
# confirms the binary spawns end-to-end.
if version_out="$("$BIN_DIR/kludge" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/kludge --version\` did not run cleanly"
fi

# 4. Upgrade mode stops here — leave configs / examples / db alone.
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
    exit 0
fi

# 5. Seed config + db dirs.
mkdir -p "$CONFIG_DIR" "$DB_DIR"
ok "ensured $CONFIG_DIR and $DB_DIR exist"

if [[ -f "$CONFIG_FILE" ]]; then
    info "$CONFIG_FILE already exists — leaving it alone"
else
    cp "$DEFAULT_CONFIG" "$CONFIG_FILE"
    ok "wrote default config to $CONFIG_FILE"
fi

# 5b. Refresh sample dirs. These are reference snippets, not active
# config — kludge only reads $CONFIG_FILE and rules.toml — so we
# always overwrite to pick up new examples on subsequent install runs.
for pair in "${SAMPLE_DIRS[@]}"; do
    src_name="${pair%%:*}"
    dst_name="${pair##*:}"
    src_path="$REPO_ROOT/examples/$src_name"
    dst_path="$CONFIG_DIR/$dst_name"
    if [[ -d "$src_path" ]]; then
        rm -rf "$dst_path"
        mkdir -p "$dst_path"
        cp -R "$src_path"/. "$dst_path"/
        ok "refreshed $dst_path"
    fi
done

# 5c. Drop the top-level examples README in next to them so the user
# has an index right in the config dir.
if [[ -f "$EXAMPLES_INDEX_SRC" ]]; then
    cp "$EXAMPLES_INDEX_SRC" "$EXAMPLES_INDEX_DST"
    ok "wrote examples index to $EXAMPLES_INDEX_DST"
fi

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
  - Read the index:       cat $EXAMPLES_INDEX_DST
  - Edit your config:     \$EDITOR $CONFIG_FILE
  - Set up a real chat agent:
      cat $CONFIG_DIR/agents.example/README.md
      copy a snippet into $CONFIG_FILE, then \`!reload\` in the chat pane
  - Try a routing strategy:
      cat $CONFIG_DIR/routing.example/README.md
  - Add coder-loop rules:
      cat $CONFIG_DIR/rules.example/README.md
  - Configure repos for the Git tab:
      set [git] repos = [...] in $CONFIG_FILE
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

Layout under $CONFIG_DIR:
  config.toml          live config (loaded on every launch)
  rules.toml           optional — your user-level coder rules
  agents.example/      reference: chat-agent definitions
  routing.example/     reference: router modes + [routes] patterns
  rules.example/       reference: rules.toml shape (free-form + lints)
  examples.README.md   index of everything in *.example/
  db/                  embedded database (HTTP, transcripts, workspaces, …)
  run/                 server socket + pid (0700; \$XDG_RUNTIME_DIR/kludge
                       instead when your platform sets it)
  server.log           daemon stdout/stderr — first place to look if
                       \`kludge\` can't reach a server it just started

Uninstall: kludge server stop && rm $BIN_DIR/kludge
           (and $CONFIG_DIR if you want a clean slate)
EOF
