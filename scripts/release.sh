#!/usr/bin/env bash
# kludge release script — package a distributable tarball.
#
# Produces dist/kludge-<version>-<triple>.tar.gz containing the
# stripped release binary plus everything a new user needs to bring
# up a working kludge install:
#
#   kludge-<version>-<triple>/
#     kludge              # the binary
#     scripts/install.sh  # extended with KLUDGE_BIN support so it
#                         # uses the bundled binary, no cargo needed
#     README.md
#     CHANGELOG.md
#     LICENSE
#
# Single-platform only — builds for the host triple. A user on a
# different OS / arch builds from source via `cargo build --release`
# or runs this script on their own machine. Multi-platform automation
# is a future GitHub Actions workflow; this script is the manual /
# local path.
#
# Usage:
#   ./scripts/release.sh                # build + stage + tar; no upload
#   ./scripts/release.sh --upload       # also `gh release upload` to
#                                       #   the tag at the current HEAD
#                                       #   (must exist on origin)
#   ./scripts/release.sh --skip-build   # reuse target/release/kludge
#
# Exit codes:
#   0  success
#   1  usage / missing dependency
#   2  release build failed
#   3  upload failed

set -euo pipefail

UPLOAD=0
SKIP_BUILD=0
for arg in "$@"; do
    case "$arg" in
        --upload)     UPLOAD=1 ;;
        --skip-build) SKIP_BUILD=1 ;;
        -h|--help)
            sed -n '2,32p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Sanity checks.
if ! command -v cargo >/dev/null 2>&1; then
    warn "cargo not found on PATH — install Rust via https://rustup.rs"
    exit 1
fi
if [[ ! -f "Cargo.toml" || ! -f "scripts/install.sh" ]]; then
    warn "run from the repo root"
    exit 1
fi

# 2. Resolve VERSION + TRIPLE. Version comes from the workspace
# Cargo.toml so a single source of truth drives the tarball name +
# the binary's --version output. Triple comes from rustc.
VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
if [[ -z "$VERSION" ]]; then
    warn "couldn't parse [workspace.package].version from Cargo.toml"
    exit 1
fi
TRIPLE="$(rustc -vV | awk -F': ' '/^host:/ { print $2 }')"
if [[ -z "$TRIPLE" ]]; then
    warn "couldn't get host triple from rustc"
    exit 1
fi
PKG="kludge-${VERSION}-${TRIPLE}"
DIST="$REPO_ROOT/dist"
STAGE="$DIST/$PKG"
TARBALL="$DIST/${PKG}.tar.gz"
SHA_FILE="$DIST/${PKG}.tar.gz.sha256"
info "version: $VERSION · triple: $TRIPLE"

# 3. Build the release binary (unless --skip-build).
if [[ "$SKIP_BUILD" == "1" ]]; then
    if [[ ! -x "target/release/kludge" ]]; then
        warn "--skip-build set but target/release/kludge missing"
        exit 2
    fi
    info "--skip-build — reusing target/release/kludge"
else
    info "building release binary (release profile + strip + LTO)…"
    cargo build --release
    if [[ ! -x "target/release/kludge" ]]; then
        warn "build did not produce target/release/kludge"
        exit 2
    fi
fi
# Smoke-test the binary before we ship it.
if ! built_version="$(./target/release/kludge --version)"; then
    warn "built binary failed --version smoke test"
    exit 2
fi
if [[ "$built_version" != *"$VERSION"* ]]; then
    warn "binary reports '$built_version' but Cargo.toml says version=$VERSION"
    warn "did you forget to bump Cargo.toml before tagging?"
    exit 2
fi
ok "built target/release/kludge — $built_version"

