#!/bin/bash
# One-time upgrade of every product to the security-pass versions, in the
# right order, on a Mac you are sitting at. See docs/upgrade-all.md.
#
#   scripts/upgrade-all.sh            run every step (skips what is done)
#   scripts/upgrade-all.sh --check    only show what would happen
#   scripts/upgrade-all.sh --from kludge   start at a step (after a stop)
#
# Steps: pluck key tatami kludge issei ply ermine seal signing
#
# Each product's own installer does the real work (backup, prove the key,
# swap, check, roll back on failure). This script only runs them in order,
# waits for you between them, and checks each one before going on. It never
# reads or prints a key, a passphrase or the recovery secret.
set -u

# What each product should end at.
PLUCK_WANT=3.17.3
TATAMI_WANT=1.3.4
KLUDGE_WANT=7.2.0
ISSEI_WANT=2.0.6
PLY_WANT=3.0.4
ERMINE_WANT=2.0.1

PLUCK_DIR=${PLUCK_DIR:-$HOME/source/rust/clippro/pluck}
TATAMI_DIR=${TATAMI_DIR:-$HOME/source/rust/aerospace}
KLUDGE_DIR=${KLUDGE_DIR:-$HOME/source/rust/kludge}
ISSEI_DIR=${ISSEI_DIR:-$HOME/source/rust/projectrunner}
PLY_DIR=${PLY_DIR:-$HOME/source/rust/plyterm}
RECOVERY_PUB=${DHISHUMB_RECOVERY_PUB:-$HOME/.config/dhishumb/recovery.pub}

STEPS="pluck key tatami kludge issei ply ermine seal signing"
CHECK=0
FROM=pluck

bold() { printf '\n\033[1m%s\033[0m\n' "$*"; }
info() { printf '  %s\n' "$*"; }
ok() { printf '  \033[32mok\033[0m %s\n' "$*"; }
warn() { printf '  \033[33m!!\033[0m %s\n' "$*"; }
stop() {
    printf '\n\033[31mStopped at step "%s":\033[0m %s\n' "$1" "$2"
    printf 'Nothing after this step was touched. Fix it, then run:\n'
    printf '  %s --from %s\n' "$0" "$1"
    exit 1
}
pause() {
    [ "$CHECK" = 1 ] && return 0
    printf '\n  %s ' "${1:-Press Return to go on (Ctrl+c stops here).}"
    read -r _
}

while [ $# -gt 0 ]; do
    case "$1" in
        --check) CHECK=1 ;;
        --from)
            shift
            FROM=${1:-}
            case " $STEPS " in *" $FROM "*) ;; *) echo "unknown step: $FROM (steps: $STEPS)"; exit 2 ;; esac
            ;;
        -h | --help) sed -n '2,15p' "$0"; exit 0 ;;
        *) echo "unknown option: $1"; exit 2 ;;
    esac
    shift
done

# The first x.y.z in a --version line (Kludge prints a banner first).
version_of() {
    command -v "$1" >/dev/null 2>&1 || { echo none; return; }
    "$1" --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -1
}

# ver_ge A B: A >= B for x.y.z.
ver_ge() {
    [ "$1" = none ] && return 1
    awk -v a="$1" -v b="$2" 'BEGIN {
        split(a, x, "."); split(b, y, ".")
        for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 0; if (x[i] + 0 < y[i] + 0) exit 1 }
        exit 0 }'
}

# A clean repo, so checking out a release cannot lose work.
repo_ready() {
    local name=$1 dir=$2
    [ -d "$dir/.git" ] || { warn "$name: no checkout at $dir (set ${name}_DIR=... if it is elsewhere)"; return 1; }
    if [ -n "$(git -C "$dir" status --porcelain --untracked-files=no)" ]; then
        warn "$name: $dir has uncommitted changes; commit or stash them first"
        return 1
    fi
    return 0
}

# Check out tag $2 in $1 for the install, and go back to the branch after.
with_tag() {
    local dir=$1 tag=$2
    shift 2
    local back
    back=$(git -C "$dir" symbolic-ref -q --short HEAD || git -C "$dir" rev-parse HEAD)
    git -C "$dir" fetch -q --tags origin || return 1
    git -C "$dir" -c advice.detachedHead=false checkout -q "$tag" || return 1
    (cd "$dir" && "$@")
    local rc=$?
    git -C "$dir" -c advice.detachedHead=false checkout -q "$back"
    return $rc
}

