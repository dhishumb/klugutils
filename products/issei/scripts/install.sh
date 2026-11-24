#!/usr/bin/env bash
# issei install script.
#
# Three install modes:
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
#   --migrate Once per Mac, from klugutils (`klug migrate` runs it where
#             an install runs --upgrade): build, then move the store
#             folder ~/.config/issei to ~/.klugutils/data/issei (one
#             rename, no copy), install as --upgrade does, and prove the
#             store opens there with its key (`issei doctor --apply`).
#             On any failure the folder is renamed back, the previous
#             binary restored, and the exit is non-zero. Refused, with
#             nothing changed, when the store's Keychain account is not
#             `db-key` (a store under $XDG_CONFIG_HOME: its key is filed
#             under a hash of that folder and would not be found after
#             the move) or when ISSEI_HOME is set. Run again after a
#             success it moves nothing and installs as --upgrade does.
#
# Sources for the binary (checked in order):
#
#   1. $ISSEI_BIN            # explicit path; release tarballs set this to ./issei
#   2. target/release/issei  # output of `cargo build --release` (with SKIP_BUILD=1)
#   3. cargo build --release # falls through to a fresh build when neither applies
#
# Override targets:
#   PREFIX=/usr/local      ./scripts/install.sh   # install to /usr/local/bin
#   BIN_DIR=<dir>          ./scripts/install.sh   # install into <dir> (default $PREFIX/bin)
#   SKIP_BUILD=1           ./scripts/install.sh   # reuse existing target/release/issei
#   ISSEI_BIN=./issei      ./scripts/install.sh --upgrade   # release-tarball flow
#
# Signing (scripts/codesign-lib.sh): ISSEI_CODESIGN_CERT, else
# SIGN_IDENTITY, else klugutils-codesign when that identity exists, else
# issei-codesign (made on the first install). ISSEI_SKIP_CODESIGN=1 signs
# nothing.
#
# Linux: the same flow into ~/.local/bin, with no code signing (the store
# key is in the Secret Service, which has no per-binary access list; a
# rebuild reads it with no prompt). A Secret Service must be running
# (gnome-keyring, unlocked at login through PAM): without one the new
# build's store check says "no Secret Service (start gnome-keyring)" and
# nothing is installed. lsof is needed for the Run tab's debug mode
# (the install warns when it is missing).
#
# KLUG_SCRATCH=1 is an install into a scratch HOME (klugutils' tests):
# ad-hoc signing (-), no certificate made or used, nothing in launchd,
# and HOME, PREFIX / BIN_DIR, KLUG_HOME taken from the environment. It is
# refused when HOME is your real home.
#
# For the installer's own tests (never for an install):
#   ISSEI_INSTALL_POSTCHECK="list --json"   # run this instead of `doctor --apply` after the swap
#   ISSEI_INSTALL_FAIL_POSTCHECK=1          # and treat its result as a failure
#   KLUG_MIGRATE_FAIL_AFTER=rename|install  # --migrate fails on purpose after that step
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
        --migrate) MODE="migrate" ;;
        --full)    MODE="full" ;;
        -h|--help)
            sed -n '2,/^set -euo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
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
BIN_DIR="${BIN_DIR:-$PREFIX/bin}"
# Where the store is (db::store_root, through klug-paths): ISSEI_HOME,
# else ~/.klugutils/data/issei once it exists, else the old folder.
KLUG_ROOT="${KLUG_HOME:-$HOME/.klugutils}"
if [[ -n "${ISSEI_HOME:-}" ]]; then
    ISSEI_DIR="$ISSEI_HOME"
elif [[ -d "$KLUG_ROOT/data/issei" ]]; then
    ISSEI_DIR="$KLUG_ROOT/data/issei"
else
    ISSEI_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/issei"
fi

OS="$(uname -s)"
# Where the store key is kept, in words.
if [[ "$OS" == "Darwin" ]]; then
    KEYSTORE="login keychain"
else
    KEYSTORE="Secret Service"
fi

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# This uid's home from the password database, never $HOME.
passwd_home() {
    local user
    user="$(id -un)"
    if [[ "$OS" == "Darwin" ]]; then
        dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null | sed -n 's/^NFSHomeDirectory: //p'
    else
        getent passwd "$user" | cut -d: -f6
    fi
}

