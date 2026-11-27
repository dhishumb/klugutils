#!/usr/bin/env bash
# rehearse-login.sh: what a restart does, without restarting
# (docs/plans/grant-once.md, design 6). Every agent out and back in
# through launchd in klug's login order, every app that was open
# relaunched the way LaunchServices does at login (`open -n -b`, twice
# for Ply: two windows on one session is the fault to catch), then `klug
# doctor --login`, which reports what a login would have broken: a lost
# Accessibility grant, an agent that did not come up, a doubled Ply
# session, errors logged since boot.
#
#   scripts/rehearse-login.sh [--dry-run] [--yes] [--only t1,t2] [--help]
#
# --dry-run  print every command and change nothing (no launchctl, no
#            open, and `klug doctor` is only named): the safe way to see
#            what it would do
# --yes      go ahead even though shells are running under plyd. Without
#            it the rehearsal refuses: it restarts the agents and opens
#            windows, and a shell with unsaved work in it should be the
#            user's choice, not a script's
# --only     only these tenants' agents and apps (klug.toml names, comma
#            separated), still in login order
#
# It never kills anything of the user's: plyd, the shells under it and
# every Ply window that was open before are left alone and never
# signalled, and each agent is restarted through launchd so macOS charges
# the daemon's own Accessibility to the daemon. The Ply windows the
# rehearsal itself opened are closed again after the check (SIGTERM to
# those pids only; their shells stay with plyd): left open, an extra
# window ends up on the user's session, sized to the smaller of the two.
# macOS only.
#
# Required before a release that touches a daemon, an agent or an
# installer (docs/RELEASING.md).
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
TOML="$ROOT/klug.toml"

DRY=0
YES=0
ONLY=""

die()  { printf 'rehearse-login: %s\n' "$*" >&2; exit 1; }
info() { printf '  %s\n' "$*"; }
step() { printf '\n== %s\n' "$*"; }

usage() {
    sed -n '2,/^set -uo/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; $d'
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY=1 ;;
        --yes|-y)  YES=1 ;;
        --only)    shift; ONLY="${1:-}"; [[ -n "$ONLY" ]] || die "--only needs tenant names" ;;
        --only=*)  ONLY="${1#--only=}" ;;
        --help|-h) usage; exit 0 ;;
        *)         die "unknown option $1 (--help)" ;;
    esac
    shift
done

[[ "$(uname -s)" == "Darwin" ]] || die "a login rehearsal is macOS's (launchd, LaunchServices)"
[[ -f "$TOML" ]] || die "no klug.toml at $TOML"
[[ "${KLUG_SCRATCH:-0}" == "1" ]] && die "KLUG_SCRATCH=1: this rehearsal is about the real session; refusing"

# Run a command, or only print it under --dry-run.
run() {
    if [[ "$DRY" == "1" ]]; then
        printf '  would run: %s\n' "$*"
        return 0
    fi
    printf '  %s\n' "$*"
    "$@"
}

GUI="gui/$(id -u)"

