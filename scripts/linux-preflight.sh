#!/usr/bin/env bash
# linux-preflight.sh: is this Linux desktop ready for a klugutils install?
# Read-only, safe on a live desktop: it starts no GUI, opens no window,
# signals nothing, writes nothing, and never asks the keyring anything that
# could prompt. Run it over ssh on the box itself:
#
#   ssh megabox 'bash -s' < scripts/linux-preflight.sh
#   scripts/linux-preflight.sh            (on the box)
#
# It reports, each with a verdict line (ok / WARN / UNSAFE):
#   - the desktop session: the window manager and the DISPLAY and session
#     bus its processes use (read from /proc/<pid>/environ of the user's
#     own processes; nothing connects to the display);
#   - the login keyring: the default Secret Service collection's `Locked`
#     property, read with busctl on that bus only when org.freedesktop.secrets
#     already has an owner (NameHasOwner first, then --auto-start=no: a read
#     never starts gnome-keyring and never prompts): Unlocked, Locked, no
#     default collection, or no service;
#   - a keyring dialog up right now (a gcr-prompter process);
#   - gnome-keyring-daemon processes: how many, on which bus (more than one
#     is a stray, e.g. left by a test);
#   - the klugutils binaries installed (~/.local/bin, ~/.cargo/bin,
#     ~/.local/lib/ermine) and their versions: `--version` of the CLIs only
#     (kludge, issei, yoink, pluck, tatami, ermine-cli), bounded by a 5 s
#     timeout, in an empty environment (no HOME, no runtime dir, no session
#     bus, no DISPLAY); GUIs and daemons (ply, plyd, ply-ai, tatamid, ermine)
#     are never run: their size and date, and Ply's .plyd.version;
#   - the klugutils processes running (pid, age, memory, command);
#   - the load average, the CPUs, the free memory and swap.
# Exit 0 when nothing is UNSAFE, else 1. UNSAFE: the login keyring is
# Locked, a keyring dialog is up, the session bus cannot be found, less
# than 1 GB of memory available, a load over twice the CPUs.
set -u
export LC_ALL=C

