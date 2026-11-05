#!/usr/bin/env bash
# issei install script.
#
# Two install modes:
#
#   default   Full install — build (or reuse) the release binary, install
#             it, print the next steps. Nothing is seeded: settings live
#             in the database, ~/.config/issei/issei.db is created the
#             first time issei runs. Safe to re-run.
#
#   --upgrade Binary-only — install the binary and stop, without the
#             next-steps text. Pair with ISSEI_BIN when running from a
#             release tarball.
#
# Sources for the binary (checked in order):
#
#   1. $ISSEI_BIN            # explicit path; release tarballs set this to ./issei
#   2. target/release/issei  # output of `cargo build --release` (with SKIP_BUILD=1)
#   3. cargo build --release # falls through to a fresh build when neither applies
#
# Override targets:
#   PREFIX=/usr/local      ./scripts/install.sh   # install to /usr/local/bin
#   SKIP_BUILD=1           ./scripts/install.sh   # reuse existing target/release/issei
#   ISSEI_BIN=./issei      ./scripts/install.sh --upgrade   # release-tarball flow
#
# For the installer's own test of its rollback (never for an install):
#   ISSEI_INSTALL_POSTCHECK="list --json"   # run this instead of `doctor --apply` after the swap
#   ISSEI_INSTALL_FAIL_POSTCHECK=1          # and treat its result as a failure
#
# From a clone (the usual path for a private repo):
#   git clone https://github.com/dhishumb/issei.git && cd issei
#   ./scripts/install.sh            # first install
#   git pull && ./scripts/install.sh --upgrade
#
# Inside a release tarball:
#   tar xzf issei-0.1.0-aarch64-apple-darwin.tar.gz
#   cd issei-0.1.0-aarch64-apple-darwin
#   ISSEI_BIN=./issei ./scripts/install.sh           # full install for a new user
#   ISSEI_BIN=./issei ./scripts/install.sh --upgrade # binary-only for an existing user

set -euo pipefail

MODE="full"
for arg in "$@"; do
    case "$arg" in
        --upgrade) MODE="upgrade" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,35p' "$0" | sed 's/^# \{0,1\}//'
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
ISSEI_DIR="${ISSEI_HOME:-${XDG_CONFIG_HOME:-$HOME/.config}/issei}"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Locate or build the binary. Priority: ISSEI_BIN → existing
# target/release/issei (SKIP_BUILD=1) → fresh cargo build.
SOURCE_BIN=""
if [[ -n "${ISSEI_BIN:-}" ]]; then
    # Accept either the binary itself or a directory containing it, so
    # both `ISSEI_BIN=./issei` and `ISSEI_BIN=.` work from inside an
    # extracted release tarball.
    if [[ -d "$ISSEI_BIN" ]]; then
        if [[ ! -x "$ISSEI_BIN/issei" ]]; then
            warn "ISSEI_BIN=$ISSEI_BIN is a directory but has no issei binary in it"
            warn "(was the tarball extracted intact?)"
            exit 1
        fi
        SOURCE_BIN="$ISSEI_BIN/issei"
    elif [[ -x "$ISSEI_BIN" ]]; then
        SOURCE_BIN="$ISSEI_BIN"
    else
        warn "ISSEI_BIN=$ISSEI_BIN — not a directory or an executable file"
        exit 1
    fi
    info "using prebuilt binary at $SOURCE_BIN"
elif [[ -x "target/release/issei" && "${SKIP_BUILD:-0}" == "1" ]]; then
    SOURCE_BIN="target/release/issei"
    info "SKIP_BUILD=1 — reusing $SOURCE_BIN"
else
    if ! command -v cargo >/dev/null 2>&1; then
        warn "cargo not found on PATH — install Rust via https://rustup.rs"
        warn "or pass ISSEI_BIN=<path-to-issei> to skip the build step"
        exit 1
    fi
    info "building release binary (this can take a couple of minutes)…"
    cargo build --release
    SOURCE_BIN="target/release/issei"
    ok "built $SOURCE_BIN"
fi
if [[ ! -x "$SOURCE_BIN" ]]; then
    warn "binary not found at $SOURCE_BIN"
    exit 1
