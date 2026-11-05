#!/usr/bin/env bash
# Ermine release script: package a distributable tarball for the host platform.
#
# Produces dist/ermine-<version>-<triple>.tar.gz containing the release bundle plus
# everything a new user needs:
#
#   ermine-<version>-<triple>/
#     Ermine.app/          # macOS: the app bundle with the Chromium framework and helpers
#     ermine/              # Linux: the binary, libcef.so, resources, locales
#     scripts/install.sh   # ERMINE_BUNDLE=. ./scripts/install.sh, no cargo needed
#     INSTALL.txt
#     README.md CHANGELOG.md LICENSE
#
# Single platform only: builds for the host triple (macOS here, Linux on the Arch box). The
# bundle carries Chromium, so expect roughly 100 MB compressed.
#
# Usage:
#   ./scripts/release.sh                # build + stage + tar; no upload
#   ./scripts/release.sh --upload       # also `gh release upload` to the tag v<version>
#   ./scripts/release.sh --skip-build   # reuse bundle/ as it is
#
# Exit codes: 0 success, 1 usage / missing dependency, 2 build failed, 3 upload failed.

set -euo pipefail

UPLOAD=0
SKIP_BUILD=0
for arg in "$@"; do
    case "$arg" in
        --upload)     UPLOAD=1 ;;
        --skip-build) SKIP_BUILD=1 ;;
        -h|--help)
            sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            printf '\033[33m⚠\033[0m unknown arg: %s (see --help)\n' "$arg" >&2
            exit 1
            ;;
    esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# gh cannot infer the repository from a tar-synced tree (no git remote), so name it.
GH_REPO="dhishumb/ermine"
cd "$REPO_ROOT"

