#!/bin/sh
# Release gate: no known vulnerability, and no unmaintained, yanked or
# unsound crate, in Cargo.lock (RustSec, via cargo-audit). An advisory we
# accept goes in .cargo/audit.toml (`[advisories] ignore = [...]`) with a
# reason there and in docs/security.md. None is ignored today.
# Usage: scripts/audit.sh   (install once: cargo install cargo-audit --locked)
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
if ! cargo audit --version >/dev/null 2>&1; then
    echo "cargo-audit not found; install it with: cargo install cargo-audit --locked" >&2
    exit 2
fi
cargo audit --deny warnings