# Should step $1 run, given --from?
reached=0
runs() {
    [ "$1" = "$FROM" ] && reached=1
    [ "$reached" = 1 ]
}

# ---------------------------------------------------------------- preflight
bold "Upgrade every product to the security-pass versions"
if [ -n "${SSH_CONNECTION:-}${SSH_TTY:-}" ]; then
    echo "Run this at the Mac, not over SSH: each install asks the Keychain once."
    exit 1
fi
[ "$(uname -s)" = Darwin ] || { echo "macOS only."; exit 1; }
printf '  %-8s %-10s %s\n' product now wants
for p in pluck:PLUCK tatami:TATAMI kludge:KLUDGE issei:ISSEI ply:PLY ermine:ERMINE; do
    bin=${p%%:*}
    var=${p##*:}_WANT
    printf '  %-8s %-10s %s\n' "$bin" "$(version_of "$bin")" "${!var}"
done
info "Recovery key: $([ -f "$RECOVERY_PUB" ] && echo "exists ($RECOVERY_PUB)" || echo "none yet (step 2 makes it)")"
info "Every Keychain prompt: enter your login password and choose Always Allow."
info "Deny, or any failure, leaves that product exactly as it was."
if [ "$CHECK" = 1 ]; then
    info "(--check: nothing will be installed)"
else
    pause "Press Return to start at step \"$FROM\" (Ctrl+c to stop)."
fi

# ------------------------------------------------------------------- 1 pluck
if runs pluck; then
    bold "1/9  Pluck $PLUCK_WANT"
    now=$(version_of pluck)
    if ver_ge "$now" "$PLUCK_WANT"; then
        ok "already $now"
    elif [ "$CHECK" = 1 ]; then
        info "would: git pull in $PLUCK_DIR, then scripts/install.sh --upgrade"
    else
        repo_ready PLUCK "$PLUCK_DIR" || stop pluck "the Pluck checkout is not ready"
        info "Prompts: maybe 'codesign wants to use pluck-codesign', then Pluck's store key."
        (cd "$PLUCK_DIR" && git pull -q && ./scripts/install.sh --upgrade) || stop pluck "Pluck's installer failed (its last lines say why)"
        ver_ge "$(version_of pluck)" "$PLUCK_WANT" || stop pluck "pluck --version is not $PLUCK_WANT after the install"
        pluck doctor 2>/dev/null | grep -E '^(store key|\.key file|recovery):' | sed 's/^/  /'
        ok "Pluck $(version_of pluck)"
    fi
fi

# --------------------------------------------------------------------- 2 key
if runs key; then
    bold "2/9  Your recovery key for this Mac"
    if [ -f "$RECOVERY_PUB" ]; then
        ok "one exists already: $(head -c 20 "$RECOVERY_PUB")... (pluck recovery rotate replaces it)"
    elif [ "$CHECK" = 1 ]; then
        info "would: wait for you to create it in Pluck > Settings > Security"
    else
        info "Make it yourself, so the secret is seen only by you:"
        info "  1. Open Pluck > Settings > Security > Create recovery key"
        info "     (or run 'pluck recovery create' in another terminal window)."
        info "  2. It shows AGE-SECRET-KEY-1... once: Ctrl+e shows it, Ctrl+c copies it"
        info "     (kept out of Pluck's history)."
        info "  3. Save it in your password manager as 'Recovery key: <this Mac>'."
        info "     Use a different key on each Mac."
        while [ ! -f "$RECOVERY_PUB" ]; do
            pause "Press Return once it is created and saved."
            [ -f "$RECOVERY_PUB" ] || warn "no $RECOVERY_PUB yet; create it first"
        done
        ok "recovery key created; each product below seals to it on its first start"
    fi
fi

# ------------------------------------------------------------------ 3 tatami
if runs tatami; then
    bold "3/9  Tatami $TATAMI_WANT"
    now=$(version_of tatami)
    if ver_ge "$now" "$TATAMI_WANT"; then
        ok "already $now"
    elif [ "$CHECK" = 1 ]; then
        info "would: install v$TATAMI_WANT from $TATAMI_DIR"
    else
        repo_ready TATAMI "$TATAMI_DIR" || stop tatami "the Tatami checkout is not ready"
        with_tag "$TATAMI_DIR" "v$TATAMI_WANT" scripts/install.sh --upgrade || stop tatami "Tatami's installer failed"
        ver_ge "$(version_of tatami)" "$TATAMI_WANT" || stop tatami "tatami --version is not $TATAMI_WANT"
        ok "Tatami $(version_of tatami)"
    fi
fi

# ------------------------------------------------------------------ 4 kludge
if runs kludge; then
    bold "4/9  Kludge $KLUDGE_WANT"
    now=$(version_of kludge)
    if ver_ge "$now" "$KLUDGE_WANT"; then
        ok "already $now"
    elif [ "$CHECK" = 1 ]; then
        info "would: install v$KLUDGE_WANT from $KLUDGE_DIR (encrypts its store; restarts its server)"
    else
        repo_ready KLUDGE "$KLUDGE_DIR" || stop kludge "the Kludge checkout is not ready"
        info "Save open work in Kludge: its server restarts. It may ask 'restart now? [y/N]'."
        info "The first 7.x install encrypts the store; the old copy is kept until the check passes."
        pause
        with_tag "$KLUDGE_DIR" "v$KLUDGE_WANT" ./scripts/install.sh --upgrade || stop kludge "Kludge's installer failed or was answered No"
        ver_ge "$(version_of kludge)" "$KLUDGE_WANT" || stop kludge "kludge --version is not $KLUDGE_WANT"
        kludge db list 2>/dev/null | grep -E '^(store|recovery):' | sed 's/^/  /'
        ok "Kludge $(version_of kludge)"
    fi
fi

# ------------------------------------------------------------------- 5 issei
if runs issei; then
    bold "5/9  Issei $ISSEI_WANT"
    now=$(version_of issei)
    if ver_ge "$now" "$ISSEI_WANT"; then
        ok "already $now"
    elif [ "$CHECK" = 1 ]; then
        info "would: install v$ISSEI_WANT from $ISSEI_DIR (encrypts its store)"
    else
        repo_ready ISSEI "$ISSEI_DIR" || stop issei "the Issei checkout is not ready"
        while pgrep -x issei >/dev/null 2>&1; do
            warn "Issei is running: quit it (and let any launch finish) first"
            pause "Press Return once Issei is quit."
        done
        info "Prompts: maybe your password to trust 'issei-codesign' (first time), then the store key."
        with_tag "$ISSEI_DIR" "v$ISSEI_WANT" ./scripts/install.sh --upgrade || stop issei "Issei's installer failed (nothing was installed)"
        ver_ge "$(version_of issei)" "$ISSEI_WANT" || stop issei "issei --version is not $ISSEI_WANT"
        ok "Issei $(version_of issei)"
    fi
fi

# --------------------------------------------------------------------- 6 ply
if runs ply; then
    bold "6/9  Ply $PLY_WANT"
    now=$(version_of ply)
    if ver_ge "$now" "$PLY_WANT"; then
        ok "already $now"
    elif [ "$CHECK" = 1 ]; then
        info "would: install v$PLY_WANT from $PLY_DIR (shells and tabs carry over)"
    else
        repo_ready PLY "$PLY_DIR" || stop ply "the Ply checkout is not ready"
        info "Prompt: 'plyd wants to use ... dev.dhishumb.ply'. If nobody answers in 2 minutes,"
        info "Ply stays on the old build untouched; just run this step again."
        with_tag "$PLY_DIR" "v$PLY_WANT" env PLY_SKIP_MACAPP=1 ./scripts/install.sh --upgrade || stop ply "Ply's installer failed (the old Ply keeps running)"
        ver_ge "$(version_of ply)" "$PLY_WANT" || stop ply "ply --version is not $PLY_WANT"
    fi
    if [ "$CHECK" = 0 ] && command -v ply >/dev/null 2>&1; then
        state=$(ply store status 2>&1 | head -1)
        case "$state" in
            "state: open"*) ok "$state" ;;
            *)
                warn "$state"
                info "Running 'ply store unlock' (choose Always Allow): it puts your saved layout back."
                ply store unlock || stop ply "ply store unlock did not open the state; nothing was deleted"
                ;;
        esac
    fi
