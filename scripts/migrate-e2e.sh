#!/usr/bin/env bash
# migrate-e2e.sh: `klug migrate` end to end in a scratch HOME, on the real
# installers and real (debug) binaries (docs/plans/klug-migrate.md, wave 4).
# This is the macOS rehearsal; on Linux it hands over to
# scripts/migrate-e2e-linux.sh (its own options: see its --help).
#
#   scripts/migrate-e2e.sh [--products issei,kludge,...] [--scenario a|b|both]
#                          [--log-dir DIR] [--keep-build]
#
# --products   which products to lay out and migrate (default: every product
#              whose scripts/install.sh has a --migrate), in klug's order
#              Issei, Kludge, Ermine, Yoink, Tatami, Ply, Pluck
# --scenario   a (a clean migrate), b (a failure at the 4th product, then a
#              second run), or both (the default)
# --log-dir    keep every klug and installer log there (default: inside the
#              scratch root, removed at the end)
# --keep-build keep each product's target/, dist/ and bundle/ (iterating);
#              without it they are removed at the end
#
# What it does:
#   1. builds each product's debug binaries once (the test keys work only in
#      debug builds); klug's preflight builds its release builds itself, kept
#      across the runs (KEEP_BUILD=1) and removed with the rest at the end;
#   2. per scenario, a fresh scratch root /tmp/kme.XXXXXX/<a|b> (short: the
#      sockets' paths stay under 104 bytes) with HOME, XDG_RUNTIME_DIR,
#      KLUG_HOME, CARGO_INSTALL_ROOT (Yoink), a bin dir and an Applications
#      folder in it, KLUG_SCRATCH=1, the real CARGO_HOME and RUSTUP_HOME;
#   3. the old layout, made by the new binaries while data/<t> is absent,
#      with real data: an Issei story; a Kludge collection, models/ and slm/
#      build output, and a server; an Ermine store holding a session (no
#      Ermine running: it would open a browser window); a Yoink 2.0 vault (vault.db +
#      vault.key, made by `yoink init` on the test key) with an imported login;
#      Tatami's state.json, a profile, a keymap and its plist; a Ply session
#      with a live zsh in a scratch plyd; Pluck history (one item pinned);
#      the recovery recipient (Issei's test fixture, a public key nobody
#      holds the secret half of);
#   4. scenario A: `./klug migrate --allow-untagged`, then the checks;
#      scenario B: the same with KLUG_MIGRATE_FAIL_AT=<the 4th product> and
#      KLUG_MIGRATE_FAIL_AFTER=rename, its checks, a second run, and A's
#      checks;
#   5. per scenario, once its daemons are stopped: `klug cleanup --dry-run`
#      (lists, changes nothing), then `klug cleanup --all` (removes the
#      backups and any old-folder link, leaves the Keychain alone) and
#      `klug verify` again;
#   6. teardown (always, by trap): each scratch daemon is stopped through
#      its own command on its scratch socket, any `db-key-<hash>` Keychain
#      item a run made is deleted (never `db-key`), the scratch root goes,
#      and `ps` shows no scratch process is left.
#
# Never a bare ply, never the user's sockets: every command runs with the
# scratch environment (exported before anything starts), the products' own
# commands by their scratch paths. The user's live daemons (E2E_LIVE_PIDS,
# default the home Mac's plyd, Kludge server, Pluck daemon and tatamid) must
# have the same PIDs and command lines at the end. No launchctl, no
# certificate, nothing in /Applications or the real ~/.cargo/bin.
set -uo pipefail

WT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
# Linux has its own rehearsal (docs/plans/linux-wave-1.md, Design 9).
if [[ "$(uname -s)" == Linux ]]; then exec "$WT/scripts/migrate-e2e-linux.sh" "$@"; fi
ORDER=(issei kludge ermine yoink tatami ply pluck)
START=$(date +%s)

# --- options ----------------------------------------------------------------
PRODUCTS_ARG="" SCENARIO="both" LOG_DIR="" KEEP_BUILD_DIRS=0
while (($#)); do
    case "$1" in
        --products) PRODUCTS_ARG="${2:-}"; shift ;;
        --products=*) PRODUCTS_ARG="${1#*=}" ;;
        --scenario) SCENARIO="${2:-}"; shift ;;
        --scenario=*) SCENARIO="${1#*=}" ;;
        --log-dir) LOG_DIR="${2:-}"; shift ;;
        --log-dir=*) LOG_DIR="${1#*=}" ;;
        --keep-build) KEEP_BUILD_DIRS=1 ;;
        -h|--help) awk 'NR > 1 && /^set -uo/ { exit } NR > 1' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "migrate-e2e: unknown argument $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done
case "$SCENARIO" in a|b|both) ;; *) echo "migrate-e2e: --scenario a|b|both" >&2; exit 2 ;; esac

has_migrate() { grep -q -- '--migrate)' "$WT/products/$1/scripts/install.sh" 2>/dev/null; }
SETUP_KNOWN=" issei kludge ermine yoink tatami ply pluck "
SEL=()
if [[ -n "$PRODUCTS_ARG" ]]; then
    IFS=', ' read -r -a want <<<"$PRODUCTS_ARG"
    for w in "${want[@]}"; do
        [[ " ${ORDER[*]} " == *" $w "* ]] || { echo "migrate-e2e: $w is not a product" >&2; exit 2; }
        has_migrate "$w" || { echo "migrate-e2e: products/$w/scripts/install.sh has no --migrate" >&2; exit 2; }
    done
    for p in "${ORDER[@]}"; do [[ " ${want[*]} " == *" $p "* ]] && SEL+=("$p"); done
else
    for p in "${ORDER[@]}"; do has_migrate "$p" && SEL+=("$p"); done
fi
for p in "${SEL[@]}"; do
    [[ "$SETUP_KNOWN" == *" $p "* ]] || { echo "migrate-e2e: no old-layout setup for $p in this script yet" >&2; exit 2; }
