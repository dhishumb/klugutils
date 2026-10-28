# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (agreed 2026-10-28; the user said "keep chugging" and
"keep going until we get to a 1.0.0").

## State (2026-10-28, late night)

- **Published and installed:** v0.29.0 (panes over RPC, interface audit), installed in
  /Applications, unsigned. origin/main = 957ac09.

  | Version | Contents |
  |---|---|
  | 0.25 | first-day fixes |
  | 0.26 | bookmark folders |
  | 0.27 | menus, hints, links |
  | 0.28 | panes |
  | 0.29 | panes over RPC, audit |

- **In flight: phase D as 0.30.0** (keyhint sheet, `tabs.show`/`tabs.position`, relayout of
  every window), on worktree branch `worktree-agent-a257bad1c937398bb`. The builder is
  merging 0.29, fixing `:close`, which quits the app instead of closing the window, and
  re-running the audit and smoke.
- **Release flow:** see the git history of this file, or the 0.29 release.
  1. In `.claude/worktrees/release`, create a new `rel-X` from origin/main, merge the
     branches, bump the version (README ×3, Cargo.toml, both SDKs, PKGBUILD pkgver,
     `cargo update -w`), and write the CHANGELOG.
  2. Run the gates plus `python3 -I tools/check-interfaces.py`.
  3. `release.sh`, then the smoke test.
  4. Commit, push `rel-X:main`, tag, `gh release`, `release.sh --skip-build --upload`.
  5. A mechanic uploads the Linux tarball and runs makepkg.
  6. Install locally.

## Next

1. **0.30.0:** phase D, plus the `:close` fix.
2. **0.31.0, the release candidate (phase E):**
   - every deprecated name warns, which the audit already lists;
   - a 1.0 `Upgrading` draft listing the removals;
   - `docs/CHECKLIST-1.0.md`, the user's gates:
     - Entra at work via `ermine://sso`;
     - one keyboard run of `install.sh` that creates the `ermine-codesign` identity;
     - a day on panes;
     - the work sites' links and menus with 0.27+.
   - Ask the user to run the checklist.
3. **1.0.0 (phase F):**
   - Remove the deprecated names: `tile-*`, `tabs.tile.ratio`, the retired `tabs.layout` and
     `tabs.tile.panes`, `auth.netrc`, `content.cookies.persist_session`, and the pane-id-as-tab
     fallback.
   - Make the signed install the default.
   - No other behaviour change.
