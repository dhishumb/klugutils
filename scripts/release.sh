#!/usr/bin/env bash
# pyre release script — package a distributable tarball.
#
# Produces dist/pyre-<version>-<triple>.tar.gz containing all three
# stripped release binaries plus everything a new user needs to
# bring up a working pyre install:
#
#   pyre-<version>-<triple>/
#     pyre                # GUI client
#     pyred               # daemon
#     pyre-ai             # AI sidecar
#     scripts/install.sh  # supports PYRE_BIN to point at the bundled
#                         # binaries — no cargo needed
#     assets/pyre.svg     # icon (handy for desktop entries)
#     README.md
#     CHANGELOG.md
#     LICENSE
#     INSTALL.txt         # one-screen quick-start
#
# Single-platform only — builds for the host triple. A user on a
# different OS / arch builds from source via `cargo build --release`
# or runs this script on their own machine.
#
# Usage:
#   ./scripts/release.sh                # build + stage + tar; no upload
#   ./scripts/release.sh --upload       # also `gh release upload` to
#                                       #   the tag at the current HEAD
#                                       #   (must exist on origin)
#   ./scripts/release.sh --skip-build   # reuse target/release/*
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
if [[ ! -f "Cargo.toml" || ! -d "crates" ]]; then
    warn "run from the repo root"
    exit 1
fi

# 2. Resolve VERSION + TRIPLE.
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
PKG="pyre-${VERSION}-${TRIPLE}"
DIST="$REPO_ROOT/dist"
STAGE="$DIST/$PKG"
TARBALL="$DIST/${PKG}.tar.gz"
SHA_FILE="$DIST/${PKG}.tar.gz.sha256"
info "version: $VERSION · triple: $TRIPLE"

# 3. Build all three release binaries (unless --skip-build).
BINS=(pyre pyred pyre-ai)
if [[ "$SKIP_BUILD" == "1" ]]; then
    for b in "${BINS[@]}"; do
        if [[ ! -x "target/release/$b" ]]; then
            warn "--skip-build set but target/release/$b missing"
            exit 2
        fi
    done
    info "--skip-build — reusing target/release/{pyre,pyred,pyre-ai}"
else
    info "building release binaries (release profile + strip + LTO)…"
    cargo build --release --workspace
    for b in "${BINS[@]}"; do
        if [[ ! -x "target/release/$b" ]]; then
            warn "build did not produce target/release/$b"
            exit 2
        fi
    done
fi
# Smoke-test the binaries before we ship them.
for b in "${BINS[@]}"; do
    if ! built_version="$("./target/release/$b" --version 2>&1)"; then
        warn "built $b failed --version smoke test"
        exit 2
    fi
    if [[ "$built_version" != *"$VERSION"* ]]; then
        warn "$b reports '$built_version' but Cargo.toml says version=$VERSION"
        warn "did you forget to bump Cargo.toml before tagging?"
        exit 2
    fi
done
ok "smoke-tested target/release/{pyre,pyred,pyre-ai} — $VERSION"

# 4. Stage the tarball contents.
rm -rf "$STAGE"
mkdir -p "$STAGE/scripts" "$STAGE/assets"
for b in "${BINS[@]}"; do
    install -m 755 "target/release/$b" "$STAGE/$b"
done
install -m 755 scripts/install.sh "$STAGE/scripts/install.sh"
if [[ -f scripts/macapp.sh ]]; then
    install -m 755 scripts/macapp.sh "$STAGE/scripts/macapp.sh"
fi
if [[ -f assets/pyre.svg ]]; then
    cp assets/pyre.svg "$STAGE/assets/pyre.svg"
fi
# Ship the prebuilt .icns so the macOS .app can be built from the
# tarball without needing rsvg-convert / iconutil on the user's
# machine.
if [[ -f assets/pyre.icns ]]; then
    cp assets/pyre.icns "$STAGE/assets/pyre.icns"
fi
for f in README.md CHANGELOG.md LICENSE; do
    if [[ -f "$f" ]]; then
        cp "$f" "$STAGE/$f"
    else
        warn "$f not found at repo root — skipping in tarball"
    fi
done
# User-facing docs (guide, code signing) ride along; plans don't.
mkdir -p "$STAGE/docs"
for f in docs/USER_GUIDE.md docs/CODE_SIGNING.md docs/ARCHITECTURE.md; do
    [[ -f "$f" ]] && cp "$f" "$STAGE/$f"
done
cat > "$STAGE/INSTALL.txt" <<EOF
pyre $VERSION ($TRIPLE)

Got this tarball via a logged-in GitHub account (the repo is private):

  gh release download v$VERSION --repo dhishumb/pyre -p '*.tar.gz'

Install (new user — seeds ~/.pyre/):

  PYRE_BIN=. ./scripts/install.sh

Install (existing user — binaries only, leaves config alone):

  PYRE_BIN=. ./scripts/install.sh --upgrade

Default install prefix is ~/.local/bin (no sudo). Override with
PREFIX=/usr/local or PYRE_CONFIG_DIR=<dir>.

Verify:

  pyre --version       # → pyre $VERSION

Then: launch pyre, press ⌘? for the key bindings, edit ~/.pyre/config.toml
(set [keys] preset = "zellij" for zellij-style modes), and see README.md +
docs/USER_GUIDE.md in this folder for everything else.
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
        ok "uploaded to https://github.com/dhishumb/pyre/releases/tag/$TAG"
    else
        exit 3
    fi
fi

echo
bold "release artefact ready."
echo
cat <<EOF
  Tarball:  $TARBALL
  SHA256:   ${SHA_FILE:-(none)}
  Triple:   $TRIPLE
  Version:  $VERSION

User-facing install (paste into the GitHub release notes / README):

  curl -L -O https://github.com/dhishumb/pyre/releases/download/v${VERSION}/${PKG}.tar.gz
  tar xzf ${PKG}.tar.gz
  cd ${PKG}
  PYRE_BIN=. ./scripts/install.sh             # first-time install
  # or
  PYRE_BIN=. ./scripts/install.sh --upgrade   # binary-only update

EOF