ok=0 warn=0 unsafe=0
VERDICTS=()
verdict() { # level item detail
    VERDICTS+=("$(printf '%-6s %-22s %s' "$1" "$2" "$3")")
    case $1 in ok) ok=$((ok + 1)) ;; WARN) warn=$((warn + 1)) ;; UNSAFE) unsafe=$((unsafe + 1)) ;; esac
}
section() { printf '\n== %s\n' "$*"; }
env_of() { # pid var: the value of var in the process's environment
    tr '\0' '\n' <"/proc/$1/environ" 2>/dev/null | sed -n "s/^$2=//p" | head -1
}
me=$(id -u)
mine() { # pids of my processes whose comm is exactly $1
    local f pid
    for f in /proc/[0-9]*/comm; do
        pid=${f#/proc/}
        pid=${pid%/comm}
        [[ $(stat -c %u "/proc/$pid" 2>/dev/null) == "$me" ]] || continue
        [[ $(cat "$f" 2>/dev/null) == "$1" ]] && echo "$pid"
    done
}
age() { ps -o etime= -p "$1" 2>/dev/null | tr -d ' '; }
rss_mb() { awk '/^VmRSS/ {printf "%d", $2 / 1024}' "/proc/$1/status" 2>/dev/null; }
cmdline() { tr '\0' ' ' <"/proc/$1/cmdline" 2>/dev/null | cut -c1-140; }

echo "linux-preflight on $(uname -n) at $(date '+%F %T %Z'), uid $me; read-only"

# --- the desktop session -------------------------------------------------------
section "desktop session"
wm="" wm_pid=""
for c in tatamid dwm openbox i3 bspwm awesome xmonad sway kwin_x11 xfwm4 mutter gnome-shell; do
    p=$(mine "$c" | head -1)
    [[ -n $p ]] && { wm=$c wm_pid=$p; break; }
done
if [[ -n $wm ]]; then
    echo "window manager: $wm (pid $wm_pid, up $(age "$wm_pid"))"
    verdict ok "window manager" "$wm, pid $wm_pid"
else
    echo "window manager: none of mine found"
    verdict WARN "window manager" "none found (tatamid, dwm, ...)"
fi
# The session's DISPLAY and bus, from the user's own desktop processes.
desk_display="" desk_bus="" desk_from=""
for c in "$wm" ply plyd pluck tatamid dwm st xterm; do
    [[ -n $c ]] || continue
    for p in $(mine "$c"); do
        d=$(env_of "$p" DISPLAY)
        b=$(env_of "$p" DBUS_SESSION_BUS_ADDRESS)
        if [[ -n $d && -z $desk_display ]]; then desk_display=$d desk_from="$c ($p)"; fi
        if [[ -n $b && -z $desk_bus ]]; then desk_bus=$b; fi
    done
done
echo "DISPLAY of the desktop: ${desk_display:-unknown} (from ${desk_from:-no process})"
echo "DISPLAY of this shell: ${DISPLAY:-unset}"
uid_bus="unix:path=/run/user/$me/bus"
[[ -S /run/user/$me/bus ]] || uid_bus=""
echo "session bus of the desktop: ${desk_bus:-not in its environment}"
echo "user bus (systemd): ${uid_bus:-none}"
bus=${desk_bus:-$uid_bus}
if [[ -n $desk_display ]]; then
    verdict ok "display" "the desktop is on $desk_display (never opened here)"
else
    verdict WARN "display" "no desktop process names a DISPLAY"
fi

# --- the login keyring ----------------------------------------------------------
section "login keyring (Secret Service)"
bc() { DBUS_SESSION_BUS_ADDRESS=$bus timeout 5 busctl --user --timeout=3 --auto-start=no \
    --allow-interactive-authorization=no "$@"; }
if [[ -z $bus ]]; then
    echo "no session bus found"
    verdict UNSAFE "login keyring" "no session bus found: the products would run with their stores closed"
else
    echo "bus: $bus"
    owner=$(bc call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner \
        s org.freedesktop.secrets 2>&1)
    activatable=$(bc call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
        ListActivatableNames 2>/dev/null | grep -o '"org.freedesktop.secrets"' | head -1)
    if [[ $owner == "b true" ]]; then
        spid=$(bc call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus \
            GetConnectionUnixProcessID s org.freedesktop.secrets 2>/dev/null | awk '{print $2}')
        echo "org.freedesktop.secrets: owned by pid ${spid:-?} ($(cat "/proc/${spid:-0}/comm" 2>/dev/null || echo '?'))"
        prop=$(bc get-property org.freedesktop.secrets /org/freedesktop/secrets/aliases/default \
            org.freedesktop.Secret.Collection Locked 2>&1)
        echo "default collection Locked: $prop"
        case $prop in
        "b false") verdict ok "login keyring" "Unlocked" ;;
        "b true") verdict UNSAFE "login keyring" "Locked: unlock it at login (pam_gnome_keyring) before installing; the products run with closed stores until then" ;;
        *"No such"* | *UnknownObject* | *"Unknown object"* | *"not found"* | *"does not exist"*)
            verdict WARN "login keyring" "no default collection (the alias names none that exists): Ply keeps a 0600 key file, Kludge, Issei, Pluck, Yoink and Ermine run with closed stores, and an installer's unlock step at the terminal puts up gcr's new-keyring dialog (it grabs the keyboard): make the login keyring first" ;;
        *) verdict UNSAFE "login keyring" "the service did not answer a property read: $prop" ;;
        esac
    elif [[ $owner == "b false" ]]; then
        echo "org.freedesktop.secrets: no owner${activatable:+ (activatable: the first request would start one)}"
        verdict WARN "login keyring" "no Secret Service running${activatable:+ (D-Bus would start gnome-keyring on the first request, with its keyring locked)}"
    else
        echo "bus did not answer: $owner"
        verdict UNSAFE "login keyring" "the session bus did not answer: $owner"
    fi
fi
prompters=$(mine gcr-prompter | tr '\n' ' ')
if [[ -n $prompters ]]; then
    echo "gcr-prompter running: $prompters"
    verdict UNSAFE "keyring dialog" "gcr-prompter is up now (pid $prompters): a dialog holds the keyboard"
else
    verdict ok "keyring dialog" "none up"
fi
section "gnome-keyring-daemon processes"
gk=$(mine gnome-keyring-d)
n=0
for p in $gk; do
    n=$((n + 1))
    echo "pid $p, ppid $(ps -o ppid= -p "$p" | tr -d ' '), up $(age "$p"), $(rss_mb "$p") MB," \
        "bus $(env_of "$p" DBUS_SESSION_BUS_ADDRESS | cut -c1-60), runtime $(env_of "$p" XDG_RUNTIME_DIR): $(cmdline "$p")"