done
((${#SEL[@]} > 0)) || { echo "migrate-e2e: no product selected" >&2; exit 2; }
sel() { [[ " ${SEL[*]} " == *" $1 "* ]]; }
FOURTH="${SEL[3]:-}"
if [[ "$SCENARIO" != a && -z "$FOURTH" ]]; then
    echo "migrate-e2e: scenario B needs at least four products (have ${SEL[*]})" >&2; exit 2
fi

# --- the user's live processes and the real home -----------------------------
read -r -a LIVE_PIDS <<<"${E2E_LIVE_PIDS:-47053 29586 48873 78093}"
live_now() { local p; for p in "${LIVE_PIDS[@]}"; do ps -o pid=,command= -p "$p" 2>/dev/null || echo "$p (not running)"; done; }
LIVE_BEFORE="$(live_now)"
REAL_HOME="$(eval "cd ~$(id -un)" && pwd -P)"
REAL_CARGO_HOME="${CARGO_HOME:-$REAL_HOME/.cargo}"
REAL_RUSTUP_HOME="${RUSTUP_HOME:-$REAL_HOME/.rustup}"
JQ="$(command -v jq || true)"
[[ -x "$JQ" ]] || { echo "migrate-e2e: needs jq" >&2; exit 2; }
command -v expect >/dev/null || { echo "migrate-e2e: needs expect(1)" >&2; exit 2; }
[[ "$(uname -s)" == Darwin ]] || { echo "migrate-e2e: macOS only" >&2; exit 2; }

# --- results ------------------------------------------------------------------
PASSED=0 FAILED=0 FAILS=()
ok()   { PASSED=$((PASSED + 1)); printf '  ok   %s\n' "$*"; }
bad()  { FAILED=$((FAILED + 1)); FAILS+=("[$SCEN] $*"); printf '  FAIL %s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }
show() { sed 's/^/       | /'; }
# check <name> <command...>: ok when the command exits 0.
check() { local n="$1"; shift; if "$@" >/dev/null 2>&1; then ok "$n"; else bad "$n"; fi; }
# eq <name> <got> <want>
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
T="$(mktemp -d /tmp/kme.XXXXXX)" || exit 1
T="$(cd -P "$T" && pwd)"
case "$T" in /private/tmp/kme.*) ;; *) echo "migrate-e2e: odd scratch root $T" >&2; rm -rf "$T"; exit 2 ;; esac
LOGS="${LOG_DIR:-$T/logs}"
mkdir -p "$LOGS" "$T/tools"
LOGS="$(cd -P "$LOGS" && pwd)"
# cargo and rustc from the real toolchain, nothing else from ~/.cargo/bin
# (the user's yoink is there).
for t in cargo rustc rustup rustdoc rustfmt cargo-clippy clippy-driver; do
    [[ -x "$REAL_CARGO_HOME/bin/$t" ]] && ln -s "$REAL_CARGO_HOME/bin/$t" "$T/tools/$t"
done
# Ermine's CEF build (cef-dll-sys) runs cmake and ninja.
for t in cmake ninja; do
    w="$(command -v "$t" || true)"
    [[ -n "$w" ]] && ln -s "$w" "$T/tools/$t"
done

# Nothing of the caller's that could point a product at a real folder or
# socket (this shell may well run inside the user's Ply).
for v in $(compgen -e); do
    case "$v" in
        PLY|PLY_*|KLUDGE_*|PLUCK_*|ISSEI_*|TATAMI_*|YOINK_*|ERMINE_*|KLUG_*|DHISHUMB_*|XDG_*|ZDOTDIR|\
        PREFIX|BIN_DIR|APP_DIR|SIGN_IDENTITY|SKIP_BUILD|KEEP_BUILD|CARGO_TARGET_DIR|CARGO_INSTALL_ROOT|UV_PROJECT_ENVIRONMENT)
            unset "$v" ;;
    esac
done
export CARGO_HOME="$REAL_CARGO_HOME" RUSTUP_HOME="$REAL_RUSTUP_HOME" CARGO_BUILD_JOBS=4
export KLUG_SCRATCH=1 KEEP_BUILD=1 SHELL=/bin/zsh LANG="${LANG:-en_US.UTF-8}"
# Debug builds on the test keys: never the Keychain.
export ISSEI_TEST_KEY=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
export ISSEI_KLUDGE_COMMAND=issei-no-kludge-under-cargo
export PLUCK_TEST_KEY=abababababababababababababababababababababababababababababababab
export PLUCK_ISOLATED=1
export KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121
export YOINK_DEBUG=1
# Yoink 2.0's vault key in debug builds (scratch accounts only).
export YOINK_TEST_KEY=796f696e6b2d746573742d6b65792d6e6f742d612d7365637265742d21212121
# The installers install these builds (klug passes the environment on).
P="$WT/products"
export ISSEI_BIN="$P/issei/target/debug/issei"
export KLUDGE_BIN="$P/kludge/target/debug/kludge"
export PLY_BIN="$P/ply/target/debug"
export TATAMI_BIN="$P/tatami/target/debug"
export PLUCK_BIN="$P/pluck/target/debug/pluck"
export YOINK_BIN="$P/yoink/target/debug/yoink"
# Ermine's installer takes a whole bundle: a debug one, kept out of bundle/
# (klug's preflight builds its release bundle there).
export ERMINE_BUNDLE="$T/ermine-bundle"
export ERMINE_TEST_KEY=1f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a79881f2e3d4c5b6a7988
export PATH="$T/tools:/usr/bin:/bin:/usr/sbin:/sbin"

# --- teardown -------------------------------------------------------------------
SHELL_PIDS=()      # every zsh a scratch plyd started (ours)
ACCOUNTS_FILE="$T/accounts"
: >"$ACCOUNTS_FILE"
account_of() { printf 'db-key-%s' "$(printf '%s' "$1" | shasum -a 256 | cut -c1-12)"; }
note_account() { [[ "$1" == db-key-* ]] && echo "$1" >>"$ACCOUNTS_FILE"; }
# Processes whose command line names a folder (this script's own ps, awk
# and grep left out).
procs_under() { ps -axo pid=,command= | awk -v t="$1" 'index($0, t) > 0 && $2 !~ /(^|\/)(awk|grep|ps)$/'; }
scratch_procs() { procs_under "$T/"; }

# Stops the daemons of the scratch root whose env is exported now.
stop_daemons() {
    local b="$HOME/.local/bin"
    [[ -x "$b/ply" && -S "$XDG_RUNTIME_DIR/ply/sock" ]] && "$b/ply" daemon stop --force >/dev/null 2>&1
    [[ -x "$b/pluck" ]] && "$b/pluck" daemon stop >/dev/null 2>&1
    [[ -x "$b/kludge" ]] && "$b/kludge" server stop </dev/null >/dev/null 2>&1
    local i
    for i in $(seq 1 100); do [[ -z "$(procs_under "$HOME/")" ]] && break; sleep 0.1; done
    return 0
}

teardown() {
    local rc=$? left p svc a
    set +e
    trap - EXIT INT TERM
    SCEN="teardown"
    step "teardown"
    if [[ -n "${HOME:-}" && "$HOME" == "$T/"* ]]; then stop_daemons; fi
    left="$(scratch_procs)"
    if [[ -n "$left" ]]; then
        # Started from the scratch root by this run (only those).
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
    # Keychain: the scratch accounts this run used or could have used.
    for a in $(sort -u "$ACCOUNTS_FILE"); do
        [[ "$a" == db-key-* && "$a" != db-key ]] || continue
        for svc in dev.dhishumb.issei dev.dhishumb.kludge dev.dhishumb.ply dev.dhishumb.pluck dev.dhishumb.ermine dev.dhishumb.yoink; do
            if security find-generic-password -s "$svc" -a "$a" >/dev/null 2>&1; then
                bad "a Keychain item $svc / $a was made by a scratch run; deleting it"
                security delete-generic-password -s "$svc" -a "$a" >/dev/null 2>&1
            fi
        done
        # Ermine's cookie key: cookies-<the same hash>.
        if security find-generic-password -s dev.dhishumb.ermine -a "cookies-${a#db-key-}" >/dev/null 2>&1; then
            bad "a Keychain item dev.dhishumb.ermine / cookies-${a#db-key-} was made by a scratch run; deleting it"
            security delete-generic-password -s dev.dhishumb.ermine -a "cookies-${a#db-key-}" >/dev/null 2>&1
        fi
    done
    ok "Keychain: no item for any of $(sort -u "$ACCOUNTS_FILE" | wc -l | tr -d ' ') scratch accounts (db-key-<hash>; db-key never asked)"
    rm -rf "$T"
    if [[ -n "$LOG_DIR" ]]; then echo "  logs kept in $LOG_DIR"; fi
    if ((KEEP_BUILD_DIRS == 0)); then
        for p in "$WT"/products/*/ "$WT/tools/klug/"; do
            rm -rf "${p}target" "${p}dist" "${p}bundle"
        done
        ok "removed every product's target/, dist/ and bundle/, and tools/klug/target"
    fi
    left="$(procs_under "$T")"
    if [[ -z "$left" ]]; then ok "ps: no process from $T is left"; else printf '%s\n' "$left" | show; bad "ps: processes from $T are left"; fi
    local now
    now="$(live_now)"
    printf '  the live processes before:\n'; printf '%s\n' "$LIVE_BEFORE" | show
    printf '  and after:\n'; printf '%s\n' "$now" | show
    if [[ "$now" == "$LIVE_BEFORE" ]]; then ok "the user's live processes: the same PIDs and commands"; else bad "the user's live processes changed"; fi
    printf '\nmigrate-e2e: %d passed, %d failed (%ss; products: %s)\n' "$PASSED" "$FAILED" "$(($(date +%s) - START))" "${SEL[*]}"
    for f in ${FAILS[@]+"${FAILS[@]}"}; do printf '  FAILED %s\n' "$f"; done
    if ((FAILED > 0 || rc != 0)); then exit 1; fi
    exit 0
}
trap teardown EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo "migrate-e2e: products ${SEL[*]}; scenario $SCENARIO; scratch $T; logs $LOGS"
printf 'the user'"'"'s live processes:\n'; printf '%s\n' "$LIVE_BEFORE" | show

# --- 1. build ----------------------------------------------------------------------
step "1. build the debug binaries (CARGO_BUILD_JOBS=4)"
build() {   # build <product> <cargo build args...>
    local p="$1" t0
    shift
    t0=$(date +%s)
    if (cd "$P/$p" && HOME="$T/bh" cargo build "$@") >"$LOGS/build-$p.log" 2>&1; then
        ok "$p: cargo build $* ($(($(date +%s) - t0))s)"
    else
        tail -20 "$LOGS/build-$p.log" | show
        bad "$p: cargo build $*"
        exit 1
    fi
}
mkdir -p "$T/bh"
sel issei && build issei --locked
sel kludge && build kludge --locked -p kludge-core --bin kludge
if sel ermine; then
    t0=$(date +%s)
    if (cd "$P/ermine" && HOME="$T/bh" cargo xtask bundle) >"$LOGS/build-ermine.log" 2>&1 \
        && mv "$P/ermine/bundle" "$ERMINE_BUNDLE" && [[ -x "$ERMINE_BUNDLE/Ermine.app/Contents/MacOS/ermine" ]]; then
        ok "ermine: cargo xtask bundle (debug) ($(($(date +%s) - t0))s), moved to $ERMINE_BUNDLE"
    else
        tail -20 "$LOGS/build-ermine.log" | show
        bad "ermine: cargo xtask bundle"
        exit 1
    fi
fi
sel yoink && build yoink --locked -p yoink-desktop
sel tatami && build tatami --locked -p tatamid -p tatami
sel ply && build ply --locked --workspace
sel pluck && build pluck --locked

# --- the scratch root of one scenario ----------------------------------------------
enter_scratch() {   # enter_scratch <a|b>
    R="$T/$1"
    mkdir -p "$R/h" "$R/r" "$R/tmp" "$R/orig"
    export HOME="$R/h"
    case "$HOME" in "$T"/*) ;; *) echo "migrate-e2e: HOME $HOME is not scratch" >&2; exit 2 ;; esac
    if [[ "$HOME" == "$REAL_HOME" || "$HOME" == "$REAL_HOME/"* ]]; then
        echo "migrate-e2e: refusing: HOME would be the real home" >&2; exit 2
    fi
    export XDG_RUNTIME_DIR="$R/r" KLUG_HOME="$HOME/.klugutils" PREFIX="$HOME/.local"
    export CARGO_INSTALL_ROOT="$HOME/.cargo" APP_DIR="$HOME/Applications" TMPDIR="$R/tmp/"
    export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$T/tools:/usr/bin:/bin:/usr/sbin:/sbin"
    chmod 700 "$HOME" "$XDG_RUNTIME_DIR"
    mkdir -p "$PREFIX/bin" "$CARGO_INSTALL_ROOT/bin" "$APP_DIR"
    : >"$HOME/.zshrc"   # no zsh-newuser-install prompt in a pane
    B="$PREFIX/bin"
    NEWD="$KLUG_HOME/data"
    SL="$LOGS/$1"
    mkdir -p "$SL"
}

# The binaries a product installs (klug.toml), followed through links.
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
OLD_STAMP=202501010000   # the "old" installs' mtime, so a new install shows
stamp_old() { local f; for f in $(bins_of "$1"); do touch -t "$OLD_STAMP" "$f"; done; }
bin_sig() {   # path, sha256 and mtime of each installed binary
    local f
    for f in $(bins_of "$1"); do
        printf '%s %s %s\n' "$f" "$(shasum -a 256 <"$f" | cut -c1-16)" "$(stat -L -f %Sm -t %Y%m%d%H%M "$f")"
    done
}

# --- the old layout -------------------------------------------------------------------
inst() {   # inst <product> <log> <installer args...>: the product's own installer
    local p="$1" log="$2"
    shift 2
    (cd "$P/$p" && ./scripts/install.sh "$@") </dev/null >"$log" 2>&1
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

PLYD_PID="" SHELL_PID="" PLUCK_PID=""
ply_send() { "$B/ply" send "$1" "$2" >/dev/null; }
has_line() { [[ -f "$1" ]] && grep -qx "$2" "$1"; }
live_panes() { "$B/ply" daemon shells --json | grep -o "\"session\":\"$1\"" | wc -l | tr -d ' '; }
one_live_pane() { [[ "$(live_panes "$1")" == 1 ]]; }
pluck_pid() { ps -axo pid=,command= | awk -v a="$APP_DIR/Pluck.app/Contents/MacOS/pluck daemon" 'index($0, a) > 0 {print $1}' | head -1; }
STORY_TITLE="Move the store to klugutils"
TATAMI_STATE='{"version":1,"saved_at":"2026-11-20T10:00:00Z","model":"tatami","monitors":[]}'
KLUDGE_MODEL_OLD='model_dir = "~/.kludge/models"  # moved by klug migrate'
KLUDGE_MODEL_NEW='model_dir = "~/.klugutils/data/kludge/models"  # moved by klug migrate'

old_layout() {
    step "$SCEN: the old layout, made by the new binaries (no ~/.klugutils/data)"
    mkdir -p "$HOME/.config/dhishumb"
    cp "$P/issei/tests/fixtures/recovery.pub" "$HOME/.config/dhishumb/recovery.pub"
    chmod 600 "$HOME/.config/dhishumb/recovery.pub"
    cp "$HOME/.config/dhishumb/recovery.pub" "$R/orig/recovery.pub"
    ok "recovery recipient: ~/.config/dhishumb/recovery.pub ($(cut -c1-20 "$R/orig/recovery.pub")…, Issei's test fixture)"

    if sel issei; then
        printf '%s\n\nIt should open from data/issei.\n' "$STORY_TITLE" >"$R/story.txt"
        if "$ISSEI_BIN" story add MIG-1 --from-file "$R/story.txt" >"$SL/issei-story.log" 2>&1 \
            && inst issei "$SL/issei-install0.log" --upgrade; then
            ok "issei: story MIG-1 in ~/.config/issei, $B/issei installed"
        else
            cat "$SL/issei-story.log" "$SL/issei-install0.log" | tail -20 | show; bad "issei: old layout"
        fi
    fi

    if sel kludge; then
        cp "$KLUDGE_BIN" "$B/kludge" && ln -sf kludge "$B/kl"
        local m="$HOME/.kludge/models/bge-small-en-v1.5" f
        if "$B/kludge" http import --curl "curl -X POST https://example.invalid/api/v1/items -d '{\"a\":1}'" \
            --collection mig </dev/null >"$SL/kludge-import.log" 2>&1; then
            mkdir -p "$m"
            for f in model.onnx tokenizer.json tokenizer_config.json special_tokens_map.json; do
                printf 'not a real model' >"$m/$f"
            done
            printf '{"hidden_size": 384}' >"$m/config.json"
            for f in out base venv; do
                mkdir -p "$HOME/.kludge/slm/$f"
                printf 'model-building output\n' >"$HOME/.kludge/slm/$f/big.bin"
            done
            printf '# scratch config\n[router.embeddings]\nbackend = "bundled"\nmodel = "bge-small-en-v1.5"\n\n[router.embeddings.bundled]\n%s\n' \
                "$KLUDGE_MODEL_OLD" >"$R/kludge-config.toml"
            if "$B/kludge" config import config "$R/kludge-config.toml" </dev/null >>"$SL/kludge-import.log" 2>&1 \
                && "$B/kludge" server start </dev/null >>"$SL/kludge-import.log" 2>&1 \
                && wait_until 10 test -S "$XDG_RUNTIME_DIR/kludge/server.sock"; then
                ok "kludge: collection mig, models/, slm/{out,base,venv}, model_dir in ~/.kludge; a server on the scratch socket"
            else
                tail -20 "$SL/kludge-import.log" | show; bad "kludge: config or server"
            fi
        else
            tail -20 "$SL/kludge-import.log" | show; bad "kludge: http import"
        fi
    fi

    if sel ermine; then
        local e="$HOME/.ermine"
        mkdir -p "$e/sessions"
        chmod 700 "$e"
        printf '# migrate-e2e marker\n[tabs]\nshow = "always"\n' >"$e/config.toml"
        printf 'current = 0\n\n[[tabs]]\nurl = "https://example.com/kept"\ntitle = "kept"\n' >"$e/sessions/keep.toml"
        # --upgrade runs `ermine store unlock`, which makes the store and takes the session in.
        if inst ermine "$SL/ermine-install0.log" --upgrade && [[ -s "$e/store.db" ]]; then
            ok "ermine: Ermine.app in $APP_DIR, a store holding session keep in ~/.ermine (no Ermine running: a browser window)"
        else
            tail -20 "$SL/ermine-install0.log" | show; bad "ermine: old layout"
        fi
    fi

    if sel yoink; then
        # 2.0.0's layout, made directly: the old *folder* is what klug
        # migrate moves; the 1.x -> 2.0 format migration is the installer's
        # (products/yoink/scripts/migrate-test.sh runs it from a real 1.2.0).
        printf 'name,url,username,password,note\ngithub,https://github.com,pat,s3cret-test,\n' >"$R/logins.csv"
        if inst yoink "$SL/yoink-install0.log" \
            && with_password "$B/yoink" init >"$SL/yoink-init.log" 2>&1 \
            && "$B/yoink" import "$R/logins.csv" </dev/null >>"$SL/yoink-init.log" 2>&1 \
            && [[ -f "$HOME/.yoink/vault.db" && -f "$HOME/.yoink/vault.key" ]]; then
            ok "yoink: a 2.0 vault (vault.db + vault.key) with an imported login in ~/.yoink, $B/yoink installed"
        else
            cat "$SL/yoink-install0.log" "$SL/yoink-init.log" 2>/dev/null | tail -20 | show; bad "yoink: old layout"
        fi
        rm -f "$R/logins.csv"
    fi

    if sel tatami; then
        local c="$HOME/.config/tatami" s="$HOME/.local/state/tatami" t="$HOME/.tatami"
        if inst tatami "$SL/tatami-install0.log" --upgrade; then
            mkdir -p "$c/keymaps" "$s/profiles" "$s/desks" "$s/log" "$t/run"
            "$B/tatami" config-template >"$c/config.toml"
            printf '[keys]\npreset = "mine"\n' >>"$c/config.toml"
            printf 'extends = "tatami"\n[binds]\n"alt+z" = "fullscreen"\n' >"$c/keymaps/mine.toml"
            printf '%s\n' "$TATAMI_STATE" >"$s/state.json"
            printf '%s\n' "$TATAMI_STATE" >"$s/profiles/work.json"
            printf '2026-11-20T10:00:00Z INFO tatamid\n' >"$s/log/tatamid.log"
            chmod -R go-rwx "$c" "$s" "$t"
            mkdir -p "$HOME/Library/LaunchAgents"
            cat >"$HOME/Library/LaunchAgents/com.vgupta.tatami.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>com.vgupta.tatami</string>
	<key>ProgramArguments</key><array><string>$B/tatamid</string></array>
	<key>StandardOutPath</key><string>$s/log/tatamid.log</string>
	<key>StandardErrorPath</key><string>$s/log/tatamid.log</string>
</dict>
</plist>
EOF
            cp "$s/state.json" "$R/orig/tatami-state.json"
            cp "$s/profiles/work.json" "$R/orig/tatami-work.json"
            ok "tatami: config.toml, keymap mine, state.json, profile work, the plist (no tatamid: it would manage the real desktop)"
        else
            tail -20 "$SL/tatami-install0.log" | show; bad "tatami: install"
        fi
    fi

    if sel ply; then
        if PLY_SKIP_MACAPP=1 inst ply "$SL/ply-install0.log" --upgrade; then
            nohup "$B/plyd" >"$R/plyd.log" 2>&1 &
            PLYD_PID=$!
            if wait_until 10 test -S "$XDG_RUNTIME_DIR/ply/sock" && [[ -d "$HOME/.ply" && ! -L "$HOME/.ply" ]]; then
                "$B/ply" run mig --new --no-window --split right -- /bin/sleep 1 >/dev/null 2>&1
                sleep 1.5
                wait_until 10 one_live_pane mig
                ply_send mig "printf 'PLY%s\\n' ONE > $R/o1"
                if wait_until 15 has_line "$R/o1" PLYONE; then
                    SHELL_PID="$(pgrep -P "$PLYD_PID" | head -1)"
                    SHELL_PIDS+=("$SHELL_PID")
                    wait_until 10 test -s "$HOME/.ply/state.db"
                    ok "ply: plyd $PLYD_PID serves zsh $SHELL_PID in session mig from ~/.ply"
                else
                    bad "ply: the zsh in session mig did not answer"
                fi
            else
                tail -20 "$R/plyd.log" | show; bad "ply: the scratch plyd did not start on ~/.ply"
            fi
        else
            tail -20 "$SL/ply-install0.log" | show; bad "ply: install"
        fi
    fi

    if sel pluck; then
        if inst pluck "$SL/pluck-install0.log"; then
            printf 'migrate-item-one' | "$B/pluck" copy
            printf 'migrate-item-two' | "$B/pluck" copy
            printf 'migrate-item-three' | "$B/pluck" copy
            "$B/pluck" pin 2 >/dev/null
            PLUCK_PID="$(pluck_pid)"
            ok "pluck: Pluck.app in $APP_DIR, daemon $PLUCK_PID, 3 items (1 pinned) in ~/.pluck"
        else
            tail -20 "$SL/pluck-install0.log" | show; bad "pluck: install"
        fi
    fi

    local p
    for p in "${SEL[@]}"; do stamp_old "$p"; bin_sig "$p" >"$R/orig/$p.bins"; done
    [[ ! -e "$NEWD" ]] && ok "no ~/.klugutils/data yet: every product is on its old folder" || bad "$NEWD exists before the migrate"
    for d in "$HOME/.kludge" "$HOME/.ply" "$HOME/.pluck" "$HOME/.config/issei" "$HOME/.yoink" "$HOME/.config/tatami" "$HOME/.local/state/tatami" \
             "$NEWD/kludge" "$NEWD/ply" "$NEWD/pluck" "$NEWD/issei" "$NEWD/ermine" "$NEWD/yoink" "$HOME/.ermine"; do
        note_account "$(account_of "$d")"
    done
}

# --- reading each product's data back ----------------------------------------------------
dir_of() {   # dir_of <product> old|new
    case "$1:$2" in
        issei:old) echo "$HOME/.config/issei" ;;
        kludge:old) echo "$HOME/.kludge" ;;
        ermine:old) echo "$HOME/.ermine" ;;
        yoink:old) echo "$HOME/.yoink" ;;
        tatami:old) echo "$HOME/.local/state/tatami" ;;
        ply:old) echo "$HOME/.ply" ;;
        pluck:old) echo "$HOME/.pluck" ;;
        *:new) echo "$NEWD/$1" ;;
    esac
}

reads_from() {   # reads_from <product> old|new: its data read back from there
    local p="$1" where="$2" d out
    d="$(dir_of "$p" "$where")"
    case "$p" in
        issei)
            out="$("$B/issei" store where --json 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "issei: store where root" "$("$JQ" -r .root <<<"$out" 2>/dev/null)" "$d"
            out="$("$B/issei" story show MIG-1 2>&1)"
            if grep -q "$STORY_TITLE" <<<"$out"; then ok "issei: story show MIG-1: $(grep -m1 "$STORY_TITLE" <<<"$out" | sed 's/^ *//')"; else printf '%s\n' "$out" | head -5 | show; bad "issei: story MIG-1 unreadable"; fi
            ;;
        kludge)
            out="$("$B/kludge" server status --json </dev/null 2>&1)"
            local sp
            sp="$("$JQ" -r '.store.path // empty' <<<"$out" 2>/dev/null)"
            eq "kludge: the server's store folder" "$(dirname "${sp:-/x/none}")" "$d"
            out="$("$B/kludge" http ls --json </dev/null 2>&1)"
            if grep -q '"collection": "mig"' <<<"$out"; then ok "kludge: http ls --json lists collection mig"; else printf '%s\n' "$out" | head -5 | show; bad "kludge: collection mig unreadable"; fi
            out="$("$B/kludge" config export config </dev/null 2>&1)"
            if [[ "$where" == new ]]; then
                grep -qxF "$KLUDGE_MODEL_NEW" <<<"$out" && ok "kludge: model_dir is ~/.klugutils/data/kludge/models" || bad "kludge: model_dir not rewritten: $(grep model_dir <<<"$out")"
            else
                grep -qxF "$KLUDGE_MODEL_OLD" <<<"$out" && ok "kludge: model_dir is ~/.kludge/models" || bad "kludge: model_dir: $(grep model_dir <<<"$out")"
            fi
            check "kludge: models/ in $(basename "$(dirname "$d")")/$(basename "$d")" test -f "$d/models/bge-small-en-v1.5/model.onnx"
            ;;
        ermine)
            out="$("$B/ermine" store status --json 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "ermine: store status store" "$("$JQ" -r .store <<<"$out" 2>/dev/null)" "$d/store.db"
            eq "ermine: store status key" "$("$JQ" -r .key <<<"$out" 2>/dev/null)" ok
            eq "ermine: store status sessions" "$("$JQ" -r .sessions <<<"$out" 2>/dev/null)" 1
            check "ermine: config.toml in $(basename "$(dirname "$d")")/$(basename "$d")" grep -q 'migrate-e2e marker' "$d/config.toml"
            ;;
        yoink)
            eq "yoink: yoink path" "$("$B/yoink" path </dev/null 2>&1)" "$d/vault.db"
            out="$("$B/yoink" store status --json </dev/null 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "yoink: store status key" "$("$JQ" -r .key <<<"$out" 2>/dev/null)" ok
            eq "yoink: store status store" "$("$JQ" -r .store <<<"$out" 2>/dev/null)" "$d/vault.db"
            out="$("$B/yoink" ls --json </dev/null 2>&1)"
            if grep -q '"title":"github"' <<<"$out"; then ok "yoink: ls --json lists the login (its key opens the vault)"; else printf '%s\n' "$out" | head -5 | show; bad "yoink: the vault did not open or list"; fi
            ;;
        tatami)
            # Without XDG_RUNTIME_DIR (set here for Ply), as on a Mac: the socket
            # is then the one in the data folder.
            out="$(env -u XDG_RUNTIME_DIR "$B/tatami" paths 2>&1)"
            local st
            field() { sed -n "s/^$1  *//p" <<<"$out"; }
            if [[ "$where" == new ]]; then
                eq "tatami paths: config" "$(field config)" "$NEWD/tatami/config/config.toml"
                eq "tatami paths: state" "$(field state)" "$NEWD/tatami/state"
                eq "tatami paths: socket" "$(field socket)" "$NEWD/tatami/run/sock"
                st="$NEWD/tatami/state"
            else
                eq "tatami paths: config" "$(field config)" "$HOME/.config/tatami/config.toml"
                eq "tatami paths: state" "$(field state)" "$HOME/.local/state/tatami"
                st="$HOME/.local/state/tatami"
            fi
            [[ "$("$B/tatami" keymap mine 2>/dev/null | grep -c 'alt+z')" -ge 1 ]] && ok "tatami: keymap mine loads (alt+z)" || bad "tatami: keymap mine not found"
            check "tatami: state.json unchanged" cmp -s "$R/orig/tatami-state.json" "$st/state.json"
            check "tatami: profile work unchanged" cmp -s "$R/orig/tatami-work.json" "$st/profiles/work.json"
            ;;
        ply)
            out="$("$B/ply" store status --json 2>&1)"
            note_account "$("$JQ" -r '.account // empty' <<<"$out" 2>/dev/null)"
            eq "ply: store status state" "$("$JQ" -r .state <<<"$out" 2>/dev/null)" open
            eq "ply: store status db's folder" "$(dirname "$("$JQ" -r .db <<<"$out" 2>/dev/null)")" "$d"
            if "$B/ply" ls --json 2>/dev/null | grep -q '"name":"mig"'; then ok "ply: ply ls --json lists session mig"; else bad "ply: session mig missing from ply ls"; fi
            ;;
        pluck)
            out="$("$B/pluck" doctor --json 2>&1)"
            note_account "$("$JQ" -r '.store.account // empty' <<<"$out" 2>/dev/null)"
            eq "pluck: doctor data_dir" "$("$JQ" -r .data_dir <<<"$out" 2>/dev/null)" "$d"
            eq "pluck: the daemon's store is open" "$("$JQ" -r .daemon.store_open <<<"$out" 2>/dev/null)" true
            eq "pluck: pinned items" "$("$JQ" -r .daemon.pinned <<<"$out" 2>/dev/null)" 1
            out="$("$B/pluck" ls 2>&1)"
            if grep -q migrate-item-one <<<"$out" && grep -q migrate-item-two <<<"$out" && grep -q migrate-item-three <<<"$out"; then
                ok "pluck: pluck ls lists the three items"
            else printf '%s\n' "$out" | head -5 | show; bad "pluck: history missing"; fi
            ;;
    esac
}

