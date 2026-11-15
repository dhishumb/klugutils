#!/usr/bin/env bash
# Release gate: no RustSec advisory against Cargo.lock. `cargo audit --deny warnings`
# fails on vulnerabilities and on every warning (unmaintained, unsound, yanked) except
# the ones `.cargo/audit.toml` ignores, each with its one-line reason there and in
# docs/SECURITY.md ("Dependencies"). It fetches the RustSec advisory database and reads
# the crates.io index; nothing of the project leaves the machine.
set -euo pipefail
cd "$(dirname "$0")/.."
audit="$(command -v cargo-audit || true)"
[[ -n "$audit" ]] || audit="${CARGO_HOME:-$HOME/.cargo}/bin/cargo-audit"
if [[ ! -x "$audit" ]]; then
    echo "audit.sh: cargo-audit is not installed (cargo install cargo-audit --locked)" >&2
    exit 2
fi
exec "$audit" audit --deny warnings "$@"
