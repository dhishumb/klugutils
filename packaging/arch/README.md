Download the release tarball into this directory (the repo is private): `gh release download v0.27.0 --repo dhishumb/ermine -p '*x86_64-unknown-linux-gnu.tar.gz*'`.
Build and install with `makepkg -si`; for a new version bump `pkgver` and `sha256sums` (from the `.sha256` asset).
This is a binary package (`/opt/ermine`, symlinks in `/usr/bin`); it conflicts with a source `ermine` package.
