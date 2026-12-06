#!/bin/sh
# System stats for tatami's `info` sheet (alt+i): one "label<TAB>value"
# line per row. Point the config at it:
#
#   [info]
#   command = "~/.local/share/tatami/sysinfo.sh"
#
# The sheet sorts the rows out itself: `host` and `time` make its header,
# a value with a "used / total" pair or a percentage in it is drawn as a
# bar (cpu and ram with a line of their last minute under it), anything
# else is a plain row at the bottom. A third field says it outright:
# `bar`, `history` (a bar with that line) or `plain`.
#
# Linux. Every row is optional: a tool that is not installed just leaves
# its row out. Edit freely; the sheet shows whatever this prints.

row() {
  [ -n "$2" ] || return 0
  if [ -n "$3" ]; then printf '%s\t%s\t%s\n' "$1" "$2" "$3"; else printf '%s\t%s\n' "$1" "$2"; fi
}

row host "$(uname -n)  ·  up $(uptime -p 2>/dev/null | sed 's/^up //')"

# CPU: busy share between two readings of /proc/stat, 200 ms apart.
cpu() { awk '/^cpu /{print $2+$3+$4+$7+$8, $2+$3+$4+$5+$6+$7+$8}' /proc/stat; }
set -- $(cpu); sleep 0.2; set -- "$@" $(cpu)
pct=$(awk -v a="$1" -v b="$2" -v c="$3" -v d="$4" 'BEGIN{ if (d>b) printf "%d%%", (c-a)*100/(d-b) }')
temp=""
for h in /sys/class/hwmon/hwmon*; do
  case "$(cat "$h/name" 2>/dev/null)" in
    k10temp|coretemp|zenpower) temp="$(awk '{printf "%d°C", $1/1000}' "$h/temp1_input" 2>/dev/null)"; break ;;
  esac
done
[ -n "$pct" ] && row cpu "$pct${temp:+  ·  $temp}  ·  load $(cut -d' ' -f1-3 /proc/loadavg)" history

row ram "$(awk '/^MemTotal/{t=$2} /^MemAvailable/{a=$2} END{printf "%.1f / %.1f GiB", (t-a)/1048576, t/1048576}' /proc/meminfo)" history
row disk "$(df -h / | awk 'NR==2{print $3 " / " $2 "  (" $5 ")"}')"

# GPU memory, where the driver publishes it (amdgpu does): the first
# card that has the counters, VRAM and GTT a bar each. A full VRAM pool
# takes the X server down.
for d in /sys/class/drm/card*/device; do
  [ -r "$d/mem_info_vram_total" ] || continue
  row vram "$(cat "$d/mem_info_vram_used" "$d/mem_info_vram_total" 2>/dev/null |
    awk 'NR==1{u=$1} NR==2{printf "%.1f / %.1f GiB", u/1073741824, $1/1073741824}')" bar
  row gtt "$(cat "$d/mem_info_gtt_used" "$d/mem_info_gtt_total" 2>/dev/null |
    awk 'NR==1{u=$1} NR==2{printf "%.1f / %.0f GiB", u/1073741824, $1/1073741824}')" bar
  break
done

if command -v wpctl >/dev/null 2>&1; then
  row volume "$(wpctl get-volume @DEFAULT_AUDIO_SINK@ 2>/dev/null | awk '{printf "%d%%%s", $2*100, ($3=="[MUTED]" ? "  muted" : "")}')"
fi

# Network: every interface that is up and has an address.
ip -o -4 addr show scope global 2>/dev/null | while read -r _ dev _ addr _; do
  ssid=""
  case "$dev" in wl*) ssid="$(iwctl station "$dev" show 2>/dev/null | awk '/Connected network/{print $3}')" ;; esac
  row "$dev" "${addr%/*}${ssid:+  ·  $ssid}" plain
done

if command -v podman >/dev/null 2>&1; then
  row podman "$(podman ps -q 2>/dev/null | wc -l | tr -d ' ') running" plain
fi
if pgrep -x aalpaca >/dev/null 2>&1; then row aalpaca "serving" plain; fi

row time "$(date '+%A %-d %B   %H:%M')"