fi

# ------------------------------------------------------------------ 7 ermine
if runs ermine; then
    bold "7/9  Ermine $ERMINE_WANT"
    now=$(version_of ermine)
    if ver_ge "$now" "$ERMINE_WANT"; then
        ok "already $now"
    elif [ "$CHECK" = 1 ]; then
        info "would: download the v$ERMINE_WANT release, check its sha256, run its installer"
    else
        [ "$(uname -m)" = arm64 ] || stop ermine "this Mac is not arm64; get the right Ermine build by hand"
        gh auth status >/dev/null 2>&1 || stop ermine "gh is not logged in (gh auth login), and the release is private"
        info "Ermine saves its windows, restarts and puts them back. Sites sign you out once."
        info "Prompts: your password to trust 'ermine-codesign' (first time), then up to 2 Keychain prompts."
        tmp=$(mktemp -d)
        (
            cd "$tmp" || exit 1
            gh release download "v$ERMINE_WANT" -R dhishumb/ermine -p '*aarch64-apple-darwin.tar.gz*' || exit 1
            for f in *.sha256; do [ -f "$f" ] && { shasum -a 256 -c "$f" || exit 1; }; done
            tar xzf "ermine-$ERMINE_WANT-aarch64-apple-darwin.tar.gz" || exit 1
            cd "ermine-$ERMINE_WANT-aarch64-apple-darwin" || exit 1
            ERMINE_BUNDLE=. ./scripts/install.sh --upgrade
        )
        rc=$?
        rm -rf "$tmp"
        [ $rc = 0 ] || stop ermine "Ermine's download, checksum or installer failed (the old Ermine keeps running)"
        ver_ge "$(version_of ermine)" "$ERMINE_WANT" || stop ermine "ermine --version is not $ERMINE_WANT"
        ok "Ermine $(version_of ermine)"
    fi
