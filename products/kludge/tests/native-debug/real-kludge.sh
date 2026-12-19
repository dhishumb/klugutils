#!/usr/bin/env bash
# The hand-run check that Kludge itself debugs Python and Rust together:
# the debug-built `kludge` and `issei` of this checkout, in a Linux
# container, a work-shaped project (`acme/`: one Python app with its own
# venv that imports the `nativedemo` pyo3 extension built by `maturin
# develop`), `kludge debug --project acme` in a pty driven by keys
# (kludge-core `tests/scenarios/native_real.rs`). README.md says what it
# shows and how to read its output.
#
# Usage, from anywhere in the klugutils checkout (podman on the host):
#   products/kludge/tests/native-debug/real-kludge.sh [--case attach|blocked|install|all]
#
#   attach   (default) lldb-dap from apt.llvm.org, both scenarios: the
#            breakpoints, the pauses, <leader> d m, a detach and a stop
#            while Rust is stopped, the pane closed while stopped
#   blocked  as attach but without CAP_SYS_PTRACE and with Yama's
#            ptrace_scope 1 bound over /proc (when podman allows it): the
#            native side refused with its line, Python untouched
#   install  lldb-dap not installed; a stand-in `brew` on the scratch
#            PATH whose `install lldb` runs apt for lldb-N
#   all      the three, one container each
#
# Network inside the container only (apt, crates.io, PyPI). Each run's
# container is removed (--rm); the image is kept.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
IMAGE="${IMAGE:-docker.io/library/rust:1-bookworm}"
LLVM_VERSION="${LLVM_VERSION:-23}"
CASE=attach
INSIDE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --case) CASE="${2:-}"; shift 2 ;;
    --inside) INSIDE=1; shift ;;
    *) echo "real-kludge.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
case "$CASE" in attach|blocked|install|all) ;; *) echo "real-kludge.sh: --case attach|blocked|install|all" >&2; exit 2 ;; esac

if [ "$INSIDE" = 0 ]; then
  command -v podman >/dev/null || { echo "real-kludge.sh: podman not found" >&2; exit 1; }
  run_case() {
    local c="$1" caps=(--cap-add=SYS_PTRACE) extra=()
    if [ "$c" = blocked ]; then
      # No CAP_SYS_PTRACE, and Yama's scope 1 shown to the container (a
      # file bound over the proc entry: the kernel's own setting is the
      # VM's, never changed).
      local scope; scope="$(mktemp)"; echo 1 > "$scope"
      caps=()
      extra=(-v "$scope:/proc/sys/kernel/yama/ptrace_scope:ro")
    fi
    # KLUDGE_NATIVE_CACHE=1: the crates and the target dir in two named
    # volumes (kludge-native-cargo, kludge-native-target), kept between
    # runs; remove them with `podman volume rm` when done.
    if [ "${KLUDGE_NATIVE_CACHE:-0}" = 1 ]; then
      extra+=(-v kludge-native-cargo:/usr/local/cargo/registry -v kludge-native-target:/target)
    fi
    echo "==== case $c"
    podman run --rm --init ${caps[@]+"${caps[@]}"} ${extra[@]+"${extra[@]}"} \
      -v "$REPO:/src:ro" "$IMAGE" \
      bash /src/products/kludge/tests/native-debug/real-kludge.sh --inside --case "$c"
  }
  if [ "$CASE" = all ]; then
    rc=0
    for c in attach blocked install; do run_case "$c" || rc=1; done
    exit $rc
  fi
  run_case "$CASE"
  exit $?
fi

# ---------------------------------------------------------------- inside --
if [ ! -e /run/.containerenv ] && [ ! -e /.dockerenv ]; then
  echo "real-kludge.sh --inside: not in a container; refusing (it attaches a debugger)" >&2
  exit 1
fi
step() { printf '\n==== %s\n' "$*"; }
die() { echo "FAIL: $*"; exit 1; }
SRC="${SRC:-/src}"
WORK="${WORK:-/work}"
TARGET="${TARGET:-/target}"
export DEBIAN_FRONTEND=noninteractive

step "apt: build and app packages"
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends python3 python3-venv python3-dev libdbus-1-dev \
  pkg-config libssl-dev procps lsof >/tmp/apt.log 2>&1 || { tail -20 /tmp/apt.log; die apt; }
mkdir -p /etc/apt/keyrings
curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key -o /etc/apt/keyrings/apt-llvm.asc
echo "deb [signed-by=/etc/apt/keyrings/apt-llvm.asc] http://apt.llvm.org/bookworm/ llvm-toolchain-bookworm-$LLVM_VERSION main" \
  > /etc/apt/sources.list.d/apt-llvm.list
apt-get update -qq >/dev/null
if [ "$CASE" = install ]; then
  apt-get remove -y -qq "lldb-$LLVM_VERSION" >/dev/null 2>&1 || true
  ls /usr/bin/lldb-dap* 2>/dev/null && die "lldb-dap still installed"
  echo "lldb-dap: not installed (the stand-in brew installs lldb-$LLVM_VERSION)"
