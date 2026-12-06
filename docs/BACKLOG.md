# Backlog: open items carried into klugutils (2026-11-20)

Collected from each product's session when its own repo froze. Each repo is clean at its last release, and that release is synced here.

| Product | Repo, frozen at |
|---|---|
| Ply | v3.11.1 |
| Kludge | v8.7.0 (help from one source); 8.6.1 cleaned Rust 1.100 |
| Issei | v3.2.1 |
| Tatami | v1.3.7 |
| Ermine | v3.4.2 |
| Yoink | v1.1.0 |
| Pluck | v3.33.3 |

## Blocks `klug migrate` (docs/plans/klug-migrate.md; ended 2026-12-04 with the `last-migrate` tag)
- **Issei's Keychain account depends on the store's path.** `db::key::account_for` (products/issei/src/db/key.rs:148) returns `db-key` only when the store dir is `<home>/.config/issei` (`real_root()`, line 142). Any other dir gets `db-key-<sha256 prefix>`, so after the rename to `data/issei` the store won't open, and migrate rolls back.
  - Fix: `real_root()` accepts the new dir too, through klug-paths.
  - `data_dir` honours `$XDG_CONFIG_HOME` but `real_root()` doesn't, and that stays: honouring it would move an XDG user's hashed key to `db-key` and hand a scratch run that sets `XDG_CONFIG_HOME` the real account (klug-paths review, 2026-11-20). `--migrate` refuses a store whose account is hashed.
  - Test: the real account for both dirs, a hashed one for a scratch dir.
  - **Checked (2026-11-20): five products have the same pattern.** Each gives `db-key` only for its old default folder and a hashed account for any other, so each needs the same fix (accept `~/.klugutils/data/<t>` as real, through klug-paths, with the same test):
    - Ply: `keystore::account_for` (products/ply/crates/ply-daemon/src/keystore.rs:81), default `~/.ply`, and never when `PLY_STATE_DIR` is set;
    - Kludge: `key::account_for` (products/kludge/crates/kludge-storage/src/key.rs:423), default `~/.kludge`;
    - Issei: above;
    - Pluck: `paths::key_account` / `dir_tag` (products/pluck/src/paths.rs:66), default `~/.pluck`;
    - Ermine: `store::account_for` (products/ermine/crates/ermine-app/src/store.rs:209), its `real_dir()`.
  - Yoink and Tatami use no Keychain item.
- **Tatami:** the daemon's signature must stay the same identity, or macOS drops Accessibility. That re-grant is the expected one-time cost of the shared certificate. `state.json` and the saved profiles and desks must move with it, or your layouts are lost (products/tatami/CLAUDE.md).
- **The recovery recipient** (`~/.config/dhishumb/recovery.pub`) is read by Issei (src/db/recovery.rs:26, plus messages at src/cli.rs:1038 and :1174), Kludge and Pluck. It moves to `~/.klugutils/recovery.pub`, read new-then-old.
- **Issei's install** must keep running `doctor --apply` in the foreground after re-signing. That run takes the Keychain prompt; until it does, Pluck's `--json` calls get "store unlock" refused.

## Development in klugutils (step 1)
- **The tag scheme.** Per-product tags (`ply-v3.11.2`) or one klugutils tag (`klug-YYYY.MM.DD`), or both. It decides:
  - Issei's `scripts/check.sh`: its fresh-clone step clones its own repo and fails from products/issei; its version-pin checks, README/INSTALL pins and pre-push hook assume Issei's own repo;
  - each product's release rules in its CLAUDE.md.
