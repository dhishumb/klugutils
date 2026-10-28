# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (agreed 2026-10-28; user: "keep chugging").

## State (2026-10-28, 20:15 UTC)

- **Published:** v0.23.0 and v0.24.0 are pushed, tagged, and have GitHub releases.
- **Release tarballs, done:** 0.23.0 has Linux only; 0.24.0 has macOS and Linux.
- **Was in progress (now done):**
  - macOS 0.24.0: `release.sh --upload` running in the main checkout (log:
    `<scratchpad>/release-mac-0.24.log`).
  - Linux 0.23.0 and 0.24.0: a mechanic agent is uploading them from megabox `~/ermine`.
  - macOS 0.23.0: skipped, because 0.24.0 superseded it within the hour.
- **CI:** the first real run, `40760649906`, is green on both jobs (core and the Linux app smoke test). Earlier runs never started,
  because GitHub billing blocked them. The app job targets `ubuntu-latest`, which is moving to
  Ubuntu 26. Pin `runs-on: ubuntu-24.04` (the tested image) in phase A.
- **Phase A (0.25.0):** a builder is working in the main checkout, uncommitted.
- **Phase B core: done.** Commit 733a842 is on branch `worktree-agent-a47a8bd03541c14ce`
  (worktree `.claude/worktrees/agent-a47a8bd03541c14ce`): `ermine_core::panes`, 23 tests.
  Cherry-pick it before the B integration.
- **Phase A2 (menus, hints, links):** a builder is working in its own worktree. It does not
  bump the version or touch the CHANGELOG; its report carries the CHANGELOG text.
- **Released:** the macOS 0.24.0 tarball is uploaded and 0.24.0 is installed in
  /Applications (unsigned).

## Next

1. Review phase A, then commit and run the release ritual.
2. Install locally with `SKIP_BUILD=1 ERMINE_SKIP_CODESIGN=1 ./scripts/install.sh --upgrade`
   (only when Ermine is not running).
3. Merge the panes core and brief the phase B integration builder.
