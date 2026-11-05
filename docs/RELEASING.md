# Releasing plyterm

The plyterm release pipeline is local-first: the maintainer builds for
the platforms they own, uploads via `gh`, and users on other
platforms build from source. No CI runner minutes spent.

## When to bump

- **Patch** (`0.1.x → 0.1.y`) — bug fixes, doc-only changes,
  internal refactors with no user-facing surface change.
- **Minor** (`0.x.0 → 0.y.0`) — new chords, new slash commands,
  new providers, new config keys (with defaults). Backward-compatible.
- **Any change to `ClientMsg` / `ServerMsg` / `LayoutSnapshot`** —
  bump `PROTOCOL_VERSION` in `crates/ply-protocol/src/lib.rs` in the
  same commit. postcard encodes enum variants by index, so a daemon
  that doesn't know a variant decodes garbage instead of failing; the
  handshake number is the only guard. Append new variants at the end
  of the enum. (The release-version check in the handshake catches
  the common "upgraded plyterm, old plyd still running" case, but it
  can't help two builds that share a version string.)
- **Major** (`x.0.0 → y.0.0`) — protocol breakage, config schema
  rewrites, removed / renamed chords. Bumped rarely.

While plyterm is pre-1.0, breaking changes can land in minors —
keep the CHANGELOG entry honest.

## Steps (~15 min end-to-end)

### 0. Gate: dependency audit

```sh
./scripts/audit.sh         # cargo audit --deny warnings; must exit 0
```

No RustSec advisory against `Cargo.lock`, warnings included, except the
ones `.cargo/audit.toml` lists with a reason (see `docs/security.md`).
A new one is fixed (`cargo update`, a bump) or, if it can't be, added
there with its reason before the release goes out.

### 1. Bump versions

Single source of truth: `[workspace.package].version` in
`Cargo.toml`. Every crate inherits via `version.workspace = true`.

```sh
$EDITOR Cargo.toml         # bump to the new semver
cargo check --workspace    # refreshes Cargo.lock
```

### 2. Update CHANGELOG.md

Add the new section at the top, dated. Keep the layout
(`### Added` / `### Changed` / `### Fixed` / `### Known limitations`).
Reference commit hashes or PRs if useful — the goal is "what
changed for the user."

### 3. Update README + docs

- `git checkout v<NEW>` snippet in [Build from source](../README.md#build-from-source).
- The `ply --version` example output.
- The `VERSION=0.1.0` placeholder in [Install from a release](../README.md#install-from-a-release).

### 4. Commit + push

```sh
git add Cargo.toml Cargo.lock CHANGELOG.md README.md docs/
git commit -m "release: v<NEW>"
git push origin main
```

Convention: `release: v<NEW>` (no scope, no imperative — chore commit).

### 5. Tag + push tag

```sh
VERSION=<NEW>
git tag -a v${VERSION} HEAD -m "v${VERSION} — <one-line summary>"
git push origin v${VERSION}
```

### 6. Create the GitHub release

```sh
# Pulls the CHANGELOG section into the release notes verbatim.
gh release create v${VERSION} \
    --title "v${VERSION} — <one-line summary>" \
    --notes "$(awk "/^## \\[${VERSION}\\]/,/^## \\[/" CHANGELOG.md | sed '$d')"
```

### 7. Build + upload the platform tarball

```sh
./scripts/release.sh --upload
```

`scripts/release.sh` builds for the host triple, packages the
tarball (the three binaries + `scripts/install.sh` + README +
CHANGELOG + LICENSE + the `assets/plyterm.svg` icon), generates a
SHA-256, and uploads to the release.

For package-only (no upload):

```sh
./scripts/release.sh
```

Reuse an existing build:

```sh
./scripts/release.sh --skip-build
```

Repeat on each host platform you have access to.

Typical priority order:

| Triple                          | Where you'd build it             |
| ------------------------------- | -------------------------------- |
| `aarch64-apple-darwin`          | M-series MacBook (daily driver)  |
| `x86_64-apple-darwin`           | Intel Mac, if still around       |
| `x86_64-unknown-linux-gnu`      | Linux workstation / WSL / VM     |
| `aarch64-unknown-linux-gnu`     | ARM Linux box / Pi 5             |

Users on other triples build from source via `./scripts/install.sh`.

### 8. Verify

```sh
gh release view v${VERSION} --json assets --jq '.assets[].name'

TMP=$(mktemp -d) && cd "$TMP"
TRIPLE=$(rustc -vV | awk -F': ' '/^host:/ { print $2 }')
# The repo is private: anonymous curl of the download URL 404s.
gh release download v${VERSION} --repo dhishumb/plyterm -p "*${TRIPLE}.tar.gz"
tar xzf ply-${VERSION}-${TRIPLE}.tar.gz
cd ply-${VERSION}-${TRIPLE}
./ply --version    # → plyterm ${VERSION}
```

If the binary reports a different version, the release built off
the wrong Cargo.toml — re-bump and rebuild.

## Re-tagging

You can move a tag **before anyone else has consumed it** — useful
when the release commit needs a same-version follow-up. Deleting the
tag on origin turns the GitHub release into a draft; after pushing
the new tag, `gh release edit v${VERSION} --draft=false --tag
v${VERSION}` publishes it again, then re-run `release.sh --upload`
(it clobbers the assets).

```sh
git tag -d v${VERSION}
git push origin :refs/tags/v${VERSION}
git tag -a v${VERSION} HEAD -m "..."
git push origin v${VERSION}

gh release edit v${VERSION} --target main
gh release edit v${VERSION} --draft=false
```

Once a tag has been downloaded or referenced externally, bump to
the next patch instead.

## Yank a release

```sh
gh release edit v${VERSION} --prerelease     # demote from "latest"
gh release delete v${VERSION}                # outright remove (asset URLs 404)
git push origin :refs/tags/v${VERSION}
```

Then cut the next patch with the fix.

## Cost

This pipeline spends **zero** GitHub Actions minutes. Trade-off:
only the maintainer's host platforms get prebuilt binaries;
everyone else builds from source. If we ever fan out via CI, a
`.github/workflows/release.yml` matrix on tag push would auto-build
~10 min per release; out of scope today.