# 4. Stage the tarball contents.
rm -rf "$STAGE"
mkdir -p "$STAGE/scripts"
install -m 755 target/release/kludge "$STAGE/kludge"
install -m 755 scripts/install.sh    "$STAGE/scripts/install.sh"
# The helpers install.sh sources (7.1.1: install-lib.sh; codesign-lib.sh
# since 7.0, which the tarball lacked).
install -m 644 scripts/install-lib.sh  "$STAGE/scripts/install-lib.sh"
install -m 644 scripts/codesign-lib.sh "$STAGE/scripts/codesign-lib.sh"
for f in README.md CHANGELOG.md LICENSE; do
    if [[ -f "$f" ]]; then
        cp "$f" "$STAGE/$f"
    else
        warn "$f not found at repo root — skipping in tarball"
    fi
done
# Add a tiny INSTALL.txt right at the top of the tarball so a user who
# extracts it without reading the README gets a one-screen guide.
cat > "$STAGE/INSTALL.txt" <<EOF
kludge $VERSION ($TRIPLE)

Install (new user — config lives in ~/.kludge/kludge.db, created on first run):

  KLUDGE_BIN=./kludge ./scripts/install.sh

Install (existing user — binary only):

  KLUDGE_BIN=./kludge ./scripts/install.sh --upgrade

The script installs to ~/.local/bin/kludge by default (no sudo).
Override with PREFIX=/usr/local.

First-run setup (interactive: pick profile + embedding backend +
optional bundled-model download):

  kludge init

Confirm:

  kludge --version       # → kludge $VERSION
EOF
ok "staged $STAGE"

# 5. Tar + gzip.
mkdir -p "$DIST"
( cd "$DIST" && tar czf "$(basename "$TARBALL")" "$PKG" )
ok "wrote $TARBALL ($(du -h "$TARBALL" | cut -f1))"

# 6. SHA-256.
if command -v shasum >/dev/null 2>&1; then
    ( cd "$DIST" && shasum -a 256 "$(basename "$TARBALL")" > "$(basename "$SHA_FILE")" )
elif command -v sha256sum >/dev/null 2>&1; then
    ( cd "$DIST" && sha256sum "$(basename "$TARBALL")" > "$(basename "$SHA_FILE")" )
else
    warn "no shasum / sha256sum on PATH — skipping checksum"
fi
[[ -f "$SHA_FILE" ]] && ok "wrote $SHA_FILE"

# 7. Optional upload.
if [[ "$UPLOAD" == "1" ]]; then
    if ! command -v gh >/dev/null 2>&1; then
        warn "--upload requested but gh not on PATH"
        exit 3
    fi
    # Tag name = "v<version>". Verify it exists on origin first so we
    # don't quietly upload to the wrong place.
    TAG="v$VERSION"
    if ! gh release view "$TAG" >/dev/null 2>&1; then
        warn "no GitHub release for $TAG — create one first via"
        warn "  gh release create $TAG --title \"...\" --notes-file CHANGELOG.md"
        exit 3
    fi
    info "uploading to ${TAG}…"
    UPLOAD_ARGS=( "$TARBALL" )
    [[ -f "$SHA_FILE" ]] && UPLOAD_ARGS+=( "$SHA_FILE" )
    if gh release upload "$TAG" "${UPLOAD_ARGS[@]}" --clobber; then
        ok "uploaded to https://github.com/dhishumb/kludge/releases/tag/$TAG"
    else
        exit 3
    fi
fi

echo
bold "release artifact ready."
echo
cat <<EOF
  Tarball:  $TARBALL
  SHA256:   ${SHA_FILE:-(none)}
  Triple:   $TRIPLE
  Version:  $VERSION

User-facing install (paste into the GitHub release notes / README):

  curl -L -O https://github.com/dhishumb/kludge/releases/download/v${VERSION}/${PKG}.tar.gz
  tar xzf ${PKG}.tar.gz
  cd ${PKG}
  KLUDGE_BIN=./kludge ./scripts/install.sh            # first-time install
  # or
  KLUDGE_BIN=./kludge ./scripts/install.sh --upgrade  # binary-only update

EOF
