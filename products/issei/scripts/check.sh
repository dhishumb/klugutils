#!/usr/bin/env bash
# The check loop, plus what only a fresh clone can tell you: that every
# file the build needs is committed. There is no CI for this repo, so
# this is the gate before a push (scripts/hooks/pre-push runs it).
#
#   ./scripts/check.sh          # everything
#   ./scripts/check.sh --quick  # fmt, clippy, test, cargo audit, ignore audit; no clone build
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
step "dependency audit"
./scripts/audit.sh

# Anything under the source tree that git ignores is a bug waiting for a
# clone: a pattern meant for build output matching a module (src/debug
# once vanished this way), or a fixture file dropped by a dotfile rule.
step "ignore audit"
ignored=$(git ls-files -o -i --exclude-standard -- src tests scripts vendor .cargo Cargo.toml Cargo.lock README.md INSTALL.md CHANGELOG.md CLAUDE.md LICENSE rustfmt.toml || true)
if [[ -n "$ignored" ]]; then
  echo "ignored by .gitignore but needed by the build or tests:" >&2
  echo "$ignored" | sed 's/^/  /' >&2
  exit 1
fi
untracked=$(git ls-files -o --exclude-standard -- src tests scripts vendor || true)
if [[ -n "$untracked" ]]; then
  echo "untracked source files (commit or remove them):" >&2
  echo "$untracked" | sed 's/^/  /' >&2
  exit 1
fi

# One version everywhere: Cargo.toml, the CHANGELOG's latest dated entry
# and the `git checkout vX.Y.Z` / `--version` pins in README and
# INSTALL. Work between releases leaves all of them at the last release.
step "version"
version=$(sed -nE 's/^version = "([^"]+)"/\1/p' Cargo.toml | head -1)
latest=$(sed -nE 's/^## \[([0-9]+\.[0-9]+\.[0-9]+)\] — .*/\1/p' CHANGELOG.md | head -1)
if [[ "$version" != "$latest" ]]; then
  echo "Cargo.toml says $version but the CHANGELOG's latest entry is $latest" >&2
  exit 1
fi
for f in README.md INSTALL.md; do
  pins=$(grep -oE 'checkout v[0-9]+\.[0-9]+\.[0-9]+|issei [0-9]+\.[0-9]+\.[0-9]+' "$f" | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | sort -u)
  if [[ -z "$pins" ]]; then
    echo "$f pins no version (expected v$version)" >&2
    exit 1
  fi
  if [[ "$pins" != "$version" ]]; then
    echo "$f pins $(echo $pins | tr '\n' ' ')but Cargo.toml says $version" >&2
    exit 1
  fi
done
echo "version $version: Cargo.toml, CHANGELOG, README and INSTALL agree"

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
  # The whole log on a failure (a flaky test's panic is in it), the
  # last lines otherwise.
  if ! CARGO_TARGET_DIR="$OLDPWD/target/fresh-clone" cargo test -q > "$tmp/test.log" 2>&1; then
    cat "$tmp/test.log"
    exit 1
  fi
  tail -5 "$tmp/test.log"
)
echo; echo "all checks passed: HEAD builds and tests from a fresh clone"
