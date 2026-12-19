#!/usr/bin/env bash
# The hand-run proof that one Python process importing a pyo3 extension
# can be debugged by debugpy and lldb-dap at the same time (README.md).
#
#   products/kludge/tests/native-debug/run-in-container.sh [--lldb apt-llvm|debian] [--llvm N]
#
#   --lldb apt-llvm  (default) lldb-N from apt.llvm.org, which ships lldb-dap-N
#   --lldb debian    bookworm's own lldb (14), which ships lldb-vscode-14
#   --llvm N         the apt.llvm.org toolchain (default 23)
#
# On the host this only runs `podman run --rm` on rust:1-bookworm with this
# folder mounted read-only; everything else - the build, the app, every
# debugger - runs inside that container, against the container's own
# processes. The inside half (--inside) refuses to run outside a container.
# Needs podman and network in the container (apt, crates.io, PyPI).
# Exit 0 when every run passes: the extension loaded after lldb attached,
# before, and before with rustc's LLDB formatters loaded.

set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
IMAGE="${NATIVE_DEBUG_IMAGE:-docker.io/library/rust:1-bookworm}"
LLDB_SOURCE="apt-llvm"
LLVM_VERSION="23"
INSIDE=0

while [ $# -gt 0 ]; do
  case "$1" in
    --lldb) LLDB_SOURCE="${2:-}"; shift 2 ;;
    --llvm) LLVM_VERSION="${2:-}"; shift 2 ;;
    --inside) INSIDE=1; shift ;;
    -h|--help) awk 'NR > 1 && /^#/ { print; next } NR > 1 { exit }' "$0"; exit 0 ;;
    *) echo "run-in-container.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
case "$LLDB_SOURCE" in apt-llvm|debian) ;; *) echo "run-in-container.sh: --lldb apt-llvm|debian" >&2; exit 2 ;; esac
case "$LLVM_VERSION" in ''|*[!0-9]*) echo "run-in-container.sh: --llvm takes a number" >&2; exit 2 ;; esac

if [ "$INSIDE" = 0 ]; then
  command -v podman >/dev/null || { echo "run-in-container.sh: podman not found" >&2; exit 1; }
  # SYS_PTRACE: lldb attaches to a process it did not start. With Yama's
  # ptrace_scope 0 (podman machine's default) it also works without it;
  # with scope 1 it is needed. podman's default seccomp allows ptrace.
  exec podman run --rm --init \
    --cap-add=SYS_PTRACE \
    -v "$HERE:/src:ro" \
    "$IMAGE" bash /src/run-in-container.sh --inside --lldb "$LLDB_SOURCE" --llvm "$LLVM_VERSION"
fi

# ---------------------------------------------------------------- inside --
if [ ! -e /run/.containerenv ] && [ ! -e /.dockerenv ]; then
  echo "run-in-container.sh --inside: not in a container; refusing (it attaches a debugger)" >&2
  exit 1
fi

step() { printf '\n==== %s\n' "$*"; }
die() { echo "FAIL: $*"; exit 1; }

step "copy /src -> /work"
mkdir -p /work
tar -C /src --exclude=target --exclude=.venv --exclude=__pycache__ -cf - . | tar -C /work -xf -

step "apt: python3 python3-venv python3-dev + lldb ($LLDB_SOURCE)"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null || die "apt-get update"
PKGS=(python3 python3-venv python3-dev)
if [ "$LLDB_SOURCE" = apt-llvm ]; then
  mkdir -p /etc/apt/keyrings
  curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key -o /etc/apt/keyrings/apt-llvm.asc || die "llvm key"
  echo "deb [signed-by=/etc/apt/keyrings/apt-llvm.asc] http://apt.llvm.org/bookworm/ llvm-toolchain-bookworm-$LLVM_VERSION main" \
    > /etc/apt/sources.list.d/apt-llvm.list
  apt-get update -qq >/dev/null || die "apt-get update (apt.llvm.org)"
  PKGS+=("lldb-$LLVM_VERSION")
else
  PKGS+=(lldb)
fi
apt-get install -y -qq --no-install-recommends "${PKGS[@]}" >/tmp/apt.log 2>&1 \
  || { tail -20 /tmp/apt.log; die "apt-get install ${PKGS[*]}"; }

# The product's rule: lldb-dap on PATH, else lldb-vscode. Debian and
# apt.llvm.org name them with a version suffix.
LLDB_DAP=""
for c in lldb-dap /usr/bin/lldb-dap-* lldb-vscode /usr/bin/lldb-vscode-*; do
  p="$(command -v "$c" 2>/dev/null)" && [ -x "$p" ] && { LLDB_DAP="$p"; break; }
