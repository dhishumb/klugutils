#!/usr/bin/env bash
# kludge install script
#
# Builds the release binary, installs it to ~/.local/bin (no sudo), and
# seeds ~/.kludge/{config.toml,db} if missing.
#
# Override targets:
#   PREFIX=/usr/local      ./scripts/install.sh   # install to /usr/local/bin
#   KLUDGE_CONFIG_DIR=...  ./scripts/install.sh   # use a different config dir
#   SKIP_BUILD=1           ./scripts/install.sh   # reuse existing target/release/kludge

set -euo pipefail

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

# 1. Sanity checks.
if ! command -v cargo >/dev/null 2>&1; then
    warn "cargo not found on PATH — install Rust via https://rustup.rs first."
    exit 1
fi
if [[ ! -f "$DEFAULT_CONFIG" ]]; then
    warn "default config missing at $DEFAULT_CONFIG — run from the repo root."
    exit 1
fi

# 2. Build release binary.
if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
    info "building release binary (this can take a couple of minutes)…"
    cargo build --release
    ok "built target/release/kludge"
else
    info "SKIP_BUILD=1 — reusing existing target/release/kludge"
fi
if [[ ! -x "target/release/kludge" ]]; then
    warn "target/release/kludge missing or not executable"
    exit 1
fi

# 3. Install binary.
mkdir -p "$BIN_DIR"
install -m 755 target/release/kludge "$BIN_DIR/kludge"
ok "installed $BIN_DIR/kludge"

# 3a. Smoke-test the freshly-installed binary. `--version` is a pure
# `println!` — no LanceDB / tokio / TUI bring-up — so a clean exit
# confirms the binary spawns end-to-end.
if version_out="$("$BIN_DIR/kludge" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$BIN_DIR/kludge --version\` did not run cleanly"
fi

# 4. Seed config + db dirs.
mkdir -p "$CONFIG_DIR" "$DB_DIR"
ok "ensured $CONFIG_DIR and $DB_DIR exist"

if [[ -f "$CONFIG_FILE" ]]; then
    info "$CONFIG_FILE already exists — leaving it alone"
else
    cp "$DEFAULT_CONFIG" "$CONFIG_FILE"
    ok "wrote default config to $CONFIG_FILE"
fi

# 4b. Refresh sample dirs. These are reference snippets, not active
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

# 4c. Drop the top-level examples README in next to them so the user
# has an index right in the config dir.
if [[ -f "$EXAMPLES_INDEX_SRC" ]]; then
    cp "$EXAMPLES_INDEX_SRC" "$EXAMPLES_INDEX_DST"
    ok "wrote examples index to $EXAMPLES_INDEX_DST"
fi

# 5. Tell the user what to do next.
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

  - Try it:               kludge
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

Layout under $CONFIG_DIR:
  config.toml          live config (loaded on every launch)
  rules.toml           optional — your user-level coder rules
  agents.example/      reference: chat-agent definitions
  routing.example/     reference: router modes + [routes] patterns
  rules.example/       reference: rules.toml shape (free-form + lints)
  examples.README.md   index of everything in *.example/
  db/                  embedded database (HTTP, transcripts, workspaces, …)

Uninstall: rm $BIN_DIR/kludge   (and $CONFIG_DIR if you want a clean slate)
EOF
