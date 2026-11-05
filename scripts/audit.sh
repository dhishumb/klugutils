#!/usr/bin/env bash
# Release gate: the RustSec audit of Cargo.lock must find nothing.
#
#   ./scripts/audit.sh
#
# Runs `cargo audit --deny warnings`: any vulnerability, and any warning
# (unmaintained, unsound, yanked) not ignored with a reason in
# .cargo/audit.toml (and docs/security.md), fails it. Needs cargo-audit
# (`cargo install cargo-audit`); fetches the advisory database.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
AUDIT="${CARGO_AUDIT:-$HOME/.cargo/bin/cargo-audit}"
if [[ ! -x "$AUDIT" ]]; then
    AUDIT="$(command -v cargo-audit || true)"
fi
if [[ -z "$AUDIT" ]]; then
    echo "audit: cargo-audit not found (cargo install cargo-audit)" >&2
    exit 1
fi
cd "$REPO_ROOT"
"$AUDIT" audit --deny warnings
echo "audit: 0 vulnerabilities, no unignored warnings"