# A scratch install must never land in the real home.
if [[ "${KLUG_SCRATCH:-0}" == "1" ]]; then
    real_home="$(passwd_home)"
    if [[ -z "$real_home" ]] \
        || [[ "$(cd "$HOME" 2>/dev/null && pwd -P)" == "$(cd "$real_home" 2>/dev/null && pwd -P)" ]]; then
        warn "KLUG_SCRATCH=1 needs a scratch HOME, and HOME=$HOME is your real home (or it could not be told): nothing done"
        exit 1
    fi
    info "KLUG_SCRATCH=1: scratch install into HOME=$HOME (ad-hoc signing, nothing in launchd)"
fi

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

# 1a. --migrate: decide what moves, before anything changes. The new
# build says where the store is, where it was before klugutils and
# where it goes, with the Keychain account of each (`issei store where`:
# the same rule issei opens the store by, read from no Keychain).
MIGRATE_MOVE=0   # 1: rename LEGACY_DIR to NEW_DIR below
MOVED=0          # 1: the rename happened (undo it on a failure)
SWAPPED=0        # 1: the new binary is in place (restore the old one on a failure);
                 # 2: it was in place and is already rolled back
LEGACY_DIR=""
NEW_DIR=""

# The device a path is on (its nearest existing ancestor's). BSD stat
# takes -f; GNU stat's -f means the file system's status (whose %d is a
# count of free inodes), so Linux asks with -c.
device_of() {
    local p="$1"
    while [[ ! -e "$p" ]]; do p="$(dirname "$p")"; done
    if [[ "$OS" == "Darwin" ]]; then
        stat -f %d "$p"
    else
        stat -c %d "$p"
    fi
}

if [[ "$MODE" == "migrate" ]]; then
    echo
    info "--migrate: the store moves to ~/.klugutils/data/issei"
    if [[ -n "${ISSEI_HOME+x}" ]]; then
        warn "ISSEI_HOME is set ($ISSEI_HOME): the store lives where it names, and --migrate"
        warn "moves only the default folder. Nothing was changed. Unset it, or use --upgrade."
        exit 1
    fi
    if ! where_out="$("$SOURCE_BIN" store where 2>&1)"; then
        printf '%s\n' "$where_out" | sed 's/^/    /' >&2
        warn "this build cannot say where its store is (\`issei store where\`, 3.3.0 and later): nothing was changed"
        exit 1
    fi
    field() { printf '%s\n' "$where_out" | sed -n "s/^$1: //p" | head -1; }
    LEGACY_DIR="$(field legacy)"
    NEW_DIR="$(field new)"
    LEGACY_ACCOUNT="$(field legacy_account)"
    NEW_ACCOUNT="$(field new_account)"
    if [[ -z "$LEGACY_DIR" || -z "$NEW_DIR" ]]; then
        warn "no home to find the store under (legacy='$LEGACY_DIR', new='$NEW_DIR'): nothing was changed"
        exit 1
    fi
    legacy_has_data=0
    if [[ -L "$LEGACY_DIR" ]]; then
        warn "$LEGACY_DIR is a symlink: move the folder it points to by hand. Nothing was changed."
        exit 1
    elif [[ -d "$LEGACY_DIR" ]] && [[ -n "$(ls -A "$LEGACY_DIR" 2>/dev/null)" ]]; then
        legacy_has_data=1
    elif [[ -e "$LEGACY_DIR" && ! -d "$LEGACY_DIR" ]]; then
        warn "$LEGACY_DIR is not a folder. Nothing was changed."
        exit 1
    fi
    if [[ -d "$NEW_DIR" ]]; then
        if [[ "$legacy_has_data" == "1" ]]; then
            warn "both $LEGACY_DIR and $NEW_DIR hold a store: issei reads only the new one."
            warn "Nothing was changed. Keep the one you want (issei store export / import"
            warn "moves data between them) and remove the other, then run this again."
            exit 1
        fi
        ok "already moved: the store is in $NEW_DIR (installing as --upgrade does)"
    elif [[ "$legacy_has_data" == "0" ]]; then
        ok "no store at $LEGACY_DIR to move (installing as --upgrade does)"
    else
        # The key is filed by folder (db::key): db-key for the real
        # folder, old or new; a hash of the folder for any other. A store
        # whose key is under a hash (one under $XDG_CONFIG_HOME, or a run
        # with KLUG_HOME set) would look for it under another account
        # after the move and not open, so it is not moved. A scratch run
        # (KLUG_SCRATCH=1) is always hashed and its store is on the test
        # key (debug builds) or a scratch item; the check after the move
        # proves it either way.
        if [[ "${KLUG_SCRATCH:-0}" != "1" ]] \
            && [[ "$LEGACY_ACCOUNT" != "db-key" || "$NEW_ACCOUNT" != "db-key" ]]; then
            warn "refusing to move $LEGACY_DIR: its key is in the Keychain under account"
            warn "'$LEGACY_ACCOUNT', and in $NEW_DIR issei would look under '$NEW_ACCOUNT'."
            warn "Only the store in ~/.config/issei (account db-key, no XDG_CONFIG_HOME, no"
            warn "KLUG_HOME) moves this way. Nothing was changed. To move this one: issei store"
            warn "export <file>, then after an install issei store import <file> in the new place."
            exit 1
        fi
        if [[ "$(device_of "$LEGACY_DIR")" != "$(device_of "$NEW_DIR")" ]]; then
            warn "$LEGACY_DIR and $NEW_DIR are on different volumes: the move would be a"
            warn "copy, not one rename. Nothing was changed."
            exit 1
        fi
        MIGRATE_MOVE=1
        info "will move $LEGACY_DIR → $NEW_DIR (Keychain account $LEGACY_ACCOUNT → $NEW_ACCOUNT)"
    fi
