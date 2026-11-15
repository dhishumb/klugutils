#!/usr/bin/env bash
# Gate: the RustSec audit of tools/klug/Cargo.lock must find nothing.
#
#   tools/klug/scripts/audit.sh
#
# Runs `cargo audit --deny warnings`, as the tenants' scripts/audit.sh do:
# any vulnerability, and any warning (unmaintained, unsound, yanked), fails
# it. Needs cargo-audit (`cargo install cargo-audit`); fetches the advisory
# database.
set -euo pipefail

KLUG_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
AUDIT="${CARGO_AUDIT:-$HOME/.cargo/bin/cargo-audit}"
if [[ ! -x "$AUDIT" ]]; then
    AUDIT="$(command -v cargo-audit || true)"
fi
if [[ -z "$AUDIT" ]]; then
    echo "audit: cargo-audit not found (cargo install cargo-audit)" >&2
    exit 1
fi
cd "$KLUG_DIR"
"$AUDIT" audit --deny warnings
echo "audit: 0 vulnerabilities, no warnings"
