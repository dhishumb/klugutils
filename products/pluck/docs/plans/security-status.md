# Security pass: status

The one place to check (kept by Pluck's session). The standard is
`security-baseline.md`, and the command contracts are in `pluck-move-mac.md`.

| Product | Version | State |
|---|---|---|
| Tatami | 1.3.4 | installed here |
| Issei | 2.0.6 | installed here (reads Kludge through its CLI: 1 repo) |
| Pluck | 3.17.3 | installed here |
| Kludge | 7.2.0 (includes 7.1.1) | installed here (store encrypted) |
| Ply | 3.0.4 | installed here (state open) |
| Ermine | 2.0.1 | installed here |

## Every product is out (2026-11-05). Install order, on each Mac

Pluck, then the recovery key, then Tatami, Kludge, Issei, Ply, Ermine;
each later install seals itself to the key at its first start.

## After every product is out

1. Done in Pluck 3.17.1 / 3.17.2: Kludge 7.1.0 queries over stdin; recovery status read
   from Ply (`ply store status --json`, 3.0.0+) and Ermine; the
   rebuild-per-cdhash Keychain rule (install.sh opens the store in the
   foreground once so the one prompt comes at install; the daemon reads
   without interaction and shows "locked: run pluck store unlock"
   instead of hanging; a `pluck store unlock` verb); install.sh meets
   the safe-upgrade rule (backup, prove the key, check, roll back);
   checked live.
2. The user, on each Mac: narrow the old signing keys (`pluck-codesign`,
   `pyre-codesign` (Ply's), `tatami-codesign`; also `ply-` and `sono-`) to
   codesign only in Keychain Access; then `pluck recovery create` (in
   Pluck or a plain terminal, never through Claude); then `pluck
   recovery status`, which shows every product as sealed.
3. Optional: delete local Time Machine snapshots taken before the
   upgrade (`tmutil listlocalsnapshots /`).
4. Later: Pluck's "Move to a new Mac" action.

Home Mac: everything installed 2026-11-05 23:05; the recovery key is next (the user makes it). Work Mac: same order, Kludge 7.2.0.

Home Mac: recovery key created by the user 2026-11-05 23:07 (public half age1grsvc8x…2fnq3); all six products sealed to it (pluck recovery status). Left: Issei 2.0.6, narrowing the old signing keys, the work Mac.

Work Mac: done 2026-11-06. The user upgraded each product by hand (not upgrade-all.sh), made the work recovery key, narrowed the signing keys, and sealed Pluck and Ply by hand; every product reports "sealed to the current key". Gaps found: Settings › Create recovery key does not seal Pluck itself (only the daemon's next start does), and docs/upgrade-all.md says to choose Always Allow on every prompt, though the trust-settings and keychain-unlock prompts have no such button. Both are open; the user has not asked for a fix.

2026-11-06, the user's feedback round:
- Pluck 3.17.4 (9bd8962) adds Artifactory's repository setting, seals Pluck when the recovery key is created, and fixes the seal wording. It also changes the Ply picker: the open window's new pane comes first, and with Ply 3.2.0+ it offers to go to the launch already running. It renders Issei 2.0.7's lines. Tagged and pushed; not installed on the home Mac (the Keychain prompt needs the user).
- Issei 2.0.7 (65f4107): Python apps run in their venv, and an existing .env.issei.bak is never overwritten.
- Ply 3.2.0 adds `ply focus-pane`; 3.2.1 makes a bare `ply` from a script print help instead of opening a window. A second window on a session was Pluck's picker choosing a session with no window, not a Ply bug.
- Work install order: Ply 3.2.1, Issei 2.0.7, Pluck 3.17.4. scripts/upgrade-all.sh keeps its earlier minimums (the one-time pass is done).

2026-11-09, second feedback round:
- **Pluck 3.18.0:**
  - HTTP is on the main menu, with formatted JSON responses, a Providers (Adapt) level, and Edit and send (needs Kludge 7.3.0).
  - The Ply picker offers a new pane next to the project's panes (needs Ply 3.3.0).
  - It renders Issei 2.1.0's venv lines.
  - Tagged and pushed; not installed here (the Keychain prompt needs the user; this Mac is still on 3.17.3).
- **Kludge 7.3.1:** `http send --edit -`; rusqlite 0.41.1 for RUSTSEC-2026-0459.
- **Issei 2.1.0:** venv for every app kind, a per-app `--venv` setting, activate mode, and the import-error diagnosis; rusqlite 0.41.
- **Ply 3.3.0:** `run --split … --at <pane>`; 3.4.0 adds `floating` to `ls --json` panes, which Pluck 3.18.0 already reads.
- **Open:**
  - SQLite 3.54.1 needs a libsqlite3-sys release on sqlcipher-src 420; then bump Kludge, Issei, Ply and Ermine.
- **Install order (both Macs):** Ply 3.4.0, Kludge 7.3.1, Issei 2.1.0, Pluck 3.18.0.

2026-11-09, third round:
- **Pluck 3.19.0:** the note editor gets find/replace, line tools, JSON format, monospace, wrap, and open in Kludge or $EDITOR; a JSON viewer (fold, browse, find, copy value and path); Open in Kludge for requests; Issei › Token. Tagged and pushed; not installed.
- **Kludge 7.4.0:** `--tab http --request`, and tests never seal to the real recovery.pub. Needs `kludge server restart` (protocol 20).
- **Issei 2.2.0:** `issei token …` and `issei settings get|set`.
- **Issei 2.2.1:** a uv workspace's `.venv` above the project root is found (up to the nearest `uv.lock` or `[tool.uv.workspace]`, never past $HOME), and `UV_PROJECT_ENVIRONMENT` is honoured. Fixes the work Mac's Streamlit app (`python server.py`, custom packages) launched from Pluck's Issei finding no venv. Pluck needs no change: the pane inherits plyd's HOME.
- **Ply on the home Mac:** 3.2.1 → 3.4.1 hot-swapped 2026-11-10 (same daemon pid, every shell kept), from 22c48a4 (a session made while the state is locked keeps its saved tabs). Plyterm wasn't relaunched: the installer's `pgrep -x ply` missed the running window. Ply's to look at.
- **Ply 3.4.1:** debug builds never read the real recovery.pub.
- **Ermine:** checked read-only. Its unit tests read only `$DHISHUMB_RECOVERY_PUB` (None otherwise), so the only gap is a shell that exports it, as Kludge and Ply had. Optional fix for its session.
- **Pluck 3.20.0:** kg search hits and code details coloured, with a code view (gutter, syntax colour, folds, find, copy line and path, open in Kludge at a line, Alt+Down/Up between hits).
- **Pluck 3.21.0:** JSON formatted in every view (Cloud S3/Valkey/DynamoDB, DB values, Kludge notes; clipboard items and notes read-only with Ctrl+o), JSON inside JSON strings expanded with masks kept, kg search previews the hit's function and leads with the file name. Not seen rendered yet.
- **Pluck 3.22.0:** the main menu grouped (Clipboard, Notes, Browser, Code, Data & cloud, Run, System) with generic names; a Browser entry driving Ermine through ermine-cli (Google, self-hosted Confluence set in Settings › Browser, tabs, panes, bookmarks, extras); reading views open expanded (Ctrl+Shift+m toggles). Ermine's JSON shapes are from its RPC.md, not a live read (Ermine wasn't running); not seen on screen yet.
- **Pluck 3.22.1:** the panel no longer closes on focus loss (Esc or the hotkey close it; the hotkey raises it from behind another app); Ctrl+Shift+h tucks it away with its run kept, and a tuck masks revealed secrets again; handoffs to Ply or an editor hide on success; the click that refocuses it selects a row without acting. Window activation not seen on a real screen yet.
- **Pluck 3.23.0:** Browser's blank list is New tab, Tabs, Bookmarks, Extensions, Help; Enter new tab, Shift+Enter new pane, Ctrl+Enter private on every row that opens a page. Private tabs need Ermine 2.2.0 ("private-tabs" in `--json version`); before that Ctrl+Enter on New tab is a private window and page rows refuse. Typed text never reaches a `:command` line. Not seen on screen yet.
- **Pluck 3.24.0:** Run is one row per project or profile (Enter run, Ctrl+t test, Left/Right env, prod confirms); HTTP import from a link (Kludge 7.7.0; a token on stdin only) and an Auth row per send.
- **Pluck 3.25.0:** Shift+Enter debugs in a new tab of Ply's `debug` session (Issei 3.0 `--debug-apps`/`--events`, Kludge 8.0 `debug --set` on the left at 65%, Ply 3.5 manual tiling); per-app run or debug chooser; stories branch in Kludge's Git tab. Events file 0600 in the outside dir. All against contracts and fakes; not run on the real stack. Ply passes PATH only; 3.25.1 sends UV_PROJECT_ENVIRONMENT as `env K=V` in front of issei.
- **Ply 3.5.1** fixes the installer's relaunch miss (pgrep skipped the window as an ancestor).
- **Install order (both Macs):** Ply 3.5.1, Kludge 8.0.0, Issei 3.0.0, Ermine 3.0.0, Pluck 3.25.2.
- **Home Mac, 2026-11-11 19:41:** Kludge 7.6.1 (already installed by its session), Issei 2.2.1 (store v9 → v10, copy at issei.db.pre-2.2.1), Pluck 3.17.3 → 3.22.1 (backup pre-3.22.1; daemon on 3.22.1, hotkeys ok). Work Mac: not yet.
- **Home Mac, 2026-11-12 08:25:** Ply 3.5.1 (plyd hot-swapped in place, same pid, shells kept), Kludge 8.0.0 (installed by its session; store encrypted, new server answers), Issei 3.0.0 (store v10 → v11, copy at issei.db.pre-3.0.0; its Keychain prompt waited ~9 min for the user), Ermine 3.0.0 (release tarball, sha256 checked; wasn't running, nothing swapped), Pluck 3.25.2 (backup pre-3.25.2; daemon on 3.25.2, hotkeys ok). Build dirs removed. Work Mac: not yet.
- **Pluck 3.25.3:** only code search opens expanded; a tucked view is set aside rather than lost, and Ctrl+Shift+h is registered globally only while something is tucked. The global key is not yet seen working from other apps.
- **Pluck 3.26.0:** Jira keys and `@user` in Browser (a Jira address, Issei's `jira-url` by default) and in Stories (Issei 3.1.0 `story find`); HTTP export (Kludge 8.1.0, no secret values, into ~/Downloads); flows (Kludge 8.1.0 entries; a curl import tries a dry run first). Built against Kludge's pinned contract before its release; check the live JSON against the `kludge-8.1-spec-*` fixtures before installing.
- **Issei 3.1.0:** `story find`; rusqlite 0.42 / SQLCipher 4.20.0 for RUSTSEC-2026-0502 (store form unchanged).
- **Next install order (both Macs):** Kludge 8.1.0, Issei 3.1.0, Pluck 3.26.0.
- **Home Mac, 2026-11-12 23:15:** Kludge 8.2.1 (installed by its session), Issei 3.1.0 (store v11, no change), Pluck 3.25.2 → 3.27.1 (backup taken; daemon on 3.27.1, hotkeys ok). Build dirs removed.
  - Checked live, read-only:
    - `http entries` on a real collection gives `[]`.
    - `http export` in postman, curl and hurl gives the same JSON keys as Pluck's spec fixtures.
    - `exists (--force overwrites)` exits 1.
    - A dry-run curl import gives `kind: entry` (entry null when nothing is captured) and `kind: request`; nothing was saved.
  - Not checked:
    - Jira (no `jira-url` on this Mac);
    - typed bookmarks (Ermine not running);
    - anything on screen, including Ctrl+Shift+h.
- **Home Mac, 2026-11-14 18:42:**
  - **Ermine 3.0.0 → 3.2.0:** release tarball, sha256 checked; the store key read with no dialog; smoke test passed; the download was removed. The extras command is now `:pr`.
  - **Pluck 3.27.1 → 3.30.0:** includes 3.28.0 (Browser jump list, PRs), 3.29.0 (Repos) and 3.30.0 (edit before send). Upgraded in place; the daemon runs 3.30.0, hotkeys ok, the store open with counts as before; the build was removed.
  - **Kludge 8.3.1:** installed earlier by its session.
  - **Work Mac:** not yet.
- **2026-11-14:**
  - **Ermine 3.3.0** is published (`:pane-fullscreen`, ⌘p f and Space f). Not yet installed; it waits for the user to be there for the Keychain prompt.
  - **klugutils:** `klug sync ermine v3.3.0` has pulled it into the mirror, and `klug plan` lists Ermine as the one install to do.
  - **Yoink 1.0.0** was installed through klug, its first real install.
- **2026-11-16:** the home Mac is on Kludge 8.4.0, Pluck 3.31.0 and Ermine 3.3.0, each installed from its own repo or release, not through klug. The user wants klug proven on megabox by hand first. Kludge backed up its store (`kludge.db.pre-8.4.0`) and restarted its server; Pluck's store and counts were unchanged after the upgrade.