old_gone() {   # the product's old folder(s) are gone
    case "$1" in
        tatami) check "tatami: ~/.config/tatami, ~/.local/state/tatami and ~/.tatami are gone" \
                    bash -c "[[ ! -e '$HOME/.config/tatami' && ! -e '$HOME/.local/state/tatami' && ! -e '$HOME/.tatami' ]]" ;;
        ply) ;;   # the symlink, checked with the shell
        *) local d; d="$(dir_of "$1" old)"; check "$1: ${d#"$HOME"/} is gone" test ! -e "$d" ;;
    esac
}

on_new_binary() {   # every binary of the product was installed by the migrate
    local f s m
    while read -r f s m; do
        if [[ "$m" != "$OLD_STAMP" ]]; then ok "$1: ${f#"$HOME"/} is a new install (mtime $m)"; else bad "$1: ${f#"$HOME"/} is still the old install"; fi
    done < <(bin_sig "$1")
}

ply_shell_alive() {   # the zsh from before still runs under the same plyd, and runs a command
    local tag="$1" n="$2"
    kill -0 "$PLYD_PID" 2>/dev/null && ok "ply: plyd $PLYD_PID is the same process" || bad "ply: plyd $PLYD_PID is gone"
    [[ "$(ps -o ppid= -p "$SHELL_PID" | tr -d ' ')" == "$PLYD_PID" ]] && ok "ply: zsh $SHELL_PID is alive under plyd $PLYD_PID" || bad "ply: zsh $SHELL_PID did not survive"
    rm -f "$R/o$n"
    ply_send mig "printf 'PLY%s\\n' $tag > $R/o$n"
    if wait_until 15 has_line "$R/o$n" "PLY$tag" || { ply_send mig "printf 'PLY%s\\n' $tag > $R/o$n"; wait_until 15 has_line "$R/o$n" "PLY$tag"; }; then
        ok "ply: zsh $SHELL_PID ran a command (printf PLY$tag)"
    else
        bad "ply: zsh $SHELL_PID did not run a command"
    fi
}