done
((n == 0)) && echo "none"
if ((n > 1)); then
    verdict WARN "gnome-keyring-daemon" "$n running: all but the session's are strays (none signalled here)"
else
    verdict ok "gnome-keyring-daemon" "$n running"
fi

# --- installed binaries ------------------------------------------------------------
section "klugutils binaries installed"
quiet_version() { # an empty world: no home, no runtime dir, no bus, no display
    env -i PATH=/usr/bin:/bin HOME=/nonexistent XDG_RUNTIME_DIR=/nonexistent \
        DBUS_SESSION_BUS_ADDRESS=disabled: TERM=dumb timeout -k 1 5 "$1" --version </dev/null 2>&1 | head -1 | cut -c1-100
}
installed=0
for spec in ply:gui plyd:daemon ply-ai:daemon tatami:cli tatamid:daemon kludge:cli kl:link issei:cli \
    pluck:cli yoink:cli ermine:gui ermine-cli:cli; do
    b=${spec%%:*} kind=${spec#*:}
    for dir in "$HOME/.local/bin" "$HOME/.cargo/bin"; do
        f=$dir/$b
        [[ -e $f || -L $f ]] || continue
        installed=$((installed + 1))
        info="$(stat -Lc '%s bytes, %y' "$f" 2>/dev/null | cut -d. -f1)"
        case $kind in
        cli) v=$(quiet_version "$f") ;;
        link) v="-> $(readlink "$f")" ;;
        *) v="(not run: $kind)" ;;
        esac
        printf '%-11s %-30s %s; %s\n' "$b" "${f/#$HOME/~}" "$v" "$info"
    done
done
[[ -f $HOME/.local/bin/.plyd.version ]] && echo "ply: .plyd.version says $(head -c 80 "$HOME/.local/bin/.plyd.version")"
[[ -d $HOME/.local/lib/ermine ]] && echo "ermine bundle: ~/.local/lib/ermine ($(stat -c '%y' "$HOME/.local/lib/ermine" | cut -d. -f1))"
[[ -f $HOME/.config/systemd/user/pluck.service ]] && echo "pluck.service: ~/.config/systemd/user/pluck.service"
verdict ok "binaries" "$installed klugutils binaries found"

# --- running ----------------------------------------------------------------------
section "klugutils processes running"
nrun=0
for c in ply plyd ply-ai tatamid kludge kl issei pluck yoink ermine ermine-helper; do
    for p in $(mine "$c"); do
        nrun=$((nrun + 1))
        printf 'pid %-8s %-13s up %-12s %6s MB  %s\n' "$p" "$c" "$(age "$p")" "$(rss_mb "$p")" "$(cmdline "$p")"
    done
done
((nrun == 0)) && echo "none"
verdict ok "running" "$nrun klugutils processes (listed, not touched)"

# --- the machine ---------------------------------------------------------------------
section "machine"
read -r l1 l5 l15 _ </proc/loadavg
cpus=$(nproc)
avail=$(awk '/^MemAvailable/ {printf "%d", $2 / 1024}' /proc/meminfo)
total=$(awk '/^MemTotal/ {printf "%d", $2 / 1024}' /proc/meminfo)
swapf=$(awk '/^SwapFree/ {printf "%d", $2 / 1024}' /proc/meminfo)
swapt=$(awk '/^SwapTotal/ {printf "%d", $2 / 1024}' /proc/meminfo)
echo "load $l1 $l5 $l15 on $cpus CPUs; memory available $avail of $total MB; swap free $swapf of $swapt MB"
if awk -v l="$l1" -v c="$cpus" 'BEGIN {exit !(l > 2 * c)}'; then
    verdict UNSAFE "load" "$l1 on $cpus CPUs"
elif awk -v l="$l1" -v c="$cpus" 'BEGIN {exit !(l > c)}'; then
    verdict WARN "load" "$l1 on $cpus CPUs"
else
    verdict ok "load" "$l1 $l5 $l15 on $cpus CPUs"
fi
if ((avail < 1024)); then
    verdict UNSAFE "memory" "$avail MB available"
elif ((avail < 4096)); then
    verdict WARN "memory" "$avail MB available"
else
    verdict ok "memory" "$avail MB available of $total MB"
fi

section "verdict"
printf '%s\n' "${VERDICTS[@]}"
echo "-- $ok ok, $warn WARN, $unsafe UNSAFE: $( ((unsafe == 0)) && echo 'nothing makes an install unsafe' || echo 'NOT safe to install')"
((unsafe == 0))
