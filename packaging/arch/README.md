Download the release tarball into this directory (the repo is private): `gh release download v$(grep -Po '^pkgver=\K.*' PKGBUILD) --repo dhishumb/ermine -p '*x86_64-unknown-linux-gnu.tar.gz*'`.
Build and install with `makepkg -si`; `prepare()` checks the tarball against the release's `.sha256` file; the release commit bumps `pkgver`.
This is a binary package (`/opt/ermine`, symlinks in `/usr/bin`); it conflicts with a source `ermine` package.
