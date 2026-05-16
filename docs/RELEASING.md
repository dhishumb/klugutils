# Releasing kludge

Cutting a new tagged release. The pipeline is local-first by
design — runner time on multi-platform CI matrices costs money we
don't need to spend for a hobby project. The maintainer builds for
the platforms they own, uploads, and everyone else builds from
source.

## When to bump

- **Patch** (`1.1.x → 1.1.y`) — bug fixes, doc-only changes,
  internal refactors with zero user-facing surface change.
- **Minor** (`1.x.0 → 1.y.0`) — new keybindings, new chat commands,
  new tabs, new config knobs (with defaults), or any other
  additive feature. Backward-compatible.
- **Major** (`x.0.0 → y.0.0`) — config schema breakage, removed /
  renamed keybindings or commands, anything that requires the user
  to migrate. Highly unusual for kludge.

## Steps (~15 min end-to-end)

### 1. Bump versions

Single source of truth — `[workspace.package].version` in
`Cargo.toml`. Every crate inherits via `version.workspace = true`.

```sh
# Edit Cargo.toml — bump to the new semver.
$EDITOR Cargo.toml

# Refresh Cargo.lock so the new version shows up in the lockfile too.
cargo check --workspace
```

### 2. Update CHANGELOG.md

Add the new section at the top, dated. Follow the existing layout
(`### Added` / `### Changed` / `### Fixed`). Reference commit hashes
or PR numbers if helpful but don't over-engineer it — the goal is
"what did the user gain or break."

### 3. Update the README

Two places mention the version number:

- `git checkout v<NEW>` in the [Build from source](../README.md#build-from-source)
  snippet.
- The `kludge --version` example output.

Also update the [Install from a release](../README.md#install-from-a-release)
snippet's `VERSION=1.1.0` placeholder.

### 4. Commit + push

```sh
git add Cargo.toml Cargo.lock CHANGELOG.md README.md
git commit -m "release: v<NEW>"
git push origin main
```

The commit message convention is `release: v<NEW>` (no scope, no
imperative verb — it's a chore commit).

### 5. Tag + push tag

Annotated tag pointing at the release commit.

```sh
VERSION=<NEW>
git tag -a v${VERSION} HEAD -m "v${VERSION} — <one-line summary>"
git push origin v${VERSION}
```

If something goes wrong and you need to move the tag, see
[Re-tagging](#re-tagging) below.

### 6. Create the GitHub release

```sh
# Pulls the just-written CHANGELOG section verbatim into the release
# body. Adjust the awk range if you ship a different section header
# convention.
gh release create v${VERSION} \
    --title "v${VERSION} — <one-line summary>" \
    --notes "$(awk "/^## \\[${VERSION}\\]/,/^## \\[/" CHANGELOG.md | sed '$d')"
```

### 7. Build + upload the platform tarball

`scripts/release.sh` builds for the host triple, packages the
tarball (binary + `scripts/install.sh` + `examples/` + READMEs),
generates a SHA-256, and uploads to the release you just created.

```sh
./scripts/release.sh --upload
```

If you only want to package without uploading (e.g., to share
out-of-band):

```sh
./scripts/release.sh                 # leaves the tarball under dist/
```

Repeat on every host platform you have access to — each run
produces one tarball + sha256 named for that host's triple. The
script's `--clobber` upload semantics let you re-run for the same
triple to overwrite a previous attempt.

Typical hosts to cover (in priority order):

| Triple                          | Where you'd build it                  |
| ------------------------------- | ------------------------------------- |
| `aarch64-apple-darwin`          | M-series MacBook (this is your daily) |
| `x86_64-apple-darwin`           | Intel Mac, if you still have one      |
| `x86_64-unknown-linux-gnu`      | Linux workstation / WSL / dev VM      |
| `aarch64-unknown-linux-gnu`     | Raspberry Pi / ARM Linux box          |

Skip the ones you don't have — users on those platforms build from
source, which is fine.

### 8. Verify

```sh
# Asset list on the release page.
gh release view v${VERSION} --json assets --jq '.assets[].name'

# Smoke-test a fresh extract from the uploaded tarball.
TMP=$(mktemp -d) && cd "$TMP"
TRIPLE=$(rustc -vV | awk -F': ' '/^host:/ { print $2 }')
curl -L -O https://github.com/dhishumb/kludge/releases/download/v${VERSION}/kludge-${VERSION}-${TRIPLE}.tar.gz
tar xzf kludge-${VERSION}-${TRIPLE}.tar.gz
cd kludge-${VERSION}-${TRIPLE}
./kludge --version    # → kludge ${VERSION}
```

If the smoke test prints the wrong version, the binary built off
the wrong Cargo.toml — re-run the version bump and rebuild.

### 9. Memory + roadmap notes

- Drop a note in the v1 roadmap memory
  (`v1_polish_roadmap.md`) summarising what shipped.
- If anything intentional was deferred, leave a marker so the next
  release knows where to pick up.

## Re-tagging

You can move a tag *before anyone else has consumed it* — useful
when the release commit needs a follow-up fix that should ship
under the same version.

```sh
git tag -d v${VERSION}                       # delete locally
git push origin :refs/tags/v${VERSION}       # delete on remote
git tag -a v${VERSION} HEAD -m "..."         # re-tag at the new commit
git push origin v${VERSION}                  # push fresh tag

# Update the GitHub release to point at the new commitish.
gh release edit v${VERSION} --target main
gh release edit v${VERSION} --draft=false    # editing target marks it draft
```

Once a tag is in the wild (downloaded, mentioned in external docs,
cloned elsewhere), bump to a new patch instead.

## Yank a release

If a release ships something genuinely broken:

```sh
# Mark the release as a pre-release / draft so it's no longer the
# "latest" pointer:
gh release edit v${VERSION} --prerelease

# Or delete it outright (asset URLs become 404s):
gh release delete v${VERSION}
git push origin :refs/tags/v${VERSION}
```

Cut the next patch with the fix.

## Costs

This pipeline spends **zero** GitHub Actions runner minutes. The
trade-off: only the maintainer's host platforms get prebuilt
binaries. Users on other platforms hit
[Build from source](../README.md#build-from-source) which is still
a clone + `./scripts/install.sh`.

If we ever decide to fan out builds via CI: a
`.github/workflows/release.yml` triggered on tag push, with a
matrix over the four triples above, would auto-attach each tarball
to the release in ~10 min. Out of scope today.