fi

# 2. Stage the new binary beside the old one. Nothing the user has is
# touched until the new build has proved itself (2a); an issei running
# from the old file keeps it either way (2b swaps by rename).
mkdir -p "$BIN_DIR"
NEW_BIN="$BIN_DIR/issei.new"
OLD_BIN="$BIN_DIR/issei"
PREV_BIN="$BIN_DIR/issei.prev"
install -m 755 "$SOURCE_BIN" "$NEW_BIN"

# Sign with the stable issei-codesign identity (made on the first
# install; one password prompt to trust it). The store's key is a
# Keychain item; even so, every build is a new binary to the Keychain
# (no team ID, so the item goes by cdhash), which asks once per build.
# See scripts/codesign-lib.sh.
# shellcheck source=codesign-lib.sh
source "$REPO_ROOT/scripts/codesign-lib.sh"
if ! sign_for_tcc "$NEW_BIN"; then
    warn "issei is not signed with a stable identity: the Keychain will ask"
    warn "(or refuse) each time a rebuilt issei opens the store."
fi

# 3. Smoke-test the staged binary. `--version` is a pure print — no
# store, no TUI — so a clean exit confirms it spawns.
if version_out="$("$NEW_BIN" --version 2>&1)"; then
    ok "smoke test: $version_out"
else
    warn "smoke test failed — \`$NEW_BIN --version\` did not run cleanly; nothing installed"
    rm -f "$NEW_BIN"
    exit 1
fi

# 2a. The new build proves itself before anything changes: it reads the
# store key (or makes a new store's) in the foreground, so a rebuilt
# binary's one Keychain prompt ("Always Allow") comes here; it dry-runs
# the store migration on a scratch copy and prints what the first open
# will do (encrypt, migrate the schema, keep issei.db.pre-<version>
# first); and it refuses while an issei of the old build has the store
# open (the TUI, a launch), so that one is never disturbed. On any of
# those the issei you have stays as it is and nothing is installed.
echo
info "the new build checks the store (a Keychain prompt may come now: Always Allow)…"
if ! "$NEW_BIN" store check 2>&1 | sed 's/^/    /'; then
    rm -f "$NEW_BIN"
    echo
    warn "nothing was installed: the issei you have is untouched and keeps running."
    warn "Fix what the check says (quit the TUI or let the launch finish, unlock"
    warn "the keychain, answer its prompt), then run the install again."
    exit 1
fi

# 2b. Swap by rename: the old file keeps its inode, so an issei running
# from it is untouched. It stays as issei.prev for the rollback below
# (and for you).
if [[ -e "$OLD_BIN" ]]; then
    mv -f "$OLD_BIN" "$PREV_BIN"
fi
mv -f "$NEW_BIN" "$OLD_BIN"
ok "installed $OLD_BIN"