fi

# -------------------------------------------------------------------- 8 seal
if runs seal; then
    bold "8/9  Every product sealed to the recovery key"
    if [ "$CHECK" = 1 ]; then
        info "would: seal each product (public half only) and show pluck recovery status"
    elif [ ! -f "$RECOVERY_PUB" ]; then
        warn "no recovery key yet: run $0 --from key"
    else
        command -v pluck >/dev/null && pluck store seal >/dev/null 2>&1
        command -v kludge >/dev/null && kludge db seal >/dev/null 2>&1
        command -v issei >/dev/null && issei store seal >/dev/null 2>&1
        command -v ply >/dev/null && ply store seal >/dev/null 2>&1
        command -v ermine >/dev/null && ermine store seal >/dev/null 2>&1
        pluck recovery status 2>&1 | sed 's/^/  /'
        if pluck recovery status 2>&1 | grep -E '^ ' | grep -vq 'sealed to the current key'; then
            warn "a product above is not sealed; its line says why (or run its 'store seal')"
        else
            ok "every product can be recovered with this Mac's recovery key"
        fi
    fi
fi

# ----------------------------------------------------------------- 9 signing
if runs signing; then
    bold "9/9  Narrow the old signing keys (once per Mac, by hand)"
    info "Only codesign should be able to use them. In Keychain Access:"
    info "  login > My Certificates > click the arrow by the certificate >"
    info "  double-click its private key > Access Control >"
    info "  'Confirm before allowing access' > Save Changes (your password)."
    info "Do it for: pluck-codesign, pyre-codesign (Ply's), tatami-codesign."
    info "(Kludge, Issei and Ermine made theirs narrow already.)"
    info "Don't delete any key or certificate."
    if [ "$CHECK" = 0 ]; then
        open -a "Keychain Access" 2>/dev/null || open "/System/Library/CoreServices/Applications/Keychain Access.app"
    fi
fi

bold "Done."
[ "$CHECK" = 1 ] && info "(that was --check: nothing was installed)"
exit 0