- **Annotated tags only.** `git push --follow-tags` skips lightweight tags (Tatami's v1.3.7 was missing on the remote at first).
- **sqlite-vec name clash.** Issei and Kludge both vendor a path crate `sqlite-vec 0.1.10-alpha.4` with different build.rs files. In a shared target dir the wrong one runs. Rename one, or make it one crate in `shared/`.
- **Rules to carry into the products' CLAUDE.md files:**
  - Cargo 1.100 moved test binaries and OUT_DIR: use `CARGO_BIN_EXE_*`, never count folders up from `current_exe` or OUT_DIR;
  - never probe the user's plyd with a mismatched version;
  - installs need the user present for the Keychain prompt.
- **Installs:** each installer accepts `SIGN_IDENTITY` (Ermine's defaults to ermine-codesign; Issei's is in scripts/codesign-lib.sh:25 and install.sh:120).

## Waiting on upstream
- **age 0.12** would drop the proc-macro-error2 notice (Pluck, Ermine, Ply). It's blocked by RUSTSEC-2026-0387 (crypto-bigint 0.5.5 through p256). Ermine and Ply hold fixtures sealed by 0.11 for that move. When it's done, remove `[future-incompat-report]` from each `.cargo/config.toml` and drop the audit ignores (RUSTSEC-2026-0387; Issei also ignores RUSTSEC-2026-0374).
- **Ply wgpu 22 → 29** (glyphon 0.11, cosmic-text 0.18) drops `block`. The first try hit 42 compile errors. It needs a builder pass, a check on screen (text, colours, cursor, popups, sidebar, resize, kitty images) and a PLY_LATENCY measurement. Several audit ignores (paste, rustybuzz, lru) may drop out with it.
- **Yoink dioxus 0.6 → 0.7** drops `block` from the mobile app's desktop preview.

## Never seen live
- **Ply:**
  - the ⌘t/⌘s sidebar (3.11.0): mouse clicks go to the pane below. The default (`sidebar` vs `hidden`) follows your verdict;
  - the history fix (3.10.1): after installing, type one command in an old shell, then ⌘g r / ⌘g d.
- **Ermine** (checked only on megabox):
  - pane-fullscreen (Cmd-p f);
  - the 3.4.0 layout keys (Space i, Space 0, Cmd-p 0).
- **Tatami:**
  - fullscreen windows across dock/undock (1.3.6): the desk-change path;
  - the window left on screen after a workspace switch (work Mac). The root cause isn't found. If it recurs, grab the daemon log line "window is not where its app said" within the hour.
- **Issei:** `story find` and the Jira group against a real Jira (Cloud vs Server, `@me`, a 401).
- **Pluck:** S3 more-keys and Repos on rust-lang/rust (3.32.0).

## Known bugs
- **Ply:**
  - typing glitch on the home Mac only (the first two cells show typed `sc` instead of the prompt). Ask: does Ctrl+L fix it, and on which screen?
  - `diff <rev>` palette argument mangle;
  - daemon tests that time out leak their plyd;
  - `persist_all` lock order;
  - macOS listen backlog 128.
- **Tatami:** after a hot swap with a fullscreen Space in front, Plyterm is unmanaged until the next rescan.
- **Ermine:**
  - Chromium's "Teardown watchdog expired" on quit (cause unknown);
  - CLAUDE.md still says `:prs` (it's `:pr` since 3.2.0). Waiting on your OK.
- **Pluck:** the 3.32.0 big-level test flakes under heavy load.
- **Yoink:**
  - 14 clippy suggestions (collapsible ifs and the like);
  - `cargo audit` reports 3 vulnerabilities and 23 warnings in quick-xml 0.39.4 and webbrowser 0.8.15, both from yoink-mobile (before 1.2.0 too).
- **Never seen live after the migrate build:** Tatami's real `--migrate` stop, plist reload, ping and rollback (a scratch tatamid would manage the real desktop); every product's real Keychain key proof under `klugutils-codesign`.

## Kludge (from its session)
- **Done:** the help fix shipped as kludge-v8.7.0 (0a3b2cc0); see products/kludge/docs/plans/help-one-source.md.
- **Behaviour bugs the help audit found.** The help now says what the code does; each needs a decision or a fix:
  - Git: the rebase planner ignores `Y`/`N` until it closes; the Preview drops the keys every other pane takes (`P p c W H T M + U I D`); the reflog swallows `Y`/`N`.
  - HTTP: WebSocket `x` closes the request tab, not the socket (the pane's footer says it closes the socket); while typing a WebSocket message, tab letters (`s S x y Y v A E I ' ] [ } {`) act instead of being typed.
  - Editor: `:bpcond!` / `:bplog!` / `:bphit!` with no space are "not an editor command"; the launch picker ignores `q` (the exception picker closes on it).
  - Notes: `i` (attach an image) and `Tab` never reach the tab (the shell takes them first); the DB view's `Tab` is dead the same way; the Notes filters drop the filter on Enter; the DB filter's Enter keeps the prompt open; `:w` in the Notes editor saves nothing.
  - Settings: with the tree focused, `a A d y p g G z` act on the hidden grid row.
  - Cloud: on the Valkey "no connection" screen, `?` opens value search on an empty pane.
  - Shell: `!norag <prompt>` is "unknown command" (only `!<agent> !norag ...` works); the terminal's Maximized state is unreachable by any key; with the chat focused the shell takes Esc, so it never cancels `!apply` or the `!agent` confirm, or closes the `@` picker; F1 / F3 / F4 do nothing while the chat or terminal has the keys.
- **The test-binary guard is path-based:** a test binary copied outside `target/` is not seen as a test, so it read the real recovery.pub and sealed the test key in temp dirs (seen three times during the help work; the blobs are deleted). Consider an extra signal besides the path.
- **A real panic risk:** HTTP `poll_tests::a_placeholder_overrides_neither_shared_nor_a_collection_var` hit a subtract overflow at kludge-tab-http lib.rs ~10174 once (the background collection load racing the test).
- **Load-sensitive tests:** `slm_cmd::tests_v4::the_pr_set_holds_out_its_eval_and_eval_runs_headless`; the glyph guard's 60 s settle under heavy load.
- **Small:** `measure_help_recall`'s header names `ollama:nomic-embed-text` while it loads bundled BGE; the golden `compact_system_prompt_6_3.txt` keeps its 6.3 name though its text changed; the tree is not rustfmt-clean under rustfmt 1.11 (`cargo fmt --all` touches about 113 files); help recall dev / dev-guides dipped 3 items each in 8.7.0 (misses listed in the measure log).
- **Older follow-ups:**
  - the embedding cache across branch switches;
  - a path-level index run;
  - the help sidebar truncating titles;
  - the cold first `G` taking 316 ms;
  - the `kludge-llm-N` rayon thread priority.

## Found during the migrate build (2026-11-20)
- **Kludge's gates on Rust 1.100:**
  - clippy `-D warnings` fails with 57 findings in code the build didn't touch (41 in vendor/aalpaca-lite, 13 in vendor/edtui, and kludge-log, kludge-config `expand_tilde`, kludge-storage transfer.rs and encrypt_migration_tests.rs);
  - `scripts/audit.sh` reports RUSTSEC-2026-0502 (sqlcipher-src 419.0.6, fixed in 420+; needs a rusqlite/sqlcipher bump) and RUSTSEC-2026-0543 (chrono unmaintained);
  - the tree isn't rustfmt-clean (1218 hunks, unchanged).
- **Products' install docs point at their frozen repos** (Ply's README and USER_GUIDE: `gh release download v3.11.1 --repo dhishumb/plyterm`, `git checkout v3.11.1`). They should say `klug install <t>` from klugutils.
- **Kludge's update check:** install.sh writes `install.json` only when `products/kludge/.git` exists, which never happens in the monorepo.
- **Kludge's socket-in-folder migrate run** wasn't done in scratch (the path is over 104 bytes under $TMPDIR): `TMPDIR=/tmp ./scripts/test-migrate.sh --socket-in-data-dir`.
- **Ermine 3.5.0, not verified:** Linux (smoke, install.sh, tests/migrate-scratch.sh on megabox); a release build and real signing; `--migrate` on the real account (`db-key` and the cookie key read before and after); tests/smoke.sh on this build. products/ermine/CLAUDE.md still describes ~/.ermine only.

- **(Fixed 2026-12-04: the test no longer reads the home.) Kludge `kludge-dap` test assumes the old home:** `manager::debugpy_tests::install_command_prefers_what_exists` expects `~/.kludge/dap/python` and fails on a migrated Mac. A test must not read the real home.
- **Kludge: rustfmt 1.11 reformats 95 files at HEAD,** and clippy `-D warnings` fails in kludge-log, kludge-storage and kludge-config (Rust 1.100 lints). Do it as one formatting-only commit.
- **Pluck Flows: Ctrl+s to save a flow's edited body.** Kludge has no verb for saving an entry's body yet (`http flows save`).
- **Ply 3.13.0's centre finder is gone.** "Move pane to…" keeps a move-only picker; a sidebar mode for it would be the follow-up, if wanted.

## Plans not started
- Ply: remote attach (docs/plans/remote-attach.md).
- Ply: shell absorb step 8 (trimming .zshrc). Ask first; never edit ~/.zshrc unasked.
- Issei: cloning in the story flow (yours, later). The DEMO-1 story is still in your store.
- Ply's docs/RELEASING.md release-notes command is broken, and no GitHub releases are made (tags only).

## Housekeeping (needs your OK)
- Ermine's release worktree keeps dist/ tarballs from 1.18.2 to 3.4.2 (about 160 MB each) and target/.
- Ply's repo: two stale agent worktrees (`git worktree remove`), an old `.claude/settings.local.json`, and a photo (`1000016777.jpg`).
- megabox: `~/ermine` is a tar copy, on Rust 1.99.1. klugutils needs its own megabox smoke path. Linux work is paused until the move is done.
- Home Mac on Ply 3.13.0, Kludge 8.9.0, Tatami 1.5.0, Pluck 3.37.0 (2026-11-24). klug 0.4.1 password check proven with `klug grant --setup`; the first no-dialog `klug update` is still to be seen at the next product change. Pluck's 2 Secrets need one Always Allow each at first use.
- **Scratch Keychain leftovers:** 9 `db-key-<12 hex>` items in the login keychain (7 Ermine, 1 Ply, 1 Pluck), left by test runs. Delete them, and stop Ermine's tests leaving them (Ermine's session).