# 3a. What the machine has for the work half: the local model servers
# (aalpaca, Ollama) asked, the ACP command (copilot --acp) looked up.
# On a machine with no local server the agent setting is pinned to acp
# so a start never waits on servers that are not there; an explicit
# setting is never changed. This is also the first open of the store by
# the new build: it keeps issei.db.pre-<version> (the last two stay)
# and migrates (a plaintext store is encrypted, the schema brought up).
# The 2.0 migration keeps the plaintext beside the encrypted store as
# issei.db.rollback-1x; `doctor` deletes it once it has passed. If this
# post-check fails, the previous binary goes back and, when the rollback
# copy is there, so does the plaintext (the encrypted store is kept as
# issei.db.failed-<version>): the user is where they started.
echo
postcheck() {
    if [[ -n "${ISSEI_INSTALL_POSTCHECK:-}" ]]; then
        # shellcheck disable=SC2086
        "$OLD_BIN" $ISSEI_INSTALL_POSTCHECK 2>&1 | sed 's/^/    /'
        [[ "${ISSEI_INSTALL_FAIL_POSTCHECK:-0}" != "1" ]]
    else
        "$OLD_BIN" doctor --apply 2>&1 | sed 's/^/    /'
    fi
}
if ! postcheck; then
    echo
    STORE="$ISSEI_DIR/issei.db"
    ROLLBACK="$ISSEI_DIR/issei.db.rollback-1x"
    FAILED="$ISSEI_DIR/issei.db.failed-${version_out#issei }"
    if [[ -e "$PREV_BIN" ]]; then
        mv -f "$OLD_BIN" "$NEW_BIN"
        mv -f "$PREV_BIN" "$OLD_BIN"
        warn "the new issei did not pass its check after opening the store (see above):"
        warn "the previous one is back at $OLD_BIN; the new one is kept at $NEW_BIN."
    else
        warn "issei did not pass its check after opening the store (see above)."
    fi
    if [[ -f "$ROLLBACK" ]]; then
        mv -f "$STORE" "$FAILED"
        for side in -wal -shm; do
            if [[ -e "$STORE$side" ]]; then mv -f "$STORE$side" "$FAILED$side"; fi
        done
        mv -f "$ROLLBACK" "$STORE"
        if [[ -e "$ROLLBACK-wal" ]]; then mv -f "$ROLLBACK-wal" "$STORE-wal"; fi
        rm -f "$ROLLBACK-shm"
        warn "The store is back to the plaintext it was ($STORE); the encrypted one the"
        warn "new issei made is kept at $FAILED."
        warn "Run \`$NEW_BIN store check\` to see what is wrong, then the install again."
    elif [[ -f "$STORE" ]] && ! head -c 15 "$STORE" | grep -q "SQLite format 3"; then
        warn "The store is encrypted (no plaintext copy was left to put back):"
        warn "run \`$NEW_BIN store check\` to see what is wrong, then the install again."
    fi
    exit 1
fi

# 3b. The one we installed has to be the one `issei` runs.
if resolved="$(command -v issei 2>/dev/null)" && [[ -n "$resolved" ]] \
    && ! [[ "$resolved" -ef "$BIN_DIR/issei" ]]; then
    echo
    warn "\`issei\` on your PATH is NOT the one just installed:"
    warn "    runs:      $resolved"
    warn "    installed: $BIN_DIR/issei"
    warn "Put $BIN_DIR earlier in PATH, or remove the other copy."
fi

path_hint() {
    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *)
            echo
            warn "$BIN_DIR is not on your PATH. Add it:"
            echo "    export PATH=\"$BIN_DIR:\$PATH\""
            ;;
    esac
}

# 4. Upgrade mode stops here.
if [[ "$MODE" == "upgrade" ]]; then
    path_hint
    echo
    bold "issei upgraded."
    echo "A running issei keeps its old binary until you quit and start it again"
    echo "(the previous binary stays at $PREV_BIN)."
    exit 0
fi

# 5. Nothing to seed: issei creates $ISSEI_DIR/issei.db on first run.

# 6. Tell the user what to do next.
echo
bold "issei installed."
path_hint
echo

cat <<EOF
Next steps:

  - Try it:               issei                     (the TUI)
  - Onboard a project:    issei add ~/src/my-repo   (or \`a\` in the TUI)
  - Launch headless:      issei launch <project> --env local --mode run
  - Check env hygiene:    issei lint
  - The agent for stories: issei doctor   (what is here; --apply pins work: agent)
  - Settings (editor, ports, timeouts): view 7 in the TUI

What it does: keeps local/dev/qa/prod env values for every app of every
project in one place, writes the chosen one as .env at launch (and puts
your original back on stop), and brings a set of apps up together —
if any of them fails to come up, none stay running.

Layout under $ISSEI_DIR (created on first run):
  issei.db             the store: settings, projects, apps, env values,
                       run history (SQLCipher, 0600; the key is in your login keychain)
  issei.db.pre-<ver>   the store as it was before a release first changed it (the last two)
  issei.db.rollback-1x the plaintext from before the 2.0 migration, until \`issei doctor\` has passed
  launch/<project>.json  last generated debug attach config
  logs/issei.log       the tool's own log (keys and counts only, never values)

Override the location with ISSEI_HOME=<dir>.

Uninstall: rm $BIN_DIR/issei   (and $ISSEI_DIR for a clean slate)
EOF
