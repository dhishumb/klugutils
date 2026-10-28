# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (agreed 2026-10-28; the user said "keep chugging" and
"keep going until we get to a 1.0.0").

## State (2026-10-28, late)

- **Published and installed:** v0.27.0, with macOS and Linux tarballs, installed in
  /Applications (unsigned).
  - 0.26.0 = bookmark folders (A3), 0.27.0 = menus/hints/links (A2).
  - origin/main = 2f660b3, from the release worktree `.claude/worktrees/release`, branch `rel-0.27`.
  - The release worktree's `target` is a symlink to the main checkout's `target`.
- **Phase B, panes inside tabs:** built and verified in the main checkout. The builder was sent
  back to:
  1. commit on branch `phase-b`;
  2. merge origin/main (0.26 + 0.27);
  3. make ⌘x/c/v/a/z/⇧z work in text fields (broken on macOS in every version: no Edit menu);
  4. add the `;p` hint target;
  5. re-gate.
  Then release it as 0.28.0 from the release worktree (`git merge phase-b`).
  - Its CHANGELOG text is in its first report.
  - Upgrading must cover: the ⌘ chords changed meaning (`⌘d` = new pane, `⌘z` = zoom,
    `⌘⏎` = promote, `⌘w` = close pane, `⌘x` = close tab); `tabs.layout`/`tabs.tile.panes`
    retired; `tabs.tile.ratio` becomes `panes.ratio`; `tile-*` deprecated until 1.0.
- **Phase D, Arch PKGBUILD:** a mechanic in a worktree, branch `worktree-agent-a767202afdbc3d1a6`.
- **Version rule:** builders never bump. The main session assigns the version at release.
- **Release flow:**
  1. Merge into the release worktree.
  2. Bump the version (README ×3 plus the status line, Cargo.toml, both SDKs, `cargo update -w`)
     and write the CHANGELOG.
  3. Gates.
  4. `./scripts/release.sh`, then smoke-test the bundle with `ermine-cli`.
  5. Commit, `git push origin <branch>:main`, tag, `gh release create`,
     `release.sh --skip-build --upload`.
  6. A mechanic builds and uploads the Linux tarball on megabox.
  7. Install locally: `ERMINE_SKIP_CODESIGN=1 ERMINE_BUNDLE=<extracted> scripts/install.sh --upgrade`.

## Next after 0.28.0

- Phase C: panes in RPC (tab ids, `pane.*`, events), `ermine://tabs`, completion, and
  INTERFACES.
- The rest of phase D: which-key sheet, `tabs.show`/`tabs.position`, multi-window relayout.
- Phase E: rc, interface audit script, user checklist.
- Phase F: 1.0.0, removing the deprecated names.
