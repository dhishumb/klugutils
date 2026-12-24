#!/usr/bin/env bash
# The pre-release check (docs/TESTING.md): the owner's journey in the real
# window, driven by `earwig drive`, in scratch state.
#
#   scripts/drive-journey.sh [EARWIG] [OUT]
#
# EARWIG: the binary to check (default target/debug/earwig, built first
# when it is the default). OUT: where the pictures and drive.log go
# (default a new folder under the system's temp folder, printed at the
# end). Programs start on ports the system picks, never 8000, 5005 or
# 5006. Exit code: earwig drive's (0 when every step passed), or 1 when
# something it started is still running afterwards.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
bin="${1:-}"
if [ -z "$bin" ]; then
    (cd "$here" && cargo build -p earwig --quiet)
    bin="$here/target/debug/earwig"
fi
[ -x "$bin" ] || { echo "drive-journey: no earwig at $bin" >&2; exit 2; }

py=""
for c in "${EARWIG_TEST_PYTHON:-}" python3 python3.13 python3.12; do
    [ -n "$c" ] || continue
    if exe="$("$c" -c 'import sys; assert sys.version_info >= (3, 12); print(sys.executable)' 2>/dev/null)"; then
        py="$exe"
        break
    fi
done
[ -n "$py" ] || { echo "drive-journey: needs Python 3.12 or later" >&2; exit 2; }

scratch="$(mktemp -d "${TMPDIR:-/tmp}/earwig-drive.XXXXXX")"
scratch="$(cd "$scratch" && pwd -P)"
out="${2:-$scratch/out}"
mkdir -p "$out" "$scratch/state" "$scratch/klug" "$scratch/zdot" \
    "$scratch/projects/shop" "$scratch/projects/upstream"

# The server (spends 60 ms in load_customer per /order) and a launcher
# that starts it as its child, as `uv run server.py` does.
cat >"$scratch/server.py" <<'EOF'
import http.server, sys, time

def spin(ms):
    end = time.perf_counter() + ms / 1000.0
    x = 0
    while time.perf_counter() < end:
        x += sum(i * i for i in range(200))
    return x

def load_customer(customer_id):
    return spin(60)

def handle_order():
    load_customer("c-42")

class Shop(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith("/order"):
            handle_order()
        body = b"ok\n"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Shop)
print("listening on %d" % srv.server_address[1], flush=True)
srv.serve_forever()
EOF
cat >"$scratch/wrap.py" <<'EOF'
import signal, subprocess, sys
child = subprocess.Popen([sys.executable] + sys.argv[1:])
signal.signal(signal.SIGTERM, lambda *a: child.terminate())
sys.exit(child.wait())
EOF
for p in shop upstream; do
    cp "$scratch/server.py" "$scratch/wrap.py" "$scratch/projects/$p/"
    printf '[project]\nname = "%s"\n' "$p" >"$scratch/projects/$p/pyproject.toml"
done

sed -e "s|@SHOP@|$scratch/projects/shop|g" \
    -e "s|@UP@|$scratch/projects/upstream|g" \
    -e "s|@PY@|$py|g" \
    "$here/scripts/drive/journey.drive" >"$scratch/journey.drive"

code=0
env KLUG_SCRATCH=1 \
    KLUG_HOME="$scratch/klug" \
    ZDOTDIR="$scratch/zdot" \
    EARWIG_STATE_DIR="$scratch/state" \
    "$bin" drive "$scratch/journey.drive" --out "$out" || code=$?

# The owner's real launcher, when installed: `uv run server.py`, in a
# window of its own (fresh state: bars hidden), pictures in OUT/uv.
uv="$(command -v uv || true)"
if [ "$code" -eq 0 ] && [ -n "$uv" ]; then
    mkdir -p "$scratch/projects/uvshop" "$scratch/state-uv"
    cp "$scratch/server.py" "$scratch/projects/uvshop/"
    printf '[project]\nname = "uvshop"\nversion = "0.1.0"\nrequires-python = ">=3.12"\ndependencies = []\n' \
        >"$scratch/projects/uvshop/pyproject.toml"
    sed -e "s|@UVSHOP@|$scratch/projects/uvshop|g" \
        -e "s|@SCRATCH@|$scratch|g" \
        -e "s|@PY@|$py|g" \
        -e "s|@UV@|$uv|g" \
        "$here/scripts/drive/uv.drive" >"$scratch/uv.drive"
    env KLUG_SCRATCH=1 \
        KLUG_HOME="$scratch/klug" \
        ZDOTDIR="$scratch/zdot" \
        EARWIG_STATE_DIR="$scratch/state-uv" \
        "$bin" drive "$scratch/uv.drive" --out "$out/uv" || code=$?
elif [ -z "$uv" ]; then
    echo "drive-journey: uv is not installed: its run is skipped"
fi

# What the run started must be gone with its window.
sleep 1
left="$(pgrep -f "$scratch/projects" || true)"
if [ -n "$left" ]; then
    echo "drive-journey: still running after the window closed: $left" >&2
    pkill -TERM -f "$scratch/projects" || true
    [ "$code" -ne 0 ] || code=1
fi

echo "drive-journey: exit $code; pictures and drive.log in $out"
exit "$code"
