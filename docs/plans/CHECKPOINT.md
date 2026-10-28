# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (agreed 2026-10-28; the user said "keep chugging" and
"keep going until we get to a 1.0.0").

## State (2026-10-28, night)

- **Published and installed:** v0.28.0, panes inside tabs (phase B), plus the edit-chord fix,
  `;p`, and the Arch package.
  - It is installed in /Applications, unsigned.
  - origin/main = 6620897. The main checkout's `main` is fast-forwarded to it.
- **Release history today:**

  | Version | Contents |
  |---|---|
  | 0.25 | first-day fixes |
  | 0.26 | bookmark folders |
  | 0.27 | menus, hints and links |
  | 0.28 | panes |

- **In flight:**
  - **Phase C** (panes in RPC/pages/completion; tab ids become their own counter, with a pane
    id accepted as a tab until 1.0): main checkout, branch `phase-c`.
  - **Phase D rest** (which-key sheet `keyhint.*`, `tabs.show`/`tabs.position`, multi-window
    relayout): a worktree branch.
  - **Phase E audit script:** done on branch `worktree-agent-a6b446cebe09e9dde` (ee92901). It
    is clean on 0.28. At the 0.29 merge, add its CLAUDE.md Layout line (`tools/check-interfaces.py`;
    the `// Ermine-only: <why>` … `// Ermine-only end.` regions in commands.rs, which do not
    nest), then re-run the audit after merging C and D.
- **Release flow** runs from the release worktree `.claude/worktrees/release`, whose `target`
  symlinks to the main checkout's:
  1. Create a new `rel-X` branch from origin/main and merge the phase branches.
  2. Bump the version (README ×3 plus the status line, Cargo.toml, both SDKs,
     `packaging/arch/PKGBUILD` pkgver, `cargo update -w`) and write the CHANGELOG.
  3. Gates, then `./scripts/release.sh` and a smoke test.
  4. Commit, `git push origin rel-X:main`, tag, `gh release create`,
     `release.sh --skip-build --upload`.
  5. A mechanic builds the Linux tarball on megabox and runs `makepkg -f`.
  6. Install locally.

## Next

1. Release C and D as 0.29.0 together, or apart if one is much later.
2. Then E: 0.30.0-rc (call it 0.30.0; the plan's "0.29.0" shifted). It contains the audit,
   the deprecation list complete, the 1.0 CHANGELOG `Upgrading` section, and the user
   checklist.
3. Then F, 1.0.0: remove the deprecated names (`tile-*`, `tabs.tile.ratio`, `tabs.layout`,
   `tabs.tile.panes`, `auth.netrc`, `content.cookies.persist_session`, and the pane-id-as-tab
   fallback), and verify the signed install.
