# scripts/

Local release scripts for cutting yoink releases without touching GitHub
Actions. Everything builds on your Mac; `gh` CLI uploads the artifacts.
Free.

The `.github/workflows/release.yml` workflow is still there as a fallback
if you ever want to flip Actions back on. Local builds and GitHub Actions
both target the same tag → same release page.

## One-time setup

```bash
brew install gh zig
gh auth login
cargo install cargo-zigbuild        # cross-compile to Windows from macOS
```

For Android builds (optional — only if you pass `--android`):

```bash
brew install --cask android-studio  # then run Android Studio once to install SDK + NDK
cargo install dioxus-cli
rustup target add aarch64-linux-android armv7-linux-androideabi
export ANDROID_HOME="$HOME/Library/Android/sdk"
export JAVA_HOME="$(/usr/libexec/java_home -v 17)"
```

Add the env vars to your shell rc once and forget. Also see
`crates/yoink-mobile/android-bridge/README.md` for the manual Kotlin
bridge integration that's needed the first time `dx` generates the
Android project.

## Releasing

```bash
scripts/release.sh v0.1.0                # mac + windows binaries
scripts/release.sh v0.1.0 --android      # also build APK
scripts/release.sh v0.1.0 --dry-run      # build, skip tag + upload
```

What `release.sh` does:

1. Sanity-check the working tree is clean and tag doesn't already exist.
2. Build `yoink-desktop` for `aarch64-apple-darwin`, `x86_64-apple-darwin`,
   and `x86_64-pc-windows-gnu` (the last via `cargo-zigbuild`).
3. (Optional) Build `yoink-mobile` APK via `dx build --platform android`.
4. Package each desktop target as `yoink-<version>-<target>.tar.gz`
   (or `.zip` for Windows) with README/USERGUIDE/LICENSE bundled.
5. SHA-256 checksums into `checksums.txt`.
6. `git tag <version> && git push origin <version>`.
7. `gh release create` with all artifacts, auto-generated notes.

Result: `https://github.com/dhishumb/yoink/releases/tag/v0.1.0` with the
binaries downloadable by anyone who has access to the repo.

## Sharing the artifacts

The repo is private, so collaborators need to be added (or they need a
personal access token with `repo` scope) to download from the release
page. If you ever need anonymous public distribution, the cleanest path
is a separate public mirror repo whose Releases get the same artifacts.

## What lives where

| File | Purpose |
| --- | --- |
| `release.sh` | Driver. Builds desktop targets, optionally Android, tags, publishes. |
| `build-android.sh` | Just builds the APK and stages it. Called by `release.sh --android`, or run directly. |
