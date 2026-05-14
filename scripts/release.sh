#!/usr/bin/env bash
# Build yoink release artifacts locally and publish them to GitHub.
#
# This is the "I'm not paying for Actions" path. Runs entirely on your Mac.
# See scripts/README.md for prerequisites.
#
# Usage:
#   scripts/release.sh v0.1.0                     # desktop binaries only
#   scripts/release.sh v0.1.0 --android           # also build the Android APK
#   scripts/release.sh v0.1.0 --dry-run           # build, don't tag or upload
#   scripts/release.sh v0.1.0 --android --dry-run # both

set -euo pipefail

VERSION=""
INCLUDE_ANDROID=false
DRY_RUN=false

for arg in "$@"; do
  case "$arg" in
    --android)  INCLUDE_ANDROID=true ;;
    --dry-run)  DRY_RUN=true ;;
    v*.*.*)     VERSION="$arg" ;;
    *)
      echo "unknown arg: $arg" >&2
      echo "usage: $0 vX.Y.Z [--android] [--dry-run]" >&2
      exit 1
      ;;
  esac
done

if [[ -z "$VERSION" ]]; then
  echo "usage: $0 vX.Y.Z [--android] [--dry-run]" >&2
  exit 1
fi

# ---------- prerequisites --------------------------------------------

require() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "✗ missing: $1 ($2)" >&2
    exit 1
  }
}

require gh "install with: brew install gh && gh auth login"
require cargo "install Rust"
require cargo-zigbuild "install with: cargo install cargo-zigbuild (needs zig: brew install zig)"

# Working tree must be clean so the tag points at something coherent.
if [[ -n "$(git status --porcelain)" ]]; then
  echo "✗ working tree is dirty — commit or stash first" >&2
  git status --short
  exit 1
fi

# We don't want to tag a non-main branch by accident.
current_branch="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$current_branch" != "main" ]]; then
  echo "⚠ you're on '$current_branch', not 'main'. Continue? [y/N]"
  read -r answer
  [[ "$answer" == "y" || "$answer" == "Y" ]] || exit 1
fi

# Refuse to overwrite an existing tag.
if git rev-parse "$VERSION" >/dev/null 2>&1; then
  echo "✗ tag $VERSION already exists locally" >&2
  exit 1
fi
if git ls-remote --tags origin "refs/tags/$VERSION" | grep -q "$VERSION"; then
  echo "✗ tag $VERSION already exists on origin" >&2
  exit 1
fi

# ---------- targets --------------------------------------------------

TARGETS=(
  aarch64-apple-darwin       # macOS, Apple Silicon
  x86_64-apple-darwin        # macOS, Intel
  x86_64-pc-windows-gnu      # Windows (cross-built via zigbuild)
)

echo "==> ensuring rustup targets are installed"
for target in "${TARGETS[@]}"; do
  rustup target add "$target" >/dev/null 2>&1 || true
done

DIST="dist/$VERSION"
rm -rf "$DIST"
mkdir -p "$DIST"

# ---------- desktop builds -------------------------------------------

build_desktop() {
  local target="$1"
  echo "==> building $target"
  case "$target" in
    *-windows-*)
      cargo zigbuild --release --target "$target" -p yoink-desktop
      ;;
    *)
      cargo build --release --target "$target" -p yoink-desktop
      ;;
  esac

  local ext=""
  [[ "$target" == *windows* ]] && ext=".exe"

  local stage_name="yoink-$VERSION-$target"
  local stage="$DIST/$stage_name"
  mkdir -p "$stage"
  cp "target/$target/release/yoink$ext" "$stage/"
  cp README.md USERGUIDE.md LICENSE "$stage/"

  pushd "$DIST" >/dev/null
  if [[ "$target" == *windows* ]]; then
    zip -qr "$stage_name.zip" "$stage_name"
  else
    tar -czf "$stage_name.tar.gz" "$stage_name"
  fi
  popd >/dev/null
  rm -rf "$stage"
}

for target in "${TARGETS[@]}"; do
  build_desktop "$target"
done

# ---------- Android (optional) ---------------------------------------

if $INCLUDE_ANDROID; then
  echo "==> building Android APK"
  "$(dirname "$0")/build-android.sh" "$VERSION" "$DIST"
fi

# ---------- checksums ------------------------------------------------

echo "==> computing SHA-256 checksums"
pushd "$DIST" >/dev/null
shopt -s nullglob
files=( yoink-* )
if [[ ${#files[@]} -eq 0 ]]; then
  echo "✗ no artifacts found in $DIST" >&2
  exit 1
fi
sha256sum "${files[@]}" > checksums.txt
cat checksums.txt
popd >/dev/null

# ---------- dry-run gate ---------------------------------------------

if $DRY_RUN; then
  echo
  echo "✓ dry run complete. Artifacts in $DIST/"
  echo "  Run without --dry-run to tag + publish."
  exit 0
fi

# ---------- tag + publish --------------------------------------------

echo "==> tagging $VERSION"
git tag -a "$VERSION" -m "Release $VERSION"
git push origin "$VERSION"

echo "==> creating GitHub release"
gh release create "$VERSION" \
  "$DIST"/yoink-* \
  "$DIST/checksums.txt" \
  --title "$VERSION" \
  --generate-notes

echo
echo "✓ Released $VERSION"
echo "  https://github.com/dhishumb/yoink/releases/tag/$VERSION"