fi

# 2. Stage the new binary beside the old one. Nothing the user has is
# touched until the new build has proved itself (2a); an issei running
# from the old file keeps it either way (2b swaps by rename).
mkdir -p "$BIN_DIR"
NEW_BIN="$BIN_DIR/issei.new"
OLD_BIN="$BIN_DIR/issei"
PREV_BIN="$BIN_DIR/issei.prev"
install -m 755 "$SOURCE_BIN" "$NEW_BIN"

# Sign with one stable identity: klugutils-codesign when it exists, else
# issei-codesign (made on the first install; one password prompt to
# trust it); ad-hoc for a KLUG_SCRATCH=1 install. The store's key is a
# Keychain item; even so, every build is a new binary to the Keychain
# (no team ID, so the item goes by cdhash), which asks once per build.
# See scripts/codesign-lib.sh.
if [[ "$OS" == "Darwin" ]]; then
    # shellcheck source=codesign-lib.sh
    source "$REPO_ROOT/scripts/codesign-lib.sh"
    if ! sign_for_tcc "$NEW_BIN"; then
        warn "issei is not signed with a stable identity: the Keychain will ask"
        warn "(or refuse) each time a rebuilt issei opens the store."
    fi
else
    info "$OS: no code signing (the store key is in the Secret Service, which has no per-binary access list)"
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
if [[ "$OS" == "Darwin" ]]; then
    info "the new build checks the store (a Keychain prompt may come now: Always Allow)…"
else
    info "the new build checks the store (its key in the Secret Service)…"
fi
if ! "$NEW_BIN" store check 2>&1 | sed 's/^/    /'; then
    rm -f "$NEW_BIN"
    echo
    warn "nothing was installed: the issei you have is untouched and keeps running."
    warn "Fix what the check says (quit the TUI or let the launch finish, unlock"
    warn "the $KEYSTORE, answer its prompt; on Linux start gnome-keyring), then run"
    warn "the install again."
    exit 1
fi

# --migrate's way back: the folder renamed back, the previous binary
# restored (the new one kept as issei.new), exit non-zero. Used for any
# failure once something has changed.
migrate_fail() {
    echo
    warn "--migrate failed: $1"
    if [[ "$SWAPPED" == "1" ]]; then
        if [[ -e "$PREV_BIN" ]]; then
            mv -f "$OLD_BIN" "$NEW_BIN"
            mv -f "$PREV_BIN" "$OLD_BIN"
            warn "the previous issei is back at $OLD_BIN; the new one is kept at $NEW_BIN."
        else
            mv -f "$OLD_BIN" "$NEW_BIN"
            warn "there was no issei before: the new one is kept at $NEW_BIN, not installed."
        fi
    elif [[ "$SWAPPED" == "0" ]]; then
        rm -f "$NEW_BIN"
    fi
    if [[ "$MOVED" == "1" ]]; then
        if [[ -e "$LEGACY_DIR" ]]; then
            warn "could not move the store back: $LEGACY_DIR exists again. It is still in"
            warn "$NEW_DIR; move it back by hand (mv \"$NEW_DIR\" \"$LEGACY_DIR\")."
            exit 1
        fi
        mkdir -p "$(dirname "$LEGACY_DIR")"
        mv "$NEW_DIR" "$LEGACY_DIR"
        warn "the store is back in $LEGACY_DIR, where the previous issei reads it."
    fi
    warn "Nothing else changed. Fix what is said above, then run --migrate again."
    exit 1
}

