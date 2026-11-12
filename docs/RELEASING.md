# Releasing Ermine

Local-first, the same pipeline as plyterm and kludge: the maintainer builds and uploads the
macOS tarball with `gh`; Linux and other platforms build from source. No CI minutes are spent
on releases; the repository is private, so downloads need a logged-in `gh` anyway.

## When to bump

Every change that lands on `main` ships as a version bump. Size it:

- **Patch** (`0.1.x -> 0.1.y`): bug fixes, docs, refactors with no user-facing change.
- **Minor** (`0.x.0 -> 0.y.0`): new commands, bindings, settings (with defaults), SSO
  mechanisms, SDK methods. Backward compatible.
- **Major** (`x.0.0 -> y.0.0`): `config.toml` schema breaks, RPC protocol breaks, removed or
  renamed commands or settings. Rare.

From 1.0.0 on, a breaking change to anything `docs/INTERFACES.md` promises is made only in
a major release, with an **Upgrading** part in its CHANGELOG section that names it.

## Steps (about 15 minutes plus the upload)

### 0. Check CEF

```sh
cargo xtask cef-check
```

It prints the CEF and `cef` crate Ermine builds with, the newest stable CEF for macOS arm64
and Linux x86_64 (with the Chromium version behind each), the newest `cef` crate, and
whether Chrome's stable channel has a newer security release on the same Chromium branch.
It only reads (network: the CEF build index, crates.io, Google's version history) and
exits 1 when a newer `cef` crate is out or `CEF_BUILD_DATE` in
`crates/ermine-app/src/main.rs` does not match the CEF in use. A newer CEF is not folded
into another release: it ships first, as its own patch release (see *CEF updates* below).

### 1. Bump the version

Single source of truth: `[workspace.package].version` in `Cargo.toml`. Every crate inherits
it and `ermine --version` prints it.

```sh
$EDITOR Cargo.toml          # bump
cargo update -w             # refresh Cargo.lock
python3 -I tools/check-interfaces.py   # gate: must print "... match the code" (exit 0)
```

The interface audit compares `docs/INTERFACES.md` and `docs/RPC.md` with the code in both
directions. Do not release while it reports differences: fix the docs, or the code if a
promised interface broke.

The gates are local; no CI run is required (`.github/workflows/ci.yml` exists, but the
private repository spends no Actions minutes and nothing waits for it). Before tagging,
on this machine: `cargo fmt --check`, `cargo clippy -p ermine-core -p ermine-rpc -p
ermine-cli -p ermine-extras -p ermine-app -p xtask --all-targets -- -D warnings` (ermine-app
has been warning-free since 1.5), `cargo test -p ermine-core -p ermine-app -p ermine-rpc -p
ermine-extras -p xtask`, the interface audit above and `scripts/audit.sh` (`cargo audit
--deny warnings`: no RustSec vulnerability, and no unmaintained, unsound or yanked crate
except the ones `.cargo/audit.toml` ignores, each with a one-line reason there and in
`docs/SECURITY.md`; a new advisory is fixed with `cargo update` or a replaced crate before
the release, not ignored by default). On `megabox`, from the release commit: `cargo xtask bundle && tests/smoke.sh`,
then `VK_DRIVER_FILES=/nonexistent tests/smoke.sh` for the GL path (`SMOKE_DISPLAY=:98`
when `:99` is taken). `docs/dev/TESTING.md` describes them.

### 1b. Measure

```sh
cargo xtask bundle --release
python3 -I tools/perf.py --app PREVIOUS.app --ab bundle/Ermine.app --rounds 4 \
    --adblock-cache ~/.cache/ermine-perf --json perf-<NEW>-ab.json
```

`tools/perf.py` measures startup, new tab, a heavy page, memory per process kind, idle CPU
and key-to-screen latency on local pages, with a throwaway home directory. Compare against
the previous release's bundle (`gh release download` it, or keep the last one) with
`--ab`: it runs the two bundles in turn, A B A B, and prints the median of the round
medians of both. One bundle's runs minutes apart differ by up to 2x (hints 9 to 24 ms), so
a comparison with an old `--json` file (`--compare`) proves little. `--only latency` with
`--runs 8` for the key rows, then `--only session,pages --rounds 1` for memory, new tab and
idle CPU, keeps it under half an hour. Note the load average it prints. Add the release's
column to `docs/PERFORMANCE.md`; a number that got worse against the previous release is
fixed or explained in the CHANGELOG before the release goes out. Ermine is compared with
its own earlier versions only.

### 2. Update CHANGELOG.md

Move the `[Unreleased]` items into a new dated section at the top, with an **Upgrading**
line that says what, if anything, the user has to do. Keep `### Added` / `### Changed` /
`### Fixed` / `### Known limitations`. Write what changed for the user, in the existing
voice: what was wrong, what changed, why.

### 3. Update README.md

The version on the *Status* line (not "interfaces frozen as of 1.0.0"), and under *Build and
install* the `git checkout v...` line, the `ermine --version` example and the `VERSION=`
line of the release-tarball block.

### 4. Commit and push

```sh
git add Cargo.toml Cargo.lock CHANGELOG.md README.md
git commit -m "release: v<NEW> — <one-line summary>"
git push origin main
```

### 5. Tag

```sh
VERSION=<NEW>
git tag -a v${VERSION} HEAD -m "v${VERSION} — <one-line summary>"
git push origin v${VERSION}
```

### 6. Create the GitHub release

The notes are the CHANGELOG section, verbatim.

```sh
gh release create v${VERSION} \
    --title "v${VERSION} — <one-line summary>" \
    --notes "$(awk "/^## \\[${VERSION}\\]/,/^## \\[/" CHANGELOG.md | sed '$d')"
```

### 7. Build and upload the macOS tarball

```sh
./scripts/release.sh --upload           # aarch64-apple-darwin (this machine)
```

`scripts/release.sh` runs `cargo xtask bundle --release`, checks that the bundle reports the
version, stages `Ermine.app` with `scripts/install.sh`, README, CHANGELOG, LICENSE and an
`INSTALL.txt`, writes the tarball and its SHA-256 to `dist/`, and uploads both
(`--clobber`). `--skip-build` reuses `bundle/`.

macOS arm64 is the only published asset. Linux (and every other triple) builds from source
with `./scripts/install.sh` on the machine it runs on; `release.sh` still works there for a
local tarball, but releases neither build nor upload one. `megabox` stays a test machine:
the smoke runs above use a `cargo xtask bundle` there, never `release.sh`. Delete
`dist/` directories of older versions once their release is published.

### 8. Verify

```sh
gh release view v${VERSION} --json assets --jq '.assets[].name'

TMP=$(mktemp -d) && cd "$TMP"
TRIPLE=$(rustc -vV | awk -F': ' '/^host:/ { print $2 }')
gh release download v${VERSION} --repo dhishumb/ermine -p "*${TRIPLE}.tar.gz*"
shasum -a 256 -c ermine-${VERSION}-${TRIPLE}.tar.gz.sha256
tar xzf ermine-${VERSION}-${TRIPLE}.tar.gz
cd ermine-${VERSION}-${TRIPLE}
ERMINE_BUNDLE=. ./scripts/install.sh --upgrade
ermine --version          # -> ermine ${VERSION}
```

A running Ermine need not be quit first: `--upgrade` proves the new build reads the store
key (`ermine store unlock`, the Keychain dialogs come here: choose Always Allow), saves the
running Ermine's windows (session `_upgrade`), quits it, installs, and restarts the new
version with them, then prints `restarted Ermine OLD → ${VERSION} with N windows, M tabs;
its store is open`. Check that line, and that `ermine-cli version` names the new version
and `"store":{"error":null,"state":"open"}`. A new build whose store did not open is rolled
back to the old one by the installer, which then exits 1.

## CEF updates

Chromium ships security fixes about weekly, so a stale CEF is the main real-world risk.
When `cargo xtask cef-check` reports a newer `cef` crate, release it on its own, as a patch
("CEF 15x.y.z: Chromium security fixes"), before anything else:

1. `cargo update -p cef -p cef-dll-sys` (a new Chromium major needs the `cef` version in the
   root `Cargo.toml` raised first). The crate's build metadata names the CEF version
   (`156.4.0+156.0.26` is CEF 156.0.26); `CEF_PATH` gets a directory per CEF version, so
   the first build downloads it.
2. Set `CEF_BUILD_DATE` in `crates/ermine-app/src/main.rs` to the date `cef-check` prints
   for the new build, and run `cef-check` again: it must exit 0.
3. Read the cef-rs changelog between the two versions for API changes, build, and run the
   usual gates, including both smoke runs on megabox.
4. Release as above. `ermine://version` shows the new CEF, its build date and age.

## Re-tagging

A tag can move before anyone has consumed it. Deleting the tag on origin turns the GitHub
release into a draft; push the new tag, publish again, and re-run `release.sh --upload`.

```sh
git tag -d v${VERSION}
git push origin :refs/tags/v${VERSION}
git tag -a v${VERSION} HEAD -m "..."
git push origin v${VERSION}
gh release edit v${VERSION} --target main --draft=false
```

Once a tag has been downloaded, bump to the next patch instead.

## Yanking

```sh
gh release edit v${VERSION} --prerelease     # demote from "latest"
gh release delete v${VERSION}                # remove; asset URLs 404
git push origin :refs/tags/v${VERSION}
```

Then cut the next patch with the fix.
