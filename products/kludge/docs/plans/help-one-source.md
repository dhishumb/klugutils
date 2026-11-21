# Help from one source (2026-11-18)

The owner: "take a pass at the help we have and verify all is correct. i
feel it has become a giant mess." The decision was **one source**.

## What the audit found

There were six read-only sweeps, one per area, with the code taken as the
truth. The working lists are in the session scratchpad, `help-audit/*.md`.

| Area | Wrong | Stale | Missing | Conflict |
|---|---|---|---|---|
| Editor | 10 | 6 | 20 | 7 |
| Git | 18 | 5 | 17 | 6 |
| HTTP | 19 | 7 | 15 | 7 |
| Cloud | 6 | 11 | 13 | 5 |
| Notes / DB / Settings / Files | 21 | 10 | 21 | 6 |
| Global / chat / CLI | 17 | 14 | 20 | 2 |
| **Total** | **~91** | **~53** | **~106** | **~33** |

**Why it drifts.** Most tabs hold the same key in 7-9 places:
1. the `HereKey` tables;
2. `Tab::help_sections`;
3. `Tab::hints`;
4. the generated `help_reference.md`;
5. the tab's guide;
6. `docs/guides/keybindings.md`;
7. the README;
8. the crate's `CLAUDE.md`;
9. for chat, `!help`, the palette catalog, and `chat.md`.

Only (4) is checked against (2). The three in-code copies already
disagree with each other, for example:
- the editor's insert-mode Tab;
- the editor's `B` blame row;
- the Notes filter's Enter;
- the HTTP response `h` / `l`.

The guides ship inside the binary (`help_corpus.rs`), so a stale guide
line is a wrong answer from `kludge keys` and from help search.

## The shape after

1. **Keys live in one table per pane or state:** the tab's `HereKey`
   tables, each with a section title.
   - `help_sections` and `hints` are derived from them, never written by
     hand.
   - The shell's global keys, the leader trees, the chat commands (one
     table feeding `!help`, the palette and the reference) and the
     search modal follow the same rule.
2. **`docs/guides/keys.md` is generated** from those tables and replaces
   `keybindings.md`.
   - It is blessed like `help_reference.md` (a test fails on drift and
     names the bless command).
   - It is shipped in the corpus, which gives one key answer.
3. **Guides are task walkthroughs**, for example "import a curl as a
   flow", "first debug session", "resolve a conflict".
   - They link to `keys.md#<tab>` for the keys and carry no key tables.
     A guard test fails on a table headed `Key` in any guide but
     `keys.md`.
   - No version tags or changelog prose; the history is the CHANGELOG.
   - Contributor detail moves to the crate `CLAUDE.md`.
4. **The README** keeps what kludge is, install and upgrade, a short tour
   and links. Its key and CLI sections are dropped. `kludge --help`
   lists every area and verb (from the `VERBS` tables).
5. **Retired:**
   - `docs/USER_GUIDE.md` is deleted.
   - `docs/guides/env.md` is deleted and out of the corpus.
   - `docs/WHICH_KEY.md` moves to `docs/plans/` (a design doc).
   - The `help_reference.md` preamble's stale tab list is replaced.
6. **Where the help describes a better behaviour than the code has**,
   for example the rebase planner's `Y` / `N`, the session decides per
   case: the code is fixed, or the help says what the code does.

## Phases

1. **Mechanism (one builder, lands first).** Derived `help_sections` and
   `hints`, the generated `keys.md`, the guard test, one chat-command
   table. Proven on one tab (Files, the smallest).
2. **Per area (parallel builders in worktrees, rebase-merged).** Each one
   moves its tab onto the mechanism and fixes every finding in its
   audit list. It then rewrites its guide as walkthroughs and fixes its
   crate `CLAUDE.md` tables:
   - Editor;
   - Git;
   - HTTP;
   - Cloud;
   - Notes + DB + Settings + Files.
3. **Global, chat, CLI, README and the root `CLAUDE.md`.** This includes
   the root file's Cloud tab (five views, Lambda included).
4. **Gate and release (minor).**

## Done (8.7.0)

All four phases landed on one branch, each area built in its own worktree
and merged:

- Every tab, the shell's global keys and leader trees, the search modal
  and the chat commands are `HelpTable`s; `help_sections`, `hints`, the
  Here section, `!help`, the palette and `docs/guides/keys.md` are
  derived from them. The HTTP and Settings profile grids share the
  `profile_grid_keys!` rows.
- `docs/guides/keys.md` is generated (`keys_md_is_current`, bless with
  `KLUDGE_BLESS=1`) and shipped in the help corpus; `keybindings.md`,
  `help_reference.md`, `env.md` and `USER_GUIDE.md` are gone.
- Every guide is a walkthrough; `guide_scan::KEY_TABLE_ALLOW` is empty
  and stays, so a new `Key` table in a guide fails.
- The README is an overview; `kludge --help` lists every verb from the
  areas' `VERBS` tables.
- The audit's findings are fixed in the tables (the code kept where it
  was right, the help corrected).