klug() {   # klug <log> <args...>: ./klug in the worktree with the scratch env
    local log="$1"
    shift
    (cd "$WT" && ./klug "$@") </dev/null >"$log" 2>&1
}

# --- every check after a finished migrate ------------------------------------------------
all_migrated() {
    local p out t
    step "$SCEN: every product reads its data from ~/.klugutils/data/<t>"
    for p in "${SEL[@]}"; do
        check "$p: data/$p is a folder" test -d "$NEWD/$p"
        reads_from "$p" new
        on_new_binary "$p"
    done

    step "$SCEN: the old folders"
    for p in "${SEL[@]}"; do old_gone "$p"; done
    if sel ply; then
        if [[ -L "$HOME/.ply" && "$(readlink "$HOME/.ply")" == "$NEWD/ply" ]]; then ok "ply: ~/.ply is a symlink -> $(readlink "$HOME/.ply")"; else bad "ply: ~/.ply is not a symlink to data/ply"; fi
        ply_shell_alive AFTER 2
        # Its integration through ~/.ply, as the old shell knows it.
        rm -f "$R/zd"
        ply_send mig "source \$PLY_SHELL_INTEGRATION && print -r -- \$PLY_SHELL_INTEGRATION > $R/zd"
        wait_until 15 test -s "$R/zd"
        eq "ply: the old shell's integration (through the symlink)" "$(cat "$R/zd" 2>/dev/null)" "$HOME/.ply/shell/ply.zsh"
    fi
    check "the old recovery.pub is gone (cleanup)" test ! -e "$HOME/.config/dhishumb/recovery.pub"

    step "$SCEN: backups, recovery.pub"
    local tars
    tars="$(find "$KLUG_HOME/backups" -name '*.tar' 2>/dev/null | sort)"
    for p in "${SEL[@]}"; do
        t="$(grep "/$p.tar$" <<<"$tars" | head -1)"
        if [[ -n "$t" ]]; then
            eq "backup ${t#"$KLUG_HOME"/}: mode" "$(stat -f %Lp "$t")" 600
            printf '       %s entries, %s\n' "$(tar -tf "$t" | wc -l | tr -d ' ')" "$(ls -lh "$t" | awk '{print $5}')"
        else
            bad "no backup tar for $p"
        fi
    done
    if sel kludge; then
        t="$(grep '/kludge.tar$' <<<"$tars" | tail -1)"
        if [[ -n "$t" ]]; then
            out="$(tar -tf "$t")"
            if grep -Eq '^\.kludge/models(/|$)|^\.kludge/slm/(out|base|venv)(/|$)' <<<"$out"; then
                grep -E '^\.kludge/(models|slm)' <<<"$out" | head | show; bad "kludge.tar holds models/ or slm/ build output"
            else
                ok "kludge.tar: no models/ and no slm/{out,base,venv} (slm entries: $(grep -c '^\.kludge/slm' <<<"$out"), kludge.db there: $(grep -c '^\.kludge/kludge.db$' <<<"$out"))"
            fi
        fi
    fi
    check "recovery.pub: $KLUG_HOME/recovery.pub is the old one" cmp -s "$KLUG_HOME/recovery.pub" "$R/orig/recovery.pub"
    eq "recovery.pub mode" "$(stat -f %Lp "$KLUG_HOME/recovery.pub" 2>/dev/null)" 600

    step "$SCEN: klug verify"
    if klug "$SL/verify.log" verify; then ok "klug verify: exit 0"; else bad "klug verify failed"; fi
    grep -Ei 'FAIL|differ|entries|verify' "$SL/verify.log" | tail -6 | show

    if sel pluck; then
        step "$SCEN: Pluck reaches the others"
        out="$("$B/pluck" recovery status --json 2>&1)"
        printf '%s\n' "$out" | "$JQ" -c '{recipient_file, products, versions}' 2>/dev/null | show
        eq "pluck recovery status: the recipient file" "$("$JQ" -r .recipient_file <<<"$out" 2>/dev/null)" "$KLUG_HOME/recovery.pub"
        local name w
        for p in issei kludge ply; do
            sel "$p" || continue
            name="$(tr '[:lower:]' '[:upper:]' <<<"${p:0:1}")${p:1}"
            w="$("$JQ" -r --arg n "$name" '.products[$n] // "missing"' <<<"$out" 2>/dev/null)"
            # A debug Ply reads its recipient only from PLY_TEST_RECOVERY_PUB
            # (ply-daemon storage.rs recovery_pub_source), so its answer is
            # "none": its `store status --json` still parsed, from the store.
            if [[ "$p" == ply && "$w" == "unknown (no recovery key)" ]]; then
                ok "pluck recovery status ran ply's CLI on its moved store: Ply $("$JQ" -r '.versions.Ply' <<<"$out"): $w (a debug Ply has no recipient without PLY_TEST_RECOVERY_PUB)"
                continue
            fi
            case "$w" in
                missing|unknown*|needs*|*"could not"*|*Keychain*|*locked*) bad "pluck recovery status: $name: $w" ;;
                *) ok "pluck recovery status ran $p's CLI on its moved store: $name $("$JQ" -r --arg n "$name" '.versions[$n]' <<<"$out"): $w" ;;
            esac
        done
        # What the panel's sources run, with the binary Pluck finds (PATH,
        # then ~/.local/bin).
        if sel ply; then
            out="$("$B/ply" ls --json 2>&1)"
            if grep -q '"name":"mig"' <<<"$out"; then ok "Ply's panes (Pluck's \`ply ls --json\`): session mig, $(grep -o '"pane"\|"id":[0-9]*' <<<"$out" | wc -l | tr -d ' ') pane ids"; else bad "ply ls --json: no session mig"; fi
        fi
        if sel issei; then
            out="$("$B/issei" story list --json 2>&1)"
            grep -q 'MIG-1' <<<"$out" && ok "Issei's stories (Pluck's \`issei story list --json\`): MIG-1" || { printf '%s\n' "$out" | head -3 | show; bad "issei story list --json: no MIG-1"; }
        fi
        if sel kludge; then
            out="$("$B/pluck" doctor kludge 2>&1)"
            printf '%s\n' "$out" | grep -iE 'http ls|daemon|exit|parse' | head -8 | show
            if grep -q 'http ls' <<<"$out" && grep -q 'mig' <<<"$out"; then
                ok "Kludge's collections (pluck doctor kludge, from the daemon and the CLI): http ls reads collection mig"
            else
                bad "pluck doctor kludge: no http ls of collection mig"
            fi
        fi
        if sel tatami; then
            ok "Tatami: not reachable in scratch (no tatamid: it would manage the real desktop); \`tatami paths\` above names data/tatami/run/sock"
        fi
    fi
}