done
[ -n "$LLDB_DAP" ] || die "no lldb-dap or lldb-vscode installed"
echo "adapter: $LLDB_DAP -> $(readlink -f "$LLDB_DAP")"
dpkg-query -W -f='package: ${Package} ${Version}\n' 'lldb*' 'liblldb*' 2>/dev/null | grep -v '^package: [^ ]* $'
"$LLDB_DAP" --version 2>/dev/null | head -3 || true
for l in /usr/bin/lldb-[0-9]* /usr/bin/lldb; do [ -x "$l" ] && { "$l" --version | head -1; break; }; done
python3 --version; rustc --version; cargo --version

step "venv: debugpy + maturin; maturin develop (debug build)"
cd /work/app || die "no /work/app"
python3 -m venv .venv || die "venv"
.venv/bin/pip install -q debugpy maturin >/tmp/pip.log 2>&1 || { tail -20 /tmp/pip.log; die "pip install"; }
.venv/bin/python -c 'import debugpy; print("debugpy", debugpy.__version__)'
.venv/bin/maturin --version
cd /work/nativedemo || die "no /work/nativedemo"
VIRTUAL_ENV=/work/app/.venv PATH="/work/app/.venv/bin:$PATH" maturin develop >/tmp/maturin.log 2>&1 \
  || { tail -30 /tmp/maturin.log; die "maturin develop"; }
grep -E 'Compiling pyo3 v|Finished|Installed' /tmp/maturin.log
SO="$(/work/app/.venv/bin/python -c 'import nativedemo.nativedemo as m; print(m.__file__)' 2>/dev/null \
      || /work/app/.venv/bin/python -c 'import nativedemo as m; print(m.__file__)')"
echo "extension: $SO"
readelf -S "$SO" | grep -q '\.debug_info' || die "no .debug_info in $SO"
echo "extension has .debug_info (debug build)"
readelf --debug-dump=info "$SO" 2>/dev/null | grep -m2 -E 'DW_AT_(name|comp_dir).*(lib\.rs|/work/nativedemo)' || true

RESULT=0
run_one() { # label import_after port [dap_proof args...]
  local label="$1" after="$2" port="$3" log="/work/app-$1.log"
  shift 3
  step "run $label: app with NATIVEDEMO_IMPORT_AFTER=$after under debugpy on 127.0.0.1:$port"
  cd /work/app || return 1
  NATIVEDEMO_IMPORT_AFTER="$after" setsid .venv/bin/python -m debugpy --listen "127.0.0.1:$port" main.py >"$log" 2>&1 &
  local app=$!
  # Wait for the port to LISTEN without connecting to it: debugpy's adapter
  # serves the first client that connects, and a probe that connects and
  # hangs up takes that slot (the real client then gets no answer).
  local i=0 hexport
  hexport="$(printf '%04X' "$port")"
  until grep -qE "^ *[0-9]+: 0100007F:$hexport [0-9A-F]+:[0-9A-F]+ 0A " /proc/net/tcp; do
    i=$((i + 1)); [ $i -gt 100 ] && { echo "FAIL: debugpy never listened"; cat "$log"; kill -- -"$app" 2>/dev/null; return 1; }
    sleep 0.2
  done
  # Let the app import (early run) and print a tick or two first.
  sleep 2
  python3 /work/dap_proof.py --root /work --port "$port" --lldb-dap "$LLDB_DAP" --label "$label" \
    --app-log "$log" --trace "/work/trace-$label.jsonl" "$@"
  local rc=$?
  echo "--- app output ($log), last lines:"
  tail -6 "$log"
  if [ -s "/work/lldb-dap-$label.stderr" ]; then echo "--- lldb-dap stderr:"; tail -10 "/work/lldb-dap-$label.stderr"; fi
  kill -TERM -- -"$app" 2>/dev/null; sleep 0.5; kill -KILL -- -"$app" 2>/dev/null; wait "$app" 2>/dev/null
  [ $rc = 0 ] || RESULT=1
  return $rc
}

run_one late 15 5678   # the .so loads after lldb attached: pending, then resolved
run_one early 0 5679   # the .so already loaded at attach
# The same with rustc's LLDB formatters loaded through initCommands (what
# rust-lldb does), so a Vec shows its elements.
RUST_ETC="$(rustc --print sysroot)/lib/rustlib/etc"
if [ -f "$RUST_ETC/lldb_lookup.py" ]; then
  run_one formatters 0 5680 --rust-etc "$RUST_ETC"
else
  echo "no $RUST_ETC/lldb_lookup.py; formatters run skipped"
fi

step "result"
if [ $RESULT = 0 ]; then echo "ALL PASS (adapter $LLDB_DAP)"; else echo "SOME FAILED (adapter $LLDB_DAP)"; fi
exit $RESULT
