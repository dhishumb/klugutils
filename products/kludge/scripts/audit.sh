#!/usr/bin/env bash
# Dependency audit gate: exit status 0 means no vulnerabilities and no
# un-ignored warnings (ignores live in .cargo/audit.toml, with reasons).
set -euo pipefail

cd "$(dirname "$0")/.."

if cargo audit --version >/dev/null 2>&1; then
  audit=(cargo audit)
elif [ -x "$HOME/.cargo/bin/cargo-audit" ]; then
  audit=("$HOME/.cargo/bin/cargo-audit" audit)
else
  echo "audit: cargo-audit not found (cargo install cargo-audit)" >&2
  exit 2
fi

"${audit[@]}" --deny warnings
echo "audit: ok"
