#!/usr/bin/env bash
# The flow import against the real Kludge, never the user's store (3.33.1).
#
# "the import still did not work and i feel we are running in circles"
# (the user, 2026-11-18): every flow test ran against a fake Kludge, and
# the bug was where Pluck meets the real one. This builds Kludge from its
# repo (a debug build, so it takes the fixed test key instead of the
# Keychain), gives it a scratch store and runtime dir, imports a `cfaas`
# collection shaped like the user's, and runs Pluck's
# live_flows_on_a_scratch_kludge against it.
#
#   scripts/live-kludge-flows.sh            # Kludge from this checkout's products/kludge
#   KLUDGE_REPO=/path KLUDGE_TARGET=/dir scripts/live-kludge-flows.sh
#
# KLUDGE_TARGET reuses a Kludge build dir between runs; without it the
# build goes in the scratch dir and is removed with it.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
# The monorepo's Kludge, beside this product (klugutils/products/kludge).
repo="${KLUDGE_REPO:-$(cd "$here/../kludge" 2>/dev/null && pwd)}"
[ -n "$repo" ] || { echo "no Kludge beside this product (../kludge); set KLUDGE_REPO" >&2; exit 1; }
scratch="$(mktemp -d /tmp/plkf.XXXXXX)"
trap 'rm -rf "$scratch"' EXIT
target="${KLUDGE_TARGET:-$scratch/target}"

echo "▸ building Kludge (debug) from ${repo}…"
(cd "$repo" && CARGO_TARGET_DIR="$target" cargo build --quiet --bin kludge)

mkdir -p "$scratch/home" "$scratch/run" "$scratch/prun" "$scratch/pstate"
chmod 700 "$scratch/run" "$scratch/prun"
cat > "$scratch/kludge" <<EOF
#!/usr/bin/env bash
export HOME="$scratch/home" XDG_RUNTIME_DIR="$scratch/run"
export KLUDGE_DB_PATH="$scratch/home/.kludge/kludge.db"
export KLUDGE_TEST_DB_KEY=6b6c756467652074657374206b6579202d206e6f742061207365637265742121
export DHISHUMB_RECOVERY_PUB="$scratch/none.pub"
exec "$target/debug/kludge" "\$@"
EOF
chmod +x "$scratch/kludge"

"$scratch/kludge" http import "$here/src/sources/testdata/live-cfaas.postman.json"
"$scratch/kludge" http ls cfaas

echo "▸ Pluck's live flow test…"
cd "$here"
PLUCK_LIVE_KLUDGE="$scratch/kludge" XDG_RUNTIME_DIR="$scratch/prun" PLY_STATE_DIR="$scratch/pstate" \
  cargo test --quiet --bin pluck live_flows_on_a_scratch_kludge -- --ignored --nocapture
echo "✓ flows import and list on the real Kludge"
