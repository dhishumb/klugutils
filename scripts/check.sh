#!/usr/bin/env bash
# The check loop, plus what only a fresh clone can tell you: that every
# file the build needs is committed. There is no CI for this repo, so
# this is the gate before a push (scripts/hooks/pre-push runs it).
#
#   ./scripts/check.sh          # everything
#   ./scripts/check.sh --quick  # fmt, clippy, test, ignore audit; no clone build
set -euo pipefail
cd "$(dirname "$0")/.."

quick=0
[[ "${1:-}" == "--quick" ]] && quick=1

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

step "fmt"
cargo fmt --check
step "clippy"
cargo clippy --all-targets -- -D warnings
step "test"
cargo test

# Anything under the source tree that git ignores is a bug waiting for a
# clone: a pattern meant for build output matching a module (src/debug
# once vanished this way), or a fixture file dropped by a dotfile rule.
step "ignore audit"
ignored=$(git ls-files -o -i --exclude-standard -- src tests scripts Cargo.toml Cargo.lock README.md INSTALL.md CHANGELOG.md CLAUDE.md LICENSE rustfmt.toml || true)
if [[ -n "$ignored" ]]; then
  echo "ignored by .gitignore but needed by the build or tests:" >&2
  echo "$ignored" | sed 's/^/  /' >&2
  exit 1
fi
untracked=$(git ls-files -o --exclude-standard -- src tests scripts || true)
if [[ -n "$untracked" ]]; then
  echo "untracked source files (commit or remove them):" >&2
  echo "$untracked" | sed 's/^/  /' >&2
  exit 1
fi

if [[ $quick -eq 1 ]]; then
  echo; echo "quick check passed (fresh-clone build skipped)"
  exit 0
fi

# Build and test exactly what a teammate gets: a clone of HEAD. Deps are
# shared through a target dir of its own so repeated runs stay cheap.
step "fresh clone of HEAD builds and tests"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
git clone -q "$PWD" "$tmp/issei"
(
  cd "$tmp/issei"
  CARGO_TARGET_DIR="$OLDPWD/target/fresh-clone" cargo test -q 2>&1 | tail -5
)
echo; echo "all checks passed: HEAD builds and tests from a fresh clone"