# The Ply symlink goes once the shell from before has exited.
ply_link_goes() {
    sel ply || return 0
    step "$SCEN: the old zsh exits, then the cleanup removes ~/.ply"
    local at n
    at="$(cat "$NEWD/ply/migrated-at" 2>/dev/null)"
    ply_send mig "exit"
    if wait_until 15 bash -c "! kill -0 $SHELL_PID 2>/dev/null"; then ok "ply: zsh $SHELL_PID exited"; else bad "ply: zsh $SHELL_PID did not exit"; fi
    n="$("$B/ply" daemon shells --before "$((at + 1))" --json 2>/dev/null | grep -o '"count":[0-9]*' | cut -d: -f2)"
    eq "ply daemon shells --before $((at + 1)): count" "$n" 0
    klug "$SL/migrate-cleanup.log" migrate --allow-untagged
    grep -E 'symlink|cleanup|skipped' "$SL/migrate-cleanup.log" | show
    if grep -q 'removed the ~/.ply symlink' "$SL/migrate-cleanup.log" && [[ ! -e "$HOME/.ply" && ! -L "$HOME/.ply" ]]; then
        ok "klug migrate (again): removed the ~/.ply symlink"
    else
        bad "the ~/.ply symlink is still there"
    fi
    reads_from ply new
}