# ---------------------------------------------------------------- klug.toml
#
# The tenants in login order, and each one's agents and apps. Every such
# list is one line in klug.toml; a list spread over lines is an error
# rather than a silent miss.
toml_values() {   # toml_values <tenant> <key>
    awk -v want="[tenant.$1]" -v key="$2" '
        /^\[/ { in_t = ($0 == want); next }
        !in_t { next }
        $1 == key && $2 == "=" {
            line = $0
            sub(/^[^=]*=[[:space:]]*/, "", line)
            sub(/[[:space:]]*#.*$/, "", line)
            if (line !~ /\]$/) { print "UNPARSED"; exit 1 }
            while (match(line, /"[^"]*"/)) {
                v = substr(line, RSTART + 1, RLENGTH - 2)
                print v
                line = substr(line, RSTART + RLENGTH)
            }
        }
    ' "$TOML"
}

order() {
    awk '
        /^order[[:space:]]*=/ {
            line = $0
            while (match(line, /"[^"]*"/)) {
                print substr(line, RSTART + 1, RLENGTH - 2)
                line = substr(line, RSTART + RLENGTH)
            }
            exit
        }
    ' "$TOML"
}

TENANTS=()
while read -r t; do [[ -n "$t" ]] && TENANTS+=("$t"); done < <(order)
[[ ${#TENANTS[@]} -gt 0 ]] || die "klug.toml names no order"
if [[ -n "$ONLY" ]]; then
    keep=()
    for t in "${TENANTS[@]}"; do
        case ",$ONLY," in *",$t,"*) keep+=("$t") ;; esac
    done
    [[ ${#keep[@]} -gt 0 ]] || die "--only $ONLY names no tenant in klug.toml's order"
    TENANTS=("${keep[@]}")
fi

# Where .app bundles went on this Mac: APP_DIR, else the first writable of
# klug.toml's app_dirs (/Applications, then ~/Applications), as klug picks it.
app_dir() {
    if [[ -n "${APP_DIR:-}" ]]; then printf '%s\n' "$APP_DIR"; return; fi
    for d in /Applications "$HOME/Applications"; do
        [[ -d "$d" && -w "$d" ]] && { printf '%s\n' "$d"; return; }
    done
    printf '%s\n' "$HOME/Applications"
}
APPS_DIR="$(app_dir)"

expand_path() {   # ~/x, $APP_DIR/x, $KLUG_HOME/x
    local p="$1"
    p="${p/#\~/$HOME}"
    p="${p//\$APP_DIR/$APPS_DIR}"
    p="${p//\$KLUG_HOME/${KLUG_HOME:-$HOME/.klugutils}}"
    printf '%s\n' "$p"
}

# ------------------------------------------------- the shells under plyd
PLY="$(expand_path "$(toml_values ply binaries | head -1)")"
shells=0
if [[ -x "$PLY" ]]; then
    answer="$("$PLY" daemon shells --before "$(( $(date +%s) + 1 ))" --json 2>/dev/null | tail -1)"
    case "$answer" in
        *'"running":true'*) shells="$(printf '%s' "$answer" | sed -n 's/.*"count":\([0-9]*\).*/\1/p')" ;;
    esac
    [[ -n "$shells" ]] || shells=0
fi
if [[ "$shells" != "0" && "$YES" != "1" && "$DRY" != "1" ]]; then
    die "$shells shell(s) are running under plyd, and this rehearsal restarts the agents and opens windows. Save your work and run it with --yes (plyd and your shells are never killed either way)."
fi
[[ "$shells" == "0" ]] || info "$shells shell(s) under plyd; they are left running"

# ------------------------------------------------------- what is running now
# An app counts as open when a process runs from inside its bundle (pgrep
# only reads the process table; nothing is ever signalled), or, for Ply,
# when plyd says a window shows a session: Plyterm's window belongs to
# ~/.local/bin/ply, not to a process inside the bundle.
app_running() {   # app_running <tenant> <app path>
    pgrep -f "^$2/Contents/MacOS/" >/dev/null 2>&1 && return 0
    [[ "$1" == "ply" && "$PLY_WINDOWS" -gt 0 ]]
}

# How many windows show a Ply session (`ply ls --json`), 0 when ply gives
# no answer. Read-only.
ply_windows() {
    [[ -x "$PLY" ]] || { printf '0\n'; return; }
    "$PLY" ls --json 2>/dev/null \
        | tr ',' '\n' \
        | sed -n 's/.*"windows_open":\([0-9]*\).*/\1/p' \
        | awk '{ n += $1 } END { print n + 0 }'
}
PLY_WINDOWS="$(ply_windows)"

bundle_id() {     # bundle_id <app path>
    /usr/bin/plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist" 2>/dev/null
}

step "before"
AGENTS=()
OPEN_APPS=()
for t in "${TENANTS[@]}"; do
    while read -r label; do
        [[ -n "$label" ]] || continue
        [[ "$label" == "UNPARSED" ]] && die "klug.toml: $t's agents are not on one line"
        plist="$HOME/Library/LaunchAgents/$label.plist"
        if [[ ! -f "$plist" ]]; then
            info "$t: $label is not installed here; skipped"
            continue
        fi
        state="$(launchctl print "$GUI/$label" 2>/dev/null | sed -n 's/^	state = //p')"
        info "$t: agent $label (${state:-not loaded})"
        AGENTS+=("$t|$label|$plist")
    done < <(toml_values "$t" agents)
    while read -r a; do
        [[ -n "$a" ]] || continue
        [[ "$a" == "UNPARSED" ]] && die "klug.toml: $t's apps are not on one line"
        app="$(expand_path "$a")"
        [[ -d "$app" ]] || { info "$t: $(basename "$app") is not installed here; skipped"; continue; }
        if app_running "$t" "$app"; then
            info "$t: $(basename "$app") is open; it will be opened again after the agents"
            OPEN_APPS+=("$t|$app")
        else
            info "$t: $(basename "$app") is not open; left closed"
        fi
    done < <(toml_values "$t" apps)
done
# klug's own login agent, last, if it is installed.
KLUG_LOGIN="dev.dhishumb.klug.login"
if [[ -f "$HOME/Library/LaunchAgents/$KLUG_LOGIN.plist" ]]; then
    AGENTS+=("klug|$KLUG_LOGIN|$HOME/Library/LaunchAgents/$KLUG_LOGIN.plist")
    info "klug: agent $KLUG_LOGIN"
fi
[[ ${#AGENTS[@]} -gt 0 || ${#OPEN_APPS[@]} -gt 0 ]] || die "nothing to rehearse here"

# -------------------------------------------------------------- out, then in
# Out in the reverse of login order, as a logout does; in in login order.
step "every agent out (reverse login order)"
for (( i=${#AGENTS[@]}-1 ; i>=0 ; i-- )); do
    IFS='|' read -r t label plist <<< "${AGENTS[$i]}"
    run launchctl bootout "$GUI/$label" || info "$t: $label was not loaded"
done
# bootout returns before launchd has let go of the job, and a bootstrap
# of a label that is still on its way out fails with "5: Input/output
# error". A real login has no such race, so wait it out here.
if [[ "$DRY" != "1" ]]; then
    for a in "${AGENTS[@]}"; do
        IFS='|' read -r t label plist <<< "$a"
        for (( n=0 ; n<100 ; n++ )); do
            launchctl print "$GUI/$label" >/dev/null 2>&1 || break
            sleep 0.1
        done
    done
fi

step "every agent in (login order), as launchd does at login"
# Every agent that was taken out goes back in, whatever happens to the
# one before it: a rehearsal that stops at the first failure leaves the
# rest of the desktop's agents unloaded (it did, 2026-11-25: Tatami
# failed to load and Pluck stayed out with it). One retry each, then the
# failures are named and the rehearsal fails after the last agent.
NOT_LOADED=()
for a in "${AGENTS[@]}"; do
    IFS='|' read -r t label plist <<< "$a"
    if ! run launchctl bootstrap "$GUI" "$plist"; then
        sleep 2
        run launchctl bootstrap "$GUI" "$plist" || NOT_LOADED+=("$t: launchctl bootstrap $GUI $plist")
    fi
done
if [[ ${#NOT_LOADED[@]} -gt 0 ]]; then
    printf '\nrehearse-login: these agents are NOT loaded; load each by hand:\n' >&2
    printf '  %s\n' "${NOT_LOADED[@]}" >&2
    exit 1
fi

# Ply windows open before the rehearsal: never touched.
PLY_BEFORE=" $(pgrep -x ply 2>/dev/null | tr '\n' ' ')"

# Close the Ply windows this rehearsal opened (pids not in PLY_BEFORE).
close_own_ply_windows() {
    local pid
    for pid in $(pgrep -x ply 2>/dev/null); do
        [[ "$PLY_BEFORE" == *" $pid "* ]] && continue
        printf '  closing the Ply window the rehearsal opened (pid %s)\n' "$pid"
        kill -TERM "$pid" 2>/dev/null || true
    done
}

step "every app that was open, as LaunchServices does at login"
for a in "${OPEN_APPS[@]}"; do
    IFS='|' read -r t app <<< "$a"
    id="$(bundle_id "$app")"
    # Ply twice: two windows on one session is the fault this catches.
    times=1
    [[ "$t" == "ply" ]] && times=2
    for (( n=1 ; n<=times ; n++ )); do
        if [[ -n "$id" ]]; then
            run open -n -b "$id"
        else
            run open -n -a "$app"
        fi
    done
done

step "klug doctor --login"
if [[ "$DRY" == "1" ]]; then
    printf '  would run: %s doctor --login\n' "$ROOT/klug"
    printf '\nrehearse-login: --dry-run: nothing was restarted, opened or checked\n'
    exit 0
fi
# The daemons and the windows need a moment to come up, as they do at login.
sleep 10
"$ROOT/klug" doctor --login
code=$?
step "the Ply windows the rehearsal opened are closed again"
close_own_ply_windows
printf '\nrehearse-login: %s\n' \
    "$( [[ $code -eq 0 ]] && echo "a login would be clean (klug doctor found nothing)" \
        || echo "klug doctor found something; see the lines above and ${KLUG_HOME:-$HOME/.klugutils}/logs/login.log" )"
exit $code
