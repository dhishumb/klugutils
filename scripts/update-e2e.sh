#!/usr/bin/env bash
# update-e2e.sh: `./klug update` end to end, from tag last-migrate (what
# every machine runs today, already on the new layout) to this checkout, on
# the real installers and real (debug) binaries, in a scratch world. This is
# the macOS rehearsal; on Linux it hands over to scripts/update-e2e-linux.sh
# (its own options: see its --help).
#
#   scripts/update-e2e.sh [--products issei,kludge,...] [--scenario a|b|both]
#                         [--log-dir DIR] [--keep-build] [--cef DIR]
#
# --products   which products (default: all seven), in klug's order
#              Issei, Kludge, Ermine, Yoink, Tatami, Ply, Pluck. Earwig is
#              not one of them: it is installed only where named, and tag
#              last-migrate does not know it; scenario A checks that the
#              update neither selects nor installs it
# --scenario   a: a migrated machine updated to this checkout; b: two
#              products never moved (their old folder real, no data/<t>):
#              update leaves them alone and does the rest; both (default)
# --log-dir    keep every klug and installer log there (default: inside the
#              scratch root, removed at the end)
# --keep-build keep this checkout's target/, dist/ and bundle/ (iterating);
#              without it they are removed at the end
# --cef        a CEF folder (cef_macos_<arch>, or a CEF_PATH holding
#              <version>/cef_macos_<arch>) for Ermine's two debug bundles
#              (default: $CEF_PATH). Without one Ermine is left out: its build
#              would download CEF
#
# What it does:
#   1. exports tag last-migrate into the scratch root (a git repo of its
#      own, so that klug reads its trees) and builds both trees' debug
#      binaries (the test keys work only in debug builds) with the cargo
#      cache only (CARGO_NET_OFFLINE); Kludge's ONNX Runtime comes from the
#      real ~/Library/Caches/ort.pyke.io, never downloaded;
#   2. per scenario, a scratch root /tmp/kue.XXXXXX/<a|b> (short: the
#      sockets' paths stay under 104 bytes) with HOME, XDG_RUNTIME_DIR,
#      KLUG_HOME, CARGO_INSTALL_ROOT (Yoink), a bin dir and an Applications
#      folder in it, KLUG_SCRATCH=1;
#   3. the before state, made by the tag's own `./klug setup <products>`
#      (its installers, its binaries, the new layout), with real data: an
#      Issei story; a Kludge collection and its server; an Ermine store
#      holding a session (no Ermine running: it would open a window); a
#      Yoink vault with a login; Tatami's config, keymap, state and profile
#      (no tatamid: it would manage the real desktop); a Ply session with a
#      live zsh under a scratch plyd; Pluck history (one item pinned) and
#      its daemon; and megabox's shape: ~/.ply a symlink to data/ply;
#   4. scenario A: this checkout's `./klug update --no-pull
#      --allow-unreleased` (KLUG_RESTART=yes), then: exit 0; every product
#      on this checkout's build; every datum read back through the product's
#      own command; the Ply shell alive under the same plyd (hot swap); no
#      old folder anywhere in the scratch HOME; `klug check` exit 0; a second
#      update changes nothing; `klug migrate` refuses with the pointer and
#      changes nothing;
#      scenario B: Issei and Yoink with their files moved back to their old
#      folders (no data/<t>), then the same update: both left alone with the
#      needs-you pointer, nothing installed for them, their old folders as
#      they were; Kludge updated; exit 0;
#   5. teardown (always, by trap): each scratch daemon stopped through its
#      own command on its scratch socket, any `db-key-<hash>` Keychain item
#      a run made deleted (never `db-key`), the scratch root removed, `ps`
#      shows no scratch process left; the user's live daemons (E2E_LIVE_PIDS,
#      default: every plyd, kludge, pluck, tatamid and ermine of this user
#      not started from /tmp) have the same PIDs and command lines; the
#      user's installed binaries and apps (~/.local/bin, /Applications) are
#      unchanged.
#
# Never a bare ply, never the user's sockets: every command runs with the
# scratch environment (exported before anything starts), the products' own
# commands by their scratch paths. No launchctl, no certificate, nothing in
# /Applications or the real ~/.cargo/bin, no window.
set -uo pipefail

WT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
if [[ "$(uname -s)" == Linux ]]; then exec "$WT/scripts/update-e2e-linux.sh" "$@"; fi
ORDER=(issei kludge ermine yoink tatami ply pluck)
TAG=last-migrate
START=$(date +%s)

# --- options ----------------------------------------------------------------
PRODUCTS_ARG="" SCENARIO="both" LOG_DIR="" KEEP_BUILD_DIRS=0 CEF="${CEF_PATH:-}"
while (($#)); do
    case "$1" in
        --products) PRODUCTS_ARG="${2:-}"; shift ;;
        --products=*) PRODUCTS_ARG="${1#*=}" ;;
        --scenario) SCENARIO="${2:-}"; shift ;;
        --scenario=*) SCENARIO="${1#*=}" ;;
        --log-dir) LOG_DIR="${2:-}"; shift ;;
        --log-dir=*) LOG_DIR="${1#*=}" ;;
        --keep-build) KEEP_BUILD_DIRS=1 ;;
        --cef) CEF="${2:-}"; shift ;;
        --cef=*) CEF="${1#*=}" ;;
        -h|--help) awk 'NR > 1 && /^set -uo/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "update-e2e: unknown argument $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$SCENARIO" in a|b|both) ;; *) echo "update-e2e: --scenario a|b|both" >&2; exit 2 ;; esac
[[ "$(uname -s)" == Darwin ]] || { echo "update-e2e: macOS only" >&2; exit 2; }

SEL=()
if [[ -n "$PRODUCTS_ARG" ]]; then
    IFS=', ' read -r -a want <<<"$PRODUCTS_ARG"
    for w in "${want[@]}"; do
        [[ " ${ORDER[*]} " == *" $w "* ]] || { echo "update-e2e: $w is not a product" >&2; exit 2; }
    done
    for p in "${ORDER[@]}"; do [[ " ${want[*]} " == *" $p "* ]] && SEL+=("$p"); done