# klug cleanup, the step a week after the migrate, run now with --all on the
# scratch root once its daemons are stopped: --dry-run lists and changes
# nothing; the real one removes the backups and any old-folder link; the
# Keychain is left alone (KLUG_SCRATCH=1); verify still passes.
cleanup_step() {
    step "$SCEN: klug cleanup (--dry-run, then --all)"
    local before rc p
    before="$(find "$KLUG_HOME/backups" -mindepth 1 -maxdepth 1 2>/dev/null | sort)"
    if klug "$SL/cleanup-dry.log" cleanup --dry-run; then ok "klug cleanup --dry-run: exit 0"; else bad "klug cleanup --dry-run failed"; fi
    grep -E '^  (remove|keep) |^to remove|left alone|nothing' "$SL/cleanup-dry.log" | show
    check "--dry-run lists the migrate backup (made today: kept without --all)" grep -q '^  keep    migrate-' "$SL/cleanup-dry.log"
    check "--dry-run leaves the Keychain alone (KLUG_SCRATCH=1)" grep -q 'left alone (KLUG_SCRATCH=1)' "$SL/cleanup-dry.log"
    eq "--dry-run removed no backup" "$(find "$KLUG_HOME/backups" -mindepth 1 -maxdepth 1 2>/dev/null | sort | wc -l | tr -d ' ')" "$(grep -c . <<<"$before")"
    (cd "$WT" && printf 'y\n' | ./klug cleanup --all) >"$SL/cleanup.log" 2>&1
    rc=$?
    grep -E 'removed|kept|could not|left alone|^klug cleanup' "$SL/cleanup.log" | show
    eq "klug cleanup --all: exit" "$rc" 0
    check "the migrate backups are gone" test -z "$(find "$KLUG_HOME/backups" -mindepth 1 -maxdepth 1 2>/dev/null)"
    for p in .ply .kludge .ermine .yoink .pluck .config/issei .config/tatami .local/state/tatami; do
        if [[ -L "$HOME/$p" ]]; then bad "~/$p is still a link ($(readlink "$HOME/$p"))"; fi
    done
    ok "no old-folder link is left in the scratch HOME"
    check "the data folders stay" test -d "$NEWD"
    if klug "$SL/verify-after-cleanup.log" verify; then ok "klug verify after cleanup: exit 0"; else grep -E 'FAIL' "$SL/verify-after-cleanup.log" | show; bad "klug verify failed after cleanup"; fi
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
    if [[ -n "$SHELL_PID" ]] && kill -0 "$SHELL_PID" 2>/dev/null; then bad "zsh $SHELL_PID still runs"; fi
    check_live
}

