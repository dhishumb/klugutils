#!/bin/bash
# Every product's Cargo.lock must already say what its Cargo.toml files
# resolve to: the installers build with --locked, so a stale lock fails
# the install on the user's machine (2026-12-19: Ply's version went up,
# Pluck's lock still named the old ply-protocol, `klug setup` stopped at
# Pluck). A product that depends on another's crate by path records that
# crate's version, so bumping one product can stale another's lock.
# Prints each stale product and how to fix it; exit 1 when any is.
cd "$(dirname "$0")/.." || exit 1
bad=0
for toml in products/*/Cargo.toml tools/klug/Cargo.toml; do
  d=${toml%/Cargo.toml}
  [ -f "$d/Cargo.lock" ] || continue
  err=$(cd "$d" && cargo metadata --locked --offline --format-version 1 2>&1 >/dev/null)
  case "$err" in
    *"cannot update the lock file"*)
      echo "stale lock: $d/Cargo.lock (fix: cd $d && cargo metadata --offline --format-version 1 >/dev/null, then commit the lock)" >&2
      bad=1 ;;
  esac
done
exit $bad
