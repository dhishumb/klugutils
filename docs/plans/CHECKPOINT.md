# Checkpoint

Plan: `docs/plans/road-to-1.0.md` (agreed 2026-10-28; the user said "keep chugging" and
"keep going until we get to a 1.0.0").

## State (2026-10-28, ~23:30 UTC)

- **Published and installed:** v0.31.0, the 1.0 release candidate, a GitHub prerelease whose
  notes include the checklist. It is installed in /Applications, unsigned.
  - origin/main = 2f0bdf4.
  - CI was green for 0.28, 0.29 and 0.30. The 0.31 run was in progress at the time of writing.
- **Releases today:**

  | Version | Contents |
  |---|---|
  | 0.25 | first-day fixes |
  | 0.26 | bookmark folders |
  | 0.27 | menus, hints, links |
  | 0.28 | panes |
  | 0.29 | panes over RPC, audit |
  | 0.30 | keyhint sheet, `tabs.show`/`tabs.position`, `:close` |
  | 0.31 | `--check-config`, `CHECKLIST-1.0.md`, 1.0 draft |

- **In flight: phase F (1.0.0),** on a worktree branch from a builder. It removes the
  deprecated names, keeps a REMOVED table for clear messages, documents the freeze and checks
  the signed install by reading the code.
- **1.0.0 is held for the user.** Publish only after the user confirms
  `docs/CHECKLIST-1.0.md`, or explicitly says to ship without it. The gates only they can
  close:
  - Entra at work;
  - the signing identity via a keyboard install;
  - `--check-config` on the work Mac;
  - a day on panes;
  - the work sites.
- **Release flow:** see the previous releases.
  1. In `.claude/worktrees/release`, create `rel-1.0.0` from origin/main and merge the phase F
     branch.
  2. Bump to 1.0.0, with the PKGBUILD pkgver, and date the `[1.0.0]` CHANGELOG section.
  3. Gates and the audit, then `release.sh`, then the smoke test.
  4. Push, tag, run `gh release` (not a prerelease), and upload. A mechanic builds Linux and
     runs makepkg.
  5. Install locally, signed this time if the identity exists.
