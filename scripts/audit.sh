#!/usr/bin/env bash
# Release gate: no RustSec advisory against Cargo.lock, warnings included,
# except the ones .cargo/audit.toml lists with a reason.
set -euo pipefail
cd "$(dirname "$0")/.."
audit="$(command -v cargo-audit || echo "$HOME/.cargo/bin/cargo-audit")"
if [[ ! -x "$audit" ]]; then
    echo "cargo-audit not found: cargo install cargo-audit --locked" >&2
    exit 1
fi
"$audit" audit --deny warnings "$@"
