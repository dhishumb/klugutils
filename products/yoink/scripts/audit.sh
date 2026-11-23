#!/usr/bin/env bash
# Dependency audit, one of the release gates: `cargo audit` over
# Cargo.lock against the RustSec database, warnings included
# (unmaintained, yanked, unsound). A finding kept on purpose goes in
# .cargo/audit.toml under [advisories] ignore, with its reason there and
# in docs/security.md.
#
#   ./scripts/audit.sh            # fetch the database, then audit
#   ./scripts/audit.sh --offline  # the database already on this machine
#
# The lock covers yoink-mobile too (one workspace); docs/security.md says
# which findings reach only the mobile app.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v cargo-audit >/dev/null 2>&1 && [[ ! -x "$HOME/.cargo/bin/cargo-audit" ]]; then
  echo "cargo-audit is not installed: cargo install cargo-audit --locked" >&2
  exit 1
fi
PATH="$HOME/.cargo/bin:$PATH"

args=(--deny warnings)
[[ "${1:-}" == "--offline" ]] && args+=(--stale --no-fetch)
cargo audit "${args[@]}"