# 2a'. --migrate: the store moves now, after the new build has read it
# where it was. One rename on one volume: the folder keeps its files,
# modes and the key's account (db-key both sides).
if [[ "$MIGRATE_MOVE" == "1" ]]; then
    echo
    if [[ -e "$NEW_DIR" ]]; then
        rm -f "$NEW_BIN"
        warn "$NEW_DIR appeared while installing: nothing was moved."
        exit 1
    fi
    (umask 077 && mkdir -p "$(dirname "$NEW_DIR")")
    mv "$LEGACY_DIR" "$NEW_DIR"
    MOVED=1
    ISSEI_DIR="$NEW_DIR"
    ok "moved $LEGACY_DIR → $NEW_DIR"
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "rename" ]]; then
        migrate_fail "KLUG_MIGRATE_FAIL_AFTER=rename (a test's injected failure)"
    fi
fi

# 2b. Swap by rename: the old file keeps its inode, so an issei running
# from it is untouched. It stays as issei.prev for the rollback below
# (and for you).
if [[ -e "$OLD_BIN" ]]; then
    mv -f "$OLD_BIN" "$PREV_BIN"
fi
mv -f "$NEW_BIN" "$OLD_BIN"
SWAPPED=1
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
    if [[ "$MOVED" == "1" ]]; then
        # The binary is back already; only the folder is left to undo.
        SWAPPED=2
        migrate_fail "the new issei did not open the store in $NEW_DIR"
    fi
    exit 1
fi

# 3a'. --migrate: the store this issei opened is the moved one, and it
# opened with its key (doctor --apply above opens it, or fails).
if [[ "$MODE" == "migrate" ]]; then
    if [[ "$MOVED" == "1" || -d "$NEW_DIR" ]]; then
        root_now="$("$OLD_BIN" store where 2>/dev/null | sed -n 's/^root: //p' | head -1)"
        if [[ -z "$root_now" ]] \
            || [[ "$(cd "$root_now" 2>/dev/null && pwd -P)" != "$(cd "$NEW_DIR" 2>/dev/null && pwd -P)" ]]; then
            migrate_fail "the installed issei reads its store from '$root_now', not $NEW_DIR"
        fi
        if ! "$OLD_BIN" store unlock 2>&1 | sed 's/^/    /'; then
            migrate_fail "the store in $NEW_DIR does not open with its key"
        fi
        ok "the store opens from $NEW_DIR with its key"
    fi
    if [[ "${KLUG_MIGRATE_FAIL_AFTER:-}" == "install" ]]; then
        migrate_fail "KLUG_MIGRATE_FAIL_AFTER=install (a test's injected failure)"
    fi
fi

# 3a''. Linux: the Run tab's debug mode sees a debugger's port with lsof
# (launch::ports); macOS has it in /usr/sbin.
if [[ "$OS" != "Darwin" ]] && ! command -v lsof >/dev/null 2>&1; then
    echo
    warn "lsof is not installed: the Run tab's debug mode needs it to see a debugger"
    warn "listen (Arch: pacman -S lsof; Debian/Ubuntu: apt install lsof)."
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

# 4. Upgrade (and migrate) mode stops here.
if [[ "$MODE" == "upgrade" || "$MODE" == "migrate" ]]; then
    path_hint
    echo
    if [[ "$MODE" == "migrate" && "$MOVED" == "1" ]]; then
        bold "issei upgraded; its store is now in $NEW_DIR."
    else
        bold "issei upgraded."
    fi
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
                       run history (SQLCipher, 0600; the key is in your $KEYSTORE)
  issei.db.pre-<ver>   the store as it was before a release first changed it (the last two)
  issei.db.rollback-1x the plaintext from before the 2.0 migration, until \`issei doctor\` has passed
  launch/<project>.json  last generated debug attach config
  logs/issei.log       the tool's own log (keys and counts only, never values)

Override the location with ISSEI_HOME=<dir>.

Uninstall: rm $BIN_DIR/issei   (and $ISSEI_DIR for a clean slate)
EOF