bold() { printf '\033[1m%s\033[0m\n' "$*"; }
info() { printf '\033[36m▸\033[0m %s\n' "$*"; }
ok()   { printf '\033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '\033[33m⚠\033[0m %s\n' "$*" >&2; }

# 1. Sanity checks.
if ! command -v cargo >/dev/null 2>&1; then
    warn "cargo not found on PATH; install Rust via https://rustup.rs"
    exit 1
fi
if [[ ! -f Cargo.toml || ! -f scripts/install.sh ]]; then
    warn "run from the repo root"
    exit 1
fi
OS="$(uname -s)"

# 2. Resolve VERSION + TRIPLE. The workspace Cargo.toml is the single source of truth, so
#    the tarball name and `ermine --version` cannot disagree.
VERSION="$(grep -E '^version = ' Cargo.toml | head -1 | sed -E 's/^version = "([^"]+)"/\1/')"
if [[ -z "$VERSION" ]]; then
    warn "couldn't parse [workspace.package].version from Cargo.toml"
    exit 1
fi
TRIPLE="$(rustc -vV | awk -F': ' '/^host:/ { print $2 }')"
PKG="ermine-${VERSION}-${TRIPLE}"
DIST="$REPO_ROOT/dist"
STAGE="$DIST/$PKG"
TARBALL="$DIST/${PKG}.tar.gz"
SHA_FILE="$DIST/${PKG}.tar.gz.sha256"
info "version: $VERSION · triple: $TRIPLE"

# 3. Build the release bundle (unless --skip-build).
if [[ "$OS" == "Darwin" ]]; then
    EXE="bundle/Ermine.app/Contents/MacOS/ermine"
else
    EXE="bundle/ermine"
fi
if [[ "$SKIP_BUILD" == "1" ]]; then
    [[ -x "$EXE" ]] || { warn "--skip-build set but $EXE missing"; exit 2; }
    info "--skip-build: reusing bundle/"
else
    info "building the release bundle (cargo xtask bundle --release)…"
    cargo xtask bundle --release
    [[ -x "$EXE" ]] || { warn "build did not produce $EXE"; exit 2; }
fi
# Smoke test: the bundle must report the version we are about to tag.
if ! built_version="$("$EXE" --version 2>&1)"; then
    warn "built binary failed the --version smoke test"
    exit 2
fi
if [[ "$built_version" != *"$VERSION"* ]]; then
    warn "binary reports '$built_version' but Cargo.toml says version=$VERSION"
    warn "did you forget to rebuild after bumping Cargo.toml?"
    exit 2
fi
ok "smoke-tested $EXE: $built_version"

# 4. Stage the tarball contents.
rm -rf "$STAGE"
mkdir -p "$STAGE/scripts"
if [[ "$OS" == "Darwin" ]]; then
    ditto bundle/Ermine.app "$STAGE/Ermine.app"
    LAYOUT="Ermine.app/"
else
    cp -a bundle "$STAGE/ermine"
    LAYOUT="ermine/"
fi
install -m 755 scripts/install.sh "$STAGE/scripts/install.sh"
for f in README.md CHANGELOG.md LICENSE; do
    if [[ -f "$f" ]]; then cp "$f" "$STAGE/$f"; else warn "$f not found; skipping"; fi
done
cat > "$STAGE/INSTALL.txt" <<EOT
Ermine $VERSION ($TRIPLE)

Got this tarball via a logged-in GitHub account (the repo is private):

  gh release download v$VERSION --repo dhishumb/ermine -p '*${TRIPLE}.tar.gz'

Install (new user; creates ~/.ermine/):

  ERMINE_BUNDLE=. ./scripts/install.sh

Install (existing user; bundle only, config untouched):

  ERMINE_BUNDLE=. ./scripts/install.sh --upgrade

macOS: $LAYOUT goes to /Applications and a launcher to ~/.local/bin/ermine.
Linux: $LAYOUT goes to ~/.local/lib/ermine and a symlink to ~/.local/bin/ermine.
Override with PREFIX=/usr/local, ERMINE_APP_DIR=..., ERMINE_DIR=... (see
scripts/install.sh --help).

macOS signing: install.sh signs Ermine.app with a self-signed identity,
'ermine-codesign', so privacy grants (Downloads, camera, microphone) survive
upgrades. The first install creates it in your login keychain (its key usable by
codesign only, never -A), and macOS asks
once for your login password to trust it; later installs reuse it without asking.
ERMINE_SKIP_CODESIGN=1 leaves the bundle unsigned. Check the signature with

  codesign -dv /Applications/Ermine.app 2>&1 | grep Authority   # Authority=ermine-codesign

Verify:

  ermine --version       # -> ermine $VERSION
EOT
ok "staged $STAGE"

# 5. Tar + gzip. COPYFILE_DISABLE keeps macOS from adding ._* resource-fork files.
mkdir -p "$DIST"
( cd "$DIST" && COPYFILE_DISABLE=1 tar czf "$(basename "$TARBALL")" "$PKG" )
ok "wrote $TARBALL ($(du -h "$TARBALL" | cut -f1))"

# 6. SHA-256.
if command -v shasum >/dev/null 2>&1; then
    ( cd "$DIST" && shasum -a 256 "$(basename "$TARBALL")" > "$(basename "$SHA_FILE")" )
elif command -v sha256sum >/dev/null 2>&1; then
    ( cd "$DIST" && sha256sum "$(basename "$TARBALL")" > "$(basename "$SHA_FILE")" )
else
    warn "no shasum / sha256sum on PATH; skipping checksum"
fi
[[ -f "$SHA_FILE" ]] && ok "wrote $SHA_FILE"

# 7. Optional upload to the GitHub release for this version (must exist already).
if [[ "$UPLOAD" == "1" ]]; then
    if ! command -v gh >/dev/null 2>&1; then
        warn "--upload requested but gh is not on PATH"
        exit 3
    fi
    TAG="v$VERSION"
    if ! gh release view "$TAG" --repo "$GH_REPO" >/dev/null 2>&1; then
        warn "no GitHub release for $TAG; create one first (docs/RELEASING.md step 6)"
        exit 3
    fi
    info "uploading to ${TAG}..."
    UPLOAD_ARGS=( "$TARBALL" )
    [[ -f "$SHA_FILE" ]] && UPLOAD_ARGS+=( "$SHA_FILE" )
    if gh release upload "$TAG" --repo "$GH_REPO" "${UPLOAD_ARGS[@]}" --clobber; then
        ok "uploaded to https://github.com/dhishumb/ermine/releases/tag/$TAG"
    else
        exit 3
    fi
fi

echo
bold "release artefact ready."
echo
cat <<EOT
  Tarball:  $TARBALL
  SHA256:   ${SHA_FILE}
  Triple:   $TRIPLE
  Version:  $VERSION

User-facing install (private repo, so via gh):

  gh release download v${VERSION} --repo dhishumb/ermine -p '*${TRIPLE}.tar.gz'
  tar xzf ${PKG}.tar.gz
  cd ${PKG}
  ERMINE_BUNDLE=. ./scripts/install.sh             # first-time install
  ERMINE_BUNDLE=. ./scripts/install.sh --upgrade   # bundle-only update

EOT