# --- scenario A ------------------------------------------------------------------------------
if [[ "$SCENARIO" != b ]]; then
    SCEN="A"
    enter_scratch a
    old_layout
    step "A: ./klug migrate --allow-untagged"
    t0=$(date +%s)
    klug "$SL/migrate.log" migrate --allow-untagged
    rc=$?
    grep -E '^==>|^  ok:|failed|^klug migrate|cleanup|symlink|backup:|\.tar' "$SL/migrate.log" | show
    eq "A: klug migrate exit" "$rc" 0
    echo "       ($(($(date +%s) - t0))s)"
    check_live
    all_migrated
    ply_link_goes
    end_scenario
    cleanup_step
fi

# --- scenario B ------------------------------------------------------------------------------
if [[ "$SCENARIO" != a ]]; then
    SCEN="B"
    enter_scratch b
    old_layout
    step "B: KLUG_MIGRATE_FAIL_AT=$FOURTH KLUG_MIGRATE_FAIL_AFTER=rename ./klug migrate --allow-untagged"
    t0=$(date +%s)
    KLUG_MIGRATE_FAIL_AT="$FOURTH" KLUG_MIGRATE_FAIL_AFTER=rename klug "$SL/migrate-fail.log" migrate --allow-untagged
    rc=$?
    grep -E '^==>|^  ok:|failed|^  its data|^  migrated|^  not run|carries on' "$SL/migrate-fail.log" | show
    echo "       ($(($(date +%s) - t0))s)"
    [[ "$rc" != 0 ]] && ok "B: klug migrate exits $rc" || bad "B: klug migrate exited 0 with a failure injected"
    check "B: it names $FOURTH (\"klug migrate: $FOURTH failed\")" grep -q "klug migrate: $FOURTH failed" "$SL/migrate-fail.log"
    check "B: the installer's own reason (KLUG_MIGRATE_FAIL_AFTER=rename)" grep -q KLUG_MIGRATE_FAIL_AFTER=rename "$KLUG_HOME"/logs/*/"$FOURTH.log"
    check_live

    before=1
    for p in "${SEL[@]}"; do
        if [[ "$p" == "$FOURTH" ]]; then
            before=0
            step "B: $p (the 4th) is on its old folder and old binary"
            check "$p: no data/$p" test ! -e "$NEWD/$p"
            if [[ "$p" == ply ]]; then
                [[ -d "$HOME/.ply" && ! -L "$HOME/.ply" ]] && ok "ply: ~/.ply is a folder again" || bad "ply: ~/.ply is not a folder"
            elif [[ "$p" == tatami ]]; then
                check "tatami: ~/.config/tatami, ~/.local/state/tatami, ~/.tatami are back" bash -c "[[ -d '$HOME/.config/tatami' && -d '$HOME/.local/state/tatami' && -d '$HOME/.tatami' ]]"
                check "tatami: the plist names the old log" grep -qF "$HOME/.local/state/tatami/log/tatamid.log" "$HOME/Library/LaunchAgents/com.vgupta.tatami.plist"
            else
                check "$p: $(dir_of "$p" old | sed "s|$HOME/||") is back" test -d "$(dir_of "$p" old)"
            fi
            if diff <(bin_sig "$p") "$R/orig/$p.bins" >/dev/null; then ok "$p: the old binaries, same sha256 and mtime: $(awk '{print $1":"$2":"$3}' "$R/orig/$p.bins" | sed "s|$HOME/||g" | tr '\n' ' ')"; else diff <(bin_sig "$p") "$R/orig/$p.bins" | show; bad "$p: not the old binaries"; fi
            reads_from "$p" old
            [[ "$p" == ply ]] && ply_shell_alive FAILED 3
        elif ((before)); then
            step "B: $p (before the 4th) is migrated and working"
            check "$p: data/$p" test -d "$NEWD/$p"
            old_gone "$p"
            reads_from "$p" new
            on_new_binary "$p"
        else
            step "B: $p (after the 4th) is untouched"
            check "$p: no data/$p" test ! -e "$NEWD/$p"
            if [[ "$p" == ply ]]; then
                [[ -d "$HOME/.ply" && ! -L "$HOME/.ply" ]] && ok "ply: ~/.ply is the old folder" || bad "ply: ~/.ply changed"
            else
                check "$p: $(dir_of "$p" old | sed "s|$HOME/||") is there" test -d "$(dir_of "$p" old)"
            fi
            if diff <(bin_sig "$p") "$R/orig/$p.bins" >/dev/null; then ok "$p: the old binaries, unchanged"; else diff <(bin_sig "$p") "$R/orig/$p.bins" | show; bad "$p: its binaries changed"; fi
            reads_from "$p" old
            [[ "$p" == ply ]] && ply_shell_alive UNTOUCHED 4
            [[ "$p" == pluck ]] && eq "pluck: the same daemon" "$(pluck_pid)" "$PLUCK_PID"
        fi
    done
    check "B: the old recovery.pub stays until every product is moved" test -f "$HOME/.config/dhishumb/recovery.pub"

    step "B: a second ./klug migrate --allow-untagged, without the fault"
    t0=$(date +%s)
    klug "$SL/migrate-again.log" migrate --allow-untagged
    rc=$?
    grep -E '^==>|^  ok:|skipped|failed|^klug migrate|cleanup|symlink' "$SL/migrate-again.log" | show
    echo "       ($(($(date +%s) - t0))s)"
    eq "B: the second klug migrate exit" "$rc" 0
    check_live
    all_migrated
    ply_link_goes
    end_scenario
    cleanup_step
fi