else
  apt-get install -y -qq --no-install-recommends "lldb-$LLVM_VERSION" >>/tmp/apt.log 2>&1 \
    || { tail -20 /tmp/apt.log; die "lldb-$LLVM_VERSION"; }
  "/usr/bin/lldb-dap-$LLVM_VERSION" --version 2>/dev/null | head -1 || true
fi
echo "ptrace_scope: $(cat /proc/sys/kernel/yama/ptrace_scope 2>/dev/null || echo none)"
grep CapEff /proc/self/status

step "build: debug issei, debug kludge (slim) and its scenarios"
mkdir -p "$WORK/src"
tar -C "$SRC" --exclude=target --exclude=.venv --exclude=__pycache__ -cf - shared products/kludge products/issei \
  | tar -C "$WORK/src" -xf -
# The vendored sqlite-vec's NEON code needs this with gcc on aarch64.
[ "$(uname -m)" = aarch64 ] && export CFLAGS="${CFLAGS:-} -flax-vector-conversions"
(cd "$WORK/src/products/issei" && CARGO_TARGET_DIR="$TARGET/issei" cargo build -q) || die "issei build"
(cd "$WORK/src/products/kludge" && CARGO_TARGET_DIR="$TARGET/kludge" \
  cargo test -q -p kludge-core --no-default-features --test scenarios --no-run) || die "kludge build"

step "project: acme with api's venv (debugpy, maturin) and nativedemo built by maturin develop"
ND="$WORK/src/products/kludge/tests/native-debug"
PROJ="$WORK/acme"
OPS="$WORK/ops/acme"
rm -rf "$PROJ" "$OPS"
mkdir -p "$PROJ" "$OPS/envs/dit"
cp -r "$ND/acme/api" "$PROJ/api"
cp -r "$ND/nativedemo" "$PROJ/nativedemo"
printf '# acme (invented)\nLOG_LEVEL=debug\n' > "$PROJ/.env"
printf 'app:\n  environmentVars:\n    SERVICE_NAME: acme\n' > "$OPS/values.yaml"
printf 'app:\n  environmentVars:\n    FEATURE_FLAGS: dit-flags\n' > "$OPS/envs/dit/values.yaml"
(cd "$PROJ" && git init -q . 2>/dev/null || true)
python3 -m venv "$PROJ/api/.venv" || die venv
"$PROJ/api/.venv/bin/pip" install -q debugpy maturin >/tmp/pip.log 2>&1 || { tail -20 /tmp/pip.log; die pip; }
(cd "$PROJ/nativedemo" && VIRTUAL_ENV="$PROJ/api/.venv" PATH="$PROJ/api/.venv/bin:$PATH" \
  maturin develop >/tmp/maturin.log 2>&1) || { tail -30 /tmp/maturin.log; die "maturin develop"; }
"$PROJ/api/.venv/bin/python" -c 'import nativedemo; print("nativedemo", nativedemo.describe("x", [1, 2]))' \
  || die "nativedemo import"

LLDB_DIR=""
if [ "$CASE" = install ]; then
  # A stand-in brew in its own prefix: `install lldb` runs apt and links
  # lldb-dap where Homebrew's linked lldb would be.
  BREW="$WORK/brew"
  mkdir -p "$BREW/bin"
  cat > "$BREW/bin/brew" <<EOF
#!/bin/sh
# stand-in Homebrew for real-kludge.sh: --prefix and install lldb only
case "\$1" in
  --prefix) echo "$BREW"; exit 0 ;;
  install)
    [ "\$2" = lldb ] || { echo "stand-in brew: only lldb" >&2; exit 1; }
    echo "==> Installing lldb (apt: lldb-$LLVM_VERSION)"
    apt-get install -y -q --no-install-recommends lldb-$LLVM_VERSION 2>&1 | tail -3
    ln -sf /usr/lib/llvm-$LLVM_VERSION/bin/lldb-dap "$BREW/bin/lldb-dap"
    echo "==> lldb-dap linked into $BREW/bin"
    exit 0 ;;
esac
echo "stand-in brew: \$*" >&2; exit 1
EOF
  chmod +x "$BREW/bin/brew"
  LLDB_DIR="$BREW/bin"
fi

step "run: kludge debug --project acme (case $CASE)"
export KLUDGE_NATIVE_REAL=1
export KLUDGE_NATIVE_PROJECT="$PROJ"
export KLUDGE_NATIVE_OPS="$OPS"
export KLUDGE_NATIVE_ISSEI="$TARGET/issei/debug/issei"
export KLUDGE_NATIVE_PATH="/usr/local/cargo/bin${LLDB_DIR:+:$LLDB_DIR}"
export KLUDGE_NATIVE_EXPECT="$CASE"
cd "$WORK/src/products/kludge"
CARGO_TARGET_DIR="$TARGET/kludge" cargo test -q -p kludge-core --no-default-features --test scenarios \
  native_real -- --ignored --nocapture --test-threads=1
rc=$?
step "result"
echo "lldb processes left: $(pgrep -a lldb || echo none)"
echo "app processes left: $(pgrep -af main.py || echo none)"
[ $rc = 0 ] && echo "PASS (case $CASE)" || echo "FAIL (case $CASE)"
exit $rc