else
    SEL=("${ORDER[@]}")
fi
if [[ " ${SEL[*]} " == *" ermine "* ]]; then
    if [[ -z "$CEF" || ! -d "$CEF" ]]; then
        echo "update-e2e: Ermine needs a CEF folder (--cef DIR or CEF_PATH): its build would download CEF; leaving Ermine out" >&2
        NS=(); for p in "${SEL[@]}"; do [[ "$p" != ermine ]] && NS+=("$p"); done; SEL=("${NS[@]}")
    fi
fi
((${#SEL[@]} > 0)) || { echo "update-e2e: no product selected" >&2; exit 2; }
sel() { [[ " ${SEL[*]} " == *" $1 "* ]]; }
# Scenario B's two products left on their old folders, and one that updates.
B_OLD=() B_NEW=()
for p in issei yoink; do sel "$p" && B_OLD+=("$p"); done
sel kludge && B_NEW+=(kludge)
if [[ "$SCENARIO" != a ]] && ((${#B_OLD[@]} < 2 || ${#B_NEW[@]} < 1)); then
    echo "update-e2e: scenario B needs issei, yoink and kludge (have ${SEL[*]})" >&2; exit 2
fi
git -C "$WT" rev-parse -q --verify "refs/tags/$TAG" >/dev/null || { echo "update-e2e: no tag $TAG in this repo" >&2; exit 2; }

# --- the user's live processes, binaries and apps ------------------------------
REAL_HOME="$(eval "cd ~$(id -un)" && pwd -P)"
REAL_CARGO_HOME="${CARGO_HOME:-$REAL_HOME/.cargo}"
REAL_RUSTUP_HOME="${RUSTUP_HOME:-$REAL_HOME/.rustup}"
ORT_CACHE="$REAL_HOME/Library/Caches/ort.pyke.io"
if [[ -z "${E2E_LIVE_PIDS:-}" ]]; then
    E2E_LIVE_PIDS="$(ps -x -U "$(id -u)" -o pid=,comm= | awk '
        $2 ~ /^\/(tmp|private\/tmp)\// { next }
        { n = $2; sub(/.*\//, "", n) }
        n == "plyd" || n == "kludge" || n == "kl" || n == "pluck" || n == "tatamid" || n == "ermine" { printf "%s ", $1 }')"
fi
read -r -a LIVE_PIDS <<<"$E2E_LIVE_PIDS"
live_now() { local p; for p in ${LIVE_PIDS[@]+"${LIVE_PIDS[@]}"}; do ps -o pid=,lstart=,command= -p "$p" 2>/dev/null || echo "$p (not running)"; done; }
user_state() {   # the user's installed binaries and apps: path, sha256, mtime
    local f
    for f in "$REAL_HOME"/.local/bin/{ply,plyd,ply-ai,kludge,issei,pluck,yoink,tatami,tatamid,ermine,ermine-cli} \
             /Applications/{Plyterm,Ermine,Pluck}.app/Contents/Info.plist \
             /Applications/{Plyterm,Ermine,Pluck}.app/Contents/MacOS/*; do
        if [[ -e "$f" ]]; then echo "$f $(shasum -a 256 <"$f" | cut -c1-16) $(stat -L -f %m "$f")"; else echo "$f absent"; fi
    done
    for f in "$REAL_HOME"/.klugutils/data/*; do [[ -e "$f" ]] && echo "data: ${f##*/}"; done
}
LIVE_BEFORE="$(live_now)"
USER_BEFORE="$(user_state)"
JQ="$(command -v jq || true)"
[[ -x "$JQ" ]] || { echo "update-e2e: needs jq" >&2; exit 2; }
command -v expect >/dev/null || { echo "update-e2e: needs expect(1)" >&2; exit 2; }
if sel kludge && [[ ! -d "$ORT_CACHE" ]]; then
    echo "update-e2e: no ONNX Runtime in $ORT_CACHE: Kludge's build would download it" >&2; exit 2
fi

# --- results ------------------------------------------------------------------
PASSED=0 FAILED=0 FAILS=()
ok()   { PASSED=$((PASSED + 1)); printf '  ok   %s\n' "$*"; }
bad()  { FAILED=$((FAILED + 1)); FAILS+=("[$SCEN] $*"); printf '  FAIL %s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }
show() { sed 's/^/       | /'; }
check() { local n="$1"; shift; if "$@" >/dev/null 2>&1; then ok "$n"; else bad "$n"; fi; }
eq() { if [[ "$2" == "$3" ]]; then ok "$1: $2"; else bad "$1: got '$2', want '$3'"; fi; }
wait_until() {   # wait_until <seconds> <command...>
    local secs="$1" i=0
    shift
    until "$@" >/dev/null 2>&1; do
        i=$((i + 1))
        ((i < secs * 10)) || return 1
        sleep 0.1
    done
}
SCEN="setup"

# --- the scratch top ------------------------------------------------------------
T="$(mktemp -d /tmp/kue.XXXXXX)" || exit 1
T="$(cd -P "$T" && pwd)"
case "$T" in /private/tmp/kue.*) ;; *) echo "update-e2e: odd scratch root $T" >&2; rm -rf "$T"; exit 2 ;; esac
LOGS="${LOG_DIR:-$T/logs}"
mkdir -p "$LOGS" "$T/tools" "$T/bh/Library/Caches"
LOGS="$(cd -P "$LOGS" && pwd)"
# cargo and rustc from the real toolchain, nothing else from ~/.cargo/bin
# (the user's yoink is there); git, jq, cmake and ninja by their paths.
for t in cargo rustc rustup rustdoc rustfmt cargo-clippy clippy-driver; do
    [[ -x "$REAL_CARGO_HOME/bin/$t" ]] && ln -s "$REAL_CARGO_HOME/bin/$t" "$T/tools/$t"
done
for t in cmake ninja jq git; do
    w="$(command -v "$t" || true)"
    [[ -n "$w" ]] && ln -s "$w" "$T/tools/$t"
done
# The builds' HOME: scratch, with the cached ONNX Runtime (read, never fetched).
[[ -d "$ORT_CACHE" ]] && ln -s "$ORT_CACHE" "$T/bh/Library/Caches/ort.pyke.io"

# Nothing of the caller's that could point a product at a real folder or
# socket (this shell may well run inside the user's Ply).
for v in $(compgen -e); do
    case "$v" in
        PLY|PLY_*|KLUDGE_*|PLUCK_*|ISSEI_*|TATAMI_*|YOINK_*|ERMINE_*|KLUG_*|DHISHUMB_*|XDG_*|ZDOTDIR|\
        PREFIX|BIN_DIR|APP_DIR|SIGN_IDENTITY|SKIP_BUILD|KEEP_BUILD|CARGO_TARGET_DIR|CARGO_INSTALL_ROOT|UV_PROJECT_ENVIRONMENT|CEF_PATH)
            unset "$v" ;;
    esac
done
export CARGO_HOME="$REAL_CARGO_HOME" RUSTUP_HOME="$REAL_RUSTUP_HOME" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export CARGO_NET_OFFLINE=true
export KLUG_SCRATCH=1 KEEP_BUILD=1 SHELL=/bin/zsh LANG="${LANG:-en_US.UTF-8}"
# Debug builds on the test keys: never the Keychain.
export ISSEI_TEST_KEY=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
export ISSEI_KLUDGE_COMMAND=issei-no-kludge-under-cargo
export PLUCK_TEST_KEY=abababababababababababababababababababababababababababababababab
export PLUCK_ISOLATED=1
export KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121
export YOINK_DEBUG=1
export YOINK_TEST_KEY=796f696e6b2d746573742d6b65792d6e6f742d612d7365637265742d21212121
export ERMINE_TEST_KEY=1f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a7988
export PATH="$T/tools:/usr/bin:/bin:/usr/sbin:/sbin"
OLD="$T/old"            # tag last-migrate, a git repo of its own
NEW="$WT"
# The closing check's restart question, answered for a script.
export KLUG_RESTART=yes
if sel ermine; then
    # A CEF_PATH (with <version>/) or the cef_macos_<arch> folder itself.
    export CEF_PATH="$CEF"
fi

# Which tree's builds the installers take (klug passes the environment on).
use_builds() {   # use_builds <tree>
    local P="$1/products"
    export ISSEI_BIN="$P/issei/target/debug/issei"
    export KLUDGE_BIN="$P/kludge/target/debug/kludge"
    export PLY_BIN="$P/ply/target/debug"
    export TATAMI_BIN="$P/tatami/target/debug"
    export PLUCK_BIN="$P/pluck/target/debug/pluck"
    export YOINK_BIN="$P/yoink/target/debug/yoink"
    if [[ "$1" == "$OLD" ]]; then export ERMINE_BUNDLE="$T/ermine-old"; else export ERMINE_BUNDLE="$T/ermine-new"; fi
}

# --- teardown -------------------------------------------------------------------
SHELL_PIDS=()
ACCOUNTS_FILE="$T/accounts"
: >"$ACCOUNTS_FILE"
account_of() { printf 'db-key-%s' "$(printf '%s' "$1" | shasum -a 256 | cut -c1-12)"; }
note_account() { [[ "$1" == db-key-* ]] && echo "$1" >>"$ACCOUNTS_FILE"; }
procs_under() { ps -axo pid=,command= | awk -v t="$1" 'index($0, t) > 0 && $2 !~ /(^|\/)(awk|grep|ps)$/'; }
scratch_procs() { procs_under "$T/"; }

stop_daemons() {   # the daemons of the scratch root whose env is exported now
    local b="$HOME/.local/bin" i
    [[ -x "$b/ply" && -S "$XDG_RUNTIME_DIR/ply/sock" ]] && "$b/ply" daemon stop --force >/dev/null 2>&1
    [[ -x "$b/pluck" ]] && "$b/pluck" daemon stop >/dev/null 2>&1
    [[ -x "$b/kludge" ]] && "$b/kludge" server stop </dev/null >/dev/null 2>&1
    for i in $(seq 1 100); do [[ -z "$(procs_under "$HOME/")" ]] && break; sleep 0.1; done
    return 0
}

teardown() {
    local rc=$? left p svc a now
    set +e
    trap - EXIT INT TERM
    SCEN="teardown"
    step "teardown"
    if [[ -n "${HOME:-}" && "$HOME" == "$T/"* ]]; then stop_daemons; fi
    left="$(scratch_procs)"
    if [[ -n "$left" ]]; then
        printf '%s\n' "$left" | show
        bad "scratch processes still ran after their own stop commands; stopping them"
        # shellcheck disable=SC2046
        kill $(printf '%s\n' "$left" | awk '{print $1}') 2>/dev/null
        sleep 1
    fi
    for p in ${SHELL_PIDS[@]+"${SHELL_PIDS[@]}"}; do
        if kill -0 "$p" 2>/dev/null && [[ "$(ps -o command= -p "$p")" == *zsh* ]]; then
            bad "the scratch zsh $p outlived its plyd; ending it"
            kill -HUP "$p" 2>/dev/null
        fi
    done
    for a in $(sort -u "$ACCOUNTS_FILE"); do
        [[ "$a" == db-key-* && "$a" != db-key ]] || continue
        for svc in dev.dhishumb.issei dev.dhishumb.kludge dev.dhishumb.ply dev.dhishumb.pluck dev.dhishumb.ermine dev.dhishumb.yoink; do
            if security find-generic-password -s "$svc" -a "$a" >/dev/null 2>&1; then
                bad "a Keychain item $svc / $a was made by a scratch run; deleting it"
                security delete-generic-password -s "$svc" -a "$a" >/dev/null 2>&1
            fi
        done
        if security find-generic-password -s dev.dhishumb.ermine -a "cookies-${a#db-key-}" >/dev/null 2>&1; then
            bad "a Keychain item dev.dhishumb.ermine / cookies-${a#db-key-} was made by a scratch run; deleting it"
            security delete-generic-password -s dev.dhishumb.ermine -a "cookies-${a#db-key-}" >/dev/null 2>&1
        fi
    done
    ok "Keychain: no item for any of $(sort -u "$ACCOUNTS_FILE" | wc -l | tr -d ' ') scratch accounts (db-key-<hash>; db-key never asked)"
    rm -rf "$T"
    [[ -n "$LOG_DIR" ]] && echo "  logs kept in $LOG_DIR"
    if ((KEEP_BUILD_DIRS == 0)); then
        for p in "$WT"/products/*/ "$WT/tools/klug/"; do
            rm -rf "${p}target" "${p}dist" "${p}bundle"
        done
        ok "removed every product's target/, dist/ and bundle/, and tools/klug/target"
    fi
    left="$(procs_under "$T")"
    if [[ -z "$left" ]]; then ok "ps: no process from $T is left"; else printf '%s\n' "$left" | show; bad "ps: processes from $T are left"; fi
    now="$(live_now)"
    printf '  the live processes before:\n'; printf '%s\n' "$LIVE_BEFORE" | show
    printf '  and after:\n'; printf '%s\n' "$now" | show
    if [[ "$now" == "$LIVE_BEFORE" ]]; then ok "the user's live processes: the same PIDs, start times and commands"; else bad "the user's live processes changed"; fi
    now="$(user_state)"
    if [[ "$now" == "$USER_BEFORE" ]]; then
        ok "the user's ~/.local/bin binaries, /Applications apps and data folders: unchanged ($(wc -l <<<"$USER_BEFORE" | tr -d ' ') entries)"
    else
        diff <(printf '%s\n' "$USER_BEFORE") <(printf '%s\n' "$now") | show
        bad "the user's binaries, apps or data folders changed"
    fi
    printf '\nupdate-e2e: %d passed, %d failed (%ss; products: %s)\n' "$PASSED" "$FAILED" "$(($(date +%s) - START))" "${SEL[*]}"
    for f in ${FAILS[@]+"${FAILS[@]}"}; do printf '  FAILED %s\n' "$f"; done
    if ((FAILED > 0 || rc != 0)); then exit 1; fi
    exit 0
}
trap teardown EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo "update-e2e: products ${SEL[*]}; scenario $SCENARIO; scratch $T; logs $LOGS"
printf 'the user'"'"'s live processes:\n'; printf '%s\n' "$LIVE_BEFORE" | show

# --- 1. the two trees and their builds ------------------------------------------
step "1. tag $TAG into $OLD, and both trees' debug builds (CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS, offline)"
mkdir -p "$OLD"
if git -C "$WT" archive "$TAG" | tar -x -C "$OLD" \
    && git -C "$OLD" init -q \
    && git -C "$OLD" add -A \
    && git -C "$OLD" -c user.name=update-e2e -c user.email=update-e2e@invalid commit -q -m "$TAG"; then
    ok "tag $TAG ($(git -C "$WT" rev-parse --short "$TAG")) exported; its trees: $(git -C "$OLD" rev-parse --short HEAD:products)"
else
    bad "export of tag $TAG"; exit 1
fi
build() {   # build <tree> <product> <cargo build args...>
    local tree="$1" p="$2" t0 log
    shift 2
    t0=$(date +%s)
    log="$LOGS/build-$p-$([[ "$tree" == "$OLD" ]] && echo old || echo new).log"
    if (cd "$tree/products/$p" && HOME="$T/bh" cargo build "$@") >"$log" 2>&1; then
        ok "$p ($([[ "$tree" == "$OLD" ]] && echo "$TAG" || echo this checkout)): cargo build $* ($(($(date +%s) - t0))s)"
    else
        tail -20 "$log" | show
        bad "$p: cargo build $* in $tree"
        exit 1
    fi
}
ermine_bundle() {   # ermine_bundle <tree> <dest>
    local t0 log
    t0=$(date +%s)
    log="$LOGS/build-ermine-$([[ "$1" == "$OLD" ]] && echo old || echo new).log"
    rm -rf "$1/products/ermine/bundle"
    if (cd "$1/products/ermine" && HOME="$T/bh" cargo xtask bundle) >"$log" 2>&1 \
        && mv "$1/products/ermine/bundle" "$2" && [[ -x "$2/Ermine.app/Contents/MacOS/ermine" ]]; then
        ok "ermine: cargo xtask bundle (debug) ($(($(date +%s) - t0))s), at $2"
    else
        tail -20 "$log" | show
        bad "ermine: cargo xtask bundle in $1"
        exit 1
    fi
}
for tree in "$OLD" "$NEW"; do
    sel issei && build "$tree" issei --locked
    sel kludge && build "$tree" kludge --locked -p kludge-core --bin kludge
    sel ermine && ermine_bundle "$tree" "$T/ermine-$([[ "$tree" == "$OLD" ]] && echo old || echo new)"
    sel yoink && build "$tree" yoink --locked -p yoink-desktop
    sel tatami && build "$tree" tatami --locked -p tatamid -p tatami
    sel ply && build "$tree" ply --locked --workspace
    sel pluck && build "$tree" pluck --locked
done
for t in "$OLD" "$NEW"; do
    if (cd "$t" && ./klug help) >"$LOGS/klug-build-$([[ "$t" == "$OLD" ]] && echo old || echo new).log" 2>&1; then
        ok "klug built in $t"
    else
        tail -10 "$LOGS/klug-build-$([[ "$t" == "$OLD" ]] && echo old || echo new).log" | show; bad "klug did not build in $t"; exit 1
    fi
done

# --- the scratch root of one scenario ----------------------------------------------
enter_scratch() {   # enter_scratch <a|b>
    R="$T/$1"
    mkdir -p "$R/h" "$R/r" "$R/tmp" "$R/orig"
    export HOME="$R/h"
    case "$HOME" in "$T"/*) ;; *) echo "update-e2e: HOME $HOME is not scratch" >&2; exit 2 ;; esac
    if [[ "$HOME" == "$REAL_HOME" || "$HOME" == "$REAL_HOME/"* ]]; then
        echo "update-e2e: refusing: HOME would be the real home" >&2; exit 2
    fi
    export XDG_RUNTIME_DIR="$R/r" KLUG_HOME="$HOME/.klugutils" PREFIX="$HOME/.local"
    export CARGO_INSTALL_ROOT="$HOME/.cargo" APP_DIR="$HOME/Applications" TMPDIR="$R/tmp/"
    export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$T/tools:/usr/bin:/bin:/usr/sbin:/sbin"
    chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
    mkdir -p "$PREFIX/bin" "$CARGO_INSTALL_ROOT/bin" "$APP_DIR"
    : >"$HOME/.zshrc"
    B="$PREFIX/bin"
    NEWD="$KLUG_HOME/data"
    SL="$LOGS/$1"
    mkdir -p "$SL"
    local d
    for d in "$HOME/.kludge" "$HOME/.ply" "$HOME/.pluck" "$HOME/.config/issei" "$HOME/.yoink" "$HOME/.ermine" \
             "$NEWD/kludge" "$NEWD/ply" "$NEWD/pluck" "$NEWD/issei" "$NEWD/ermine" "$NEWD/yoink"; do
        note_account "$(account_of "$d")"
    done
}

klug() {   # klug <tree> <log> <args...>: that tree's ./klug with the scratch env
    local tree="$1" log="$2"
    shift 2
    (cd "$tree" && ./klug "$@") </dev/null >"$log" 2>&1
}

bins_of() {
    case "$1" in
        issei) echo "$B/issei" ;;
        kludge) echo "$B/kludge" ;;
        ermine) echo "$B/ermine $B/ermine-cli $APP_DIR/Ermine.app/Contents/MacOS/ermine" ;;
        yoink) echo "$B/yoink" ;;
        tatami) echo "$B/tatami $B/tatamid" ;;
        ply) echo "$B/ply $B/plyd $B/ply-ai" ;;
        pluck) echo "$B/pluck" ;;
    esac
}
bin_sig() {   # path and sha256 of each installed binary
    local f
    for f in $(bins_of "$1"); do
        printf '%s %s\n' "$f" "$(shasum -a 256 <"$f" 2>/dev/null | cut -c1-16)"
    done
}

with_password() {   # Yoink reads its transfer password from the terminal (init).
    cat >"$R/pw.exp" <<'EXP'
set timeout 300
log_user 0
set out ""
spawn {*}$argv
expect {
    -re {[Pp]assword[^:\r\n]*: $} { send "$env(TEST_PW)\r"; exp_continue }
    -re {[^\r\n]*\r?\n} { append out $expect_out(0,string); exp_continue }
    eof { append out $expect_out(buffer) }
}
puts -nonewline $out
catch wait result
exit [lindex $result 3]
EXP
    TEST_PW="klug-test-password-1" expect "$R/pw.exp" "$@"
}

PLYD_PID="" SHELL_PID=""
ply_send() { "$B/ply" send "$1" "$2" >/dev/null; }
has_line() { [[ -f "$1" ]] && grep -qx "$2" "$1"; }
live_panes() { "$B/ply" daemon shells --json | grep -o "\"session\":\"$1\"" | wc -l | tr -d ' '; }
one_live_pane() { [[ "$(live_panes "$1")" == 1 ]]; }
# The executable and its first argument exactly (awk's own command line
# holds the path too, so a substring match would find awk).
pluck_pid() { ps -axo pid=,command= | awk -v a="$APP_DIR/Pluck.app/Contents/MacOS/pluck" '$2 == a && $3 == "daemon" {print $1}' | head -1; }
pluck_up() { [[ -n "$(pluck_pid)" ]]; }
STORY_TITLE="Update the products from last-migrate"
TATAMI_STATE='{"version":1,"saved_at":"2026-11-20T10:00:00Z","model":"tatami","monitors":[]}'
OLD_FOLDERS=(.kludge .config/issei .pluck .ermine .yoink .tatami .config/tatami .local/state/tatami)

# --- the before state: the tag's klug setup, then data ---------------------------
before_state() {   # before_state <products...>
    local ps=("$@") p out
    step "$SCEN: the tag's ./klug setup ${ps[*]} --no-pull --no-repair --allow-unreleased (its installers, its builds)"
    use_builds "$OLD"
    local t0=$SECONDS
    klug "$OLD" "$SL/setup-old.log" setup "${ps[@]}" --no-pull --no-repair --allow-unreleased
    local rc=$?
    grep -E '^==>|^  ok:|failed|^klug setup|stopped|created' "$SL/setup-old.log" | show
    eq "$SCEN: the tag's klug setup exit" "$rc" 0
    echo "       ($((SECONDS - t0))s)"
    for p in "${ps[@]}"; do
        check "$SCEN: $p installed by the tag's installer into data/$p" bash -c "[[ -d '$NEWD/$p' && -x '$(bins_of "$p" | cut -d' ' -f1)' ]]"
    done

    if [[ " ${ps[*]} " == *" issei "* ]]; then
        printf '%s\n\nIt should open from data/issei.\n' "$STORY_TITLE" >"$R/story.txt"
        if "$B/issei" story add UPD-1 --from-file "$R/story.txt" >"$SL/issei-story.log" 2>&1; then
            ok "issei: story UPD-1 in data/issei"
        else tail -10 "$SL/issei-story.log" | show; bad "issei: story add"; fi
    fi
    if [[ " ${ps[*]} " == *" kludge "* ]]; then
        if "$B/kludge" http import --curl "curl -X POST https://example.invalid/api/v1/items -d '{\"a\":1}'" \
            --collection upd </dev/null >"$SL/kludge-import.log" 2>&1 \
            && "$B/kludge" server start </dev/null >>"$SL/kludge-import.log" 2>&1 \
            && wait_until 15 test -S "$XDG_RUNTIME_DIR/kludge/server.sock"; then
            ok "kludge: collection upd; a server on the scratch socket"
        else tail -20 "$SL/kludge-import.log" | show; bad "kludge: collection or server"; fi
    fi
    if [[ " ${ps[*]} " == *" ermine "* ]]; then
        local e="$NEWD/ermine"
        mkdir -p "$e/sessions"
        printf '# update-e2e marker\n[tabs]\nshow = "always"\n' >>"$e/config.toml"
        printf 'current = 0\n\n[[tabs]]\nurl = "https://example.com/kept"\ntitle = "kept"\n' >"$e/sessions/keep.toml"
        if "$B/ermine" store unlock >"$SL/ermine-unlock.log" 2>&1 && [[ -s "$e/store.db" ]]; then
            ok "ermine: a store holding session keep in data/ermine (no Ermine running: a browser window)"
        else tail -10 "$SL/ermine-unlock.log" | show; bad "ermine: store unlock"; fi
    fi
    if [[ " ${ps[*]} " == *" yoink "* ]]; then
        printf 'name,url,username,password,note\ngithub,https://github.com,pat,s3cret-test,\n' >"$R/logins.csv"
        if with_password "$B/yoink" init >"$SL/yoink-init.log" 2>&1 \
            && "$B/yoink" import "$R/logins.csv" </dev/null >>"$SL/yoink-init.log" 2>&1 \
            && [[ -f "$NEWD/yoink/vault.db" ]]; then
            ok "yoink: a vault with an imported login in data/yoink"
        else tail -20 "$SL/yoink-init.log" | show; bad "yoink: init or import"; fi
        rm -f "$R/logins.csv"
    fi
    if [[ " ${ps[*]} " == *" tatami "* ]]; then
        local c="$NEWD/tatami/config" s="$NEWD/tatami/state"
        mkdir -p "$c/keymaps" "$s/profiles" "$s/desks" "$s/log"
        [[ -s "$c/config.toml" ]] || "$B/tatami" config-template >"$c/config.toml"
        printf '\n[keys]\npreset = "mine"\n' >>"$c/config.toml"
        printf 'extends = "tatami"\n[binds]\n"alt+z" = "fullscreen"\n' >"$c/keymaps/mine.toml"
        printf '%s\n' "$TATAMI_STATE" >"$s/state.json"
        printf '%s\n' "$TATAMI_STATE" >"$s/profiles/work.json"
        chmod -R go-rwx "$NEWD/tatami"
        cp "$s/state.json" "$R/orig/tatami-state.json"
        cp "$s/profiles/work.json" "$R/orig/tatami-work.json"
        ok "tatami: config.toml with keymap mine, state.json, profile work in data/tatami (no tatamid: it would manage the real desktop)"
    fi
    if [[ " ${ps[*]} " == *" ply "* ]]; then
        if [[ ! -S "$XDG_RUNTIME_DIR/ply/sock" ]]; then
            nohup "$B/plyd" >"$R/plyd.log" 2>&1 &
        fi
        if wait_until 10 test -S "$XDG_RUNTIME_DIR/ply/sock"; then
            "$B/ply" run upd --new --no-window --split right -- /bin/sleep 1 >/dev/null 2>&1
            sleep 1.5
            wait_until 10 one_live_pane upd
            PLYD_PID="$(ps -axo pid=,command= | awk -v b="$B/plyd" '$2 == b {print $1}' | head -1)"
            ply_send upd "printf 'PLY%s\\n' ONE > $R/o1"
            if wait_until 15 has_line "$R/o1" PLYONE; then
                SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
                SHELL_PIDS+=("$SHELL_PID")
                wait_until 10 test -s "$NEWD/ply/state.db"
                ok "ply: plyd $PLYD_PID serves zsh $SHELL_PID in session upd from data/ply"
            else
                bad "ply: the zsh in session upd did not answer"
            fi
        else
            tail -20 "$R/plyd.log" | show; bad "ply: the scratch plyd did not start"
        fi
        # megabox's shape: ~/.ply a symlink to data/ply.
        ln -s "$NEWD/ply" "$HOME/.ply"
        check "ply: ~/.ply -> data/ply (megabox's shape)" test -L "$HOME/.ply"
    fi
    if [[ " ${ps[*]} " == *" pluck "* ]]; then
        pluck_up || "$B/pluck" daemon start >"$SL/pluck-start.log" 2>&1
        wait_until 15 pluck_up
        printf 'update-item-one' | "$B/pluck" copy
        printf 'update-item-two' | "$B/pluck" copy
        printf 'update-item-three' | "$B/pluck" copy
        "$B/pluck" pin 2 >/dev/null
        out="$("$B/pluck" ls 2>&1)"
        if grep -q update-item-two <<<"$out"; then ok "pluck: daemon $(pluck_pid), 3 items (1 pinned) in data/pluck"; else printf '%s\n' "$out" | head -5 | show; bad "pluck: history"; fi
    fi
    for p in "${ps[@]}"; do bin_sig "$p" >"$R/orig/$p.bins"; done
}

# --- reading each product's data back ----------------------------------------------
reads_back() {   # reads_back <product>: its data, through its own commands, from data/<t>
    local p="$1" d="$NEWD/$1" out
    case "$p" in
        issei)
            out="$("$B/issei" store where --json 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "issei: store where root" "$("$JQ" -r .root <<<"$out" 2>/dev/null)" "$d"
            out="$("$B/issei" story show UPD-1 2>&1)"
            if grep -q "$STORY_TITLE" <<<"$out"; then ok "issei: story show UPD-1"; else printf '%s\n' "$out" | head -5 | show; bad "issei: story UPD-1 unreadable"; fi
            ;;
        kludge)
            out="$("$B/kludge" server status --json </dev/null 2>&1)"
            eq "kludge: the server's store folder" "$(dirname "$("$JQ" -r '.store.path // "/x/none"' <<<"$out" 2>/dev/null)")" "$d"
            out="$("$B/kludge" http ls --json </dev/null 2>&1)"
            if grep -q '"collection": "upd"' <<<"$out"; then ok "kludge: http ls --json lists collection upd"; else printf '%s\n' "$out" | head -5 | show; bad "kludge: collection upd unreadable"; fi
            ;;
        ermine)
            out="$("$B/ermine" store status --json 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "ermine: store status store" "$("$JQ" -r .store <<<"$out" 2>/dev/null)" "$d/store.db"
            eq "ermine: store status key" "$("$JQ" -r .key <<<"$out" 2>/dev/null)" ok
            eq "ermine: store status sessions" "$("$JQ" -r .sessions <<<"$out" 2>/dev/null)" 1
            check "ermine: config.toml kept" grep -q 'update-e2e marker' "$d/config.toml"
            ;;
        yoink)
            eq "yoink: yoink path" "$("$B/yoink" path </dev/null 2>&1)" "$d/vault.db"
            out="$("$B/yoink" store status --json </dev/null 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "yoink: store status key" "$("$JQ" -r .key <<<"$out" 2>/dev/null)" ok
            out="$("$B/yoink" ls --json </dev/null 2>&1)"
            if grep -q '"title":"github"' <<<"$out"; then ok "yoink: ls --json lists the login"; else printf '%s\n' "$out" | head -5 | show; bad "yoink: the vault did not open or list"; fi
            ;;
        tatami)
            out="$(env -u XDG_RUNTIME_DIR "$B/tatami" paths 2>&1)"
            eq "tatami paths: config" "$(sed -n 's/^config  *//p' <<<"$out")" "$d/config/config.toml"
            eq "tatami paths: state" "$(sed -n 's/^state  *//p' <<<"$out")" "$d/state"
            eq "tatami paths: socket" "$(sed -n 's/^socket  *//p' <<<"$out")" "$d/run/sock"
            [[ "$("$B/tatami" keymap mine 2>/dev/null | grep -c 'alt+z')" -ge 1 ]] && ok "tatami: keymap mine loads (alt+z)" || bad "tatami: keymap mine not found"
            check "tatami: state.json unchanged" cmp -s "$R/orig/tatami-state.json" "$d/state/state.json"
            check "tatami: profile work unchanged" cmp -s "$R/orig/tatami-work.json" "$d/state/profiles/work.json"
            ;;
        ply)
            out="$("$B/ply" store status --json 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "ply: store status state" "$("$JQ" -r .state <<<"$out" 2>/dev/null)" open
            eq "ply: store status db's folder" "$(dirname "$("$JQ" -r .db <<<"$out" 2>/dev/null)")" "$d"
            if "$B/ply" ls --json 2>/dev/null | grep -q '"name":"upd"'; then ok "ply: ply ls --json lists session upd"; else bad "ply: session upd missing from ply ls"; fi
            ;;
        pluck)
            out="$("$B/pluck" doctor --json 2>&1)"
            note_account "$("$JQ" -r '.store.account // empty' <<<"$out" 2>/dev/null)"
            eq "pluck: doctor data_dir" "$("$JQ" -r .data_dir <<<"$out" 2>/dev/null)" "$d"
            eq "pluck: the daemon's store is open" "$("$JQ" -r .daemon.store_open <<<"$out" 2>/dev/null)" true
            eq "pluck: pinned items" "$("$JQ" -r .daemon.pinned <<<"$out" 2>/dev/null)" 1
            out="$("$B/pluck" ls 2>&1)"
            if grep -q update-item-one <<<"$out" && grep -q update-item-two <<<"$out" && grep -q update-item-three <<<"$out"; then
                ok "pluck: pluck ls lists the three items"
            else printf '%s\n' "$out" | head -5 | show; bad "pluck: history missing"; fi
            ;;
    esac
}

on_new_build() {   # every binary of the product changed from the tag's install
    if diff <(bin_sig "$1") "$R/orig/$1.bins" >/dev/null; then
        bad "$1: still the tag's binaries"
    else
        ok "$1: on this checkout's build ($(bin_sig "$1" | awk '{print $2}' | tr '\n' ' '))"
    fi
}

ply_shell_alive() {   # the zsh from before still runs under the same plyd, and runs a command
    local tag="$1" n="$2"
    kill -0 "$PLYD_PID" 2>/dev/null && ok "ply: plyd $PLYD_PID is the same process" || bad "ply: plyd $PLYD_PID is gone"
    [[ "$(ps -o ppid= -p "$SHELL_PID" | tr -d ' ')" == "$PLYD_PID" ]] && ok "ply: zsh $SHELL_PID is alive under plyd $PLYD_PID" || bad "ply: zsh $SHELL_PID did not survive"
    rm -f "$R/o$n"
    ply_send upd "printf 'PLY%s\\n' $tag > $R/o$n"
    if wait_until 15 has_line "$R/o$n" "PLY$tag" || { ply_send upd "printf 'PLY%s\\n' $tag > $R/o$n"; wait_until 15 has_line "$R/o$n" "PLY$tag"; }; then
        ok "ply: zsh $SHELL_PID ran a command typed by the new ply (PLY$tag)"
    else
        bad "ply: zsh $SHELL_PID did not run a command"
    fi
}

no_old_folders() {
    local d
    for d in "${OLD_FOLDERS[@]}"; do
        check "no ~/$d" test ! -e "$HOME/$d"
    done
    if sel ply; then
        [[ -L "$HOME/.ply" && "$(readlink "$HOME/.ply")" == "$NEWD/ply" ]] && ok "ply: ~/.ply is still the symlink to data/ply" || bad "ply: ~/.ply is not the symlink to data/ply"
    else
        check "no ~/.ply" test ! -e "$HOME/.ply"
    fi
}

home_state() {   # what `klug migrate` must not change: the scratch HOME outside data/, and the binaries
    (cd "$HOME" && find . -path ./.klugutils/data -prune -o -path ./.klugutils/logs -prune -o -print | LC_ALL=C sort)
    local p
    for p in "${SEL[@]}"; do bin_sig "$p"; done
    stat -f '%m %z' "$KLUG_HOME/registry.db" 2>/dev/null
}

check_live() {
    local now
    now="$(live_now)"
    if [[ "$now" == "$LIVE_BEFORE" ]]; then ok "the user's live processes are the same: $(awk '{print $1}' <<<"$now" | tr '\n' ' ')"; else printf '%s\n' "$now" | show; bad "the user's live processes changed"; fi
}

end_scenario() {
    step "$SCEN: stop its daemons"
    stop_daemons
    local left
    left="$(procs_under "$R/")"
    if [[ -z "$left" ]]; then ok "no process from $R left"; else printf '%s\n' "$left" | show; bad "processes from $R still run"; fi
    check_live
}

ENDED="klug: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main."

# --- scenario A ------------------------------------------------------------------------------
if [[ "$SCENARIO" != b ]]; then
    SCEN="A"
    enter_scratch a
    before_state "${SEL[@]}"
    check_live

    step "A: this checkout's ./klug update --no-pull --allow-unreleased (KLUG_RESTART=yes)"
    use_builds "$NEW"
    t0=$SECONDS
    KLUG_RESTART=yes klug "$NEW" "$SL/update.log" update --no-pull --allow-unreleased
    rc=$?
    grep -E '^==>|^  ok:|failed|^klug update|stopped|needs you|repaired|left alone|swap|same pid' "$SL/update.log" | show
    eq "A: klug update exit" "$rc" 0
    echo "       ($((SECONDS - t0))s)"
    check "A: klug update: done" grep -q '^klug update: done' "$SL/update.log"
    check "A: no product left alone" bash -c "! grep -q 'left alone' '$SL/update.log'"
    check_live

    step "A: every product on this checkout's build, its data read back from data/<t>"
    (cd "$NEW" && ./klug status --json) </dev/null >"$SL/status.json" 2>/dev/null
    for p in "${SEL[@]}"; do
        on_new_build "$p"
        eq "$p: klug status" "$("$JQ" -r --arg t "$p" '.[] | select(.tenant == $t) | .state + " " + (.changed | tostring)' "$SL/status.json" 2>/dev/null)" "ok false"
        reads_back "$p"
    done
    if sel ply; then ply_shell_alive AFTER 2; fi

    # Earwig (klug.toml default_selected = false): a machine that never named
    # it has it neither selected nor installed, and the update ran nothing of it.
    step "A: earwig, never named here, is not selected and nothing of it is installed"
    eq "earwig: klug status (selected installed)" "$("$JQ" -r '.[] | select(.tenant == "earwig") | (.selected | tostring) + " " + (.installed | tostring)' "$SL/status.json" 2>/dev/null)" "false null"
    check "A: no earwig binary" bash -c "[[ ! -e '$B/earwig' && ! -e '$HOME/.local/bin/earwig' ]]"
    check "A: no data/earwig" test ! -e "$NEWD/earwig"
    check "A: the update planned nothing of earwig's" bash -c "! grep -qE '^ *[0-9]+\. earwig|cd products/earwig|earwig: capture' '$SL/update.log'"

    step "A: no old folder anywhere in the scratch HOME"
    no_old_folders

    step "A: ./klug check"
    klug "$NEW" "$SL/check.log" check
    rc=$?
    show <"$SL/check.log"
    eq "A: klug check exit" "$rc" 0

    step "A: a second ./klug update changes nothing"
    sigs="$(for p in "${SEL[@]}"; do bin_sig "$p"; done)"
    KLUG_RESTART=yes klug "$NEW" "$SL/update2.log" update --no-pull --allow-unreleased
    rc=$?
    grep -E 'nothing to do|^==>|^klug update' "$SL/update2.log" | show
    eq "A: the second klug update exit" "$rc" 0
    check "A: it says nothing to do" grep -q 'klug update: nothing to do' "$SL/update2.log"
    eq "A: the binaries" "$(for p in "${SEL[@]}"; do bin_sig "$p"; done)" "$sigs"
    if sel ply; then ply_shell_alive AGAIN 3; fi

    step "A: ./klug migrate refuses and changes nothing"
    before="$(home_state)"
    out="$(cd "$NEW" && ./klug migrate </dev/null 2>&1)"
    rc=$?
    eq "A: klug migrate exit" "$rc" 1
    eq "A: klug migrate says" "$out" "$ENDED"
    if [[ "$(home_state)" == "$before" ]]; then ok "A: the scratch HOME (outside data/) and every binary unchanged"; else diff <(printf '%s\n' "$before") <(home_state) | show; bad "A: klug migrate changed something"; fi
    end_scenario
fi

# --- scenario B ------------------------------------------------------------------------------
if [[ "$SCENARIO" != a ]]; then
    SCEN="B"
    enter_scratch b
    before_state "${B_OLD[@]}" "${B_NEW[@]}"
    step "B: ${B_OLD[*]} never moved: their files back in their old folders, no data/<t>"
    for p in "${B_OLD[@]}"; do
        case "$p" in
            issei) old="$HOME/.config/issei" ;;
            yoink) old="$HOME/.yoink" ;;
        esac
        mkdir -p "$(dirname "$old")"
        if mv "$NEWD/$p" "$old"; then ok "$p: data/$p is now ${old#"$HOME"/}"; else bad "$p: could not move data/$p back"; fi
        (cd "$old" && find . | LC_ALL=C sort) >"$R/orig/$p.tree"
    done

    step "B: this checkout's ./klug update --no-pull --allow-unreleased (KLUG_RESTART=yes)"
    use_builds "$NEW"
    KLUG_RESTART=yes klug "$NEW" "$SL/update.log" update --no-pull --allow-unreleased
    rc=$?
    grep -E '^==>|^  ok:|failed|^klug update|left alone|needs you|not run' "$SL/update.log" | show
    eq "B: klug update exit" "$rc" 0
    for p in "${B_OLD[@]}"; do
        check "B: $p: left alone with the pointer" grep -qF "needs you: $p: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main." "$SL/update.log"
        check "B: $p: not run, its files still in its old folder" grep -qE "^  $p +not run: its files are still in " "$SL/update.log"
        if diff <(bin_sig "$p") "$R/orig/$p.bins" >/dev/null; then ok "B: $p: nothing installed (the tag's binaries)"; else bad "B: $p: its binaries changed"; fi
        check "B: $p: no data/$p" test ! -e "$NEWD/$p"
        case "$p" in issei) old="$HOME/.config/issei" ;; yoink) old="$HOME/.yoink" ;; esac
        eq "B: $p: ${old#"$HOME"/} as it was" "$(cd "$old" && find . | LC_ALL=C sort | shasum | cut -c1-12)" "$(shasum <"$R/orig/$p.tree" | cut -c1-12)"
    done
    for p in "${B_NEW[@]}"; do
        on_new_build "$p"
        reads_back "$p"
    done
    klug "$NEW" "$SL/check.log" check
    rc=$?
    eq "B: klug check exit (the old folders named)" "$rc" 1
    for p in "${B_OLD[@]}"; do
        check "B: klug check: $p's fix is the pointer" grep -qF "fix: $p: moving files from the old folder ended with klugutils tag last-migrate." "$SL/check.log"
    done
    end_scenario
fi
