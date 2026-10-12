# Handoff — kludge at v4.0.0 (2026-10-10)

For the next session (any agent, any terminal). Read this, then
`CLAUDE.md`, then the crate guide of whatever you touch. The owner is
Vikram; he tests at work on a clone that can only `git fetch` (code
never leaves that machine - changes come home as prose; see
`work/port-from-work.md`).

## Where things stand

- **Installed locally: v4.0.0.** Tags since the last handoff-worthy
  point: 3.27.0 (keys cleanup, Dynamo query, Valkey views) ... 3.34.1
  (six daily-driver passes) ... **4.0.0 (SQLite replaces LanceDB)**.
  `CHANGELOG.md` has every release with an Upgrading section; the
  `[Unreleased]` section is empty.
- **4.0.0's first start migrates the store**: `~/.kludge/lance/` ->
  `~/.kludge/kludge.db`, verified byte for byte, then `lance/` is
  renamed `lance.bak-<stamp>/`. A verify-only run against the owner's
  real store passed (14 tables, 41 rows, 755 vectors, 206 ms). If a
  start reports `migration failed`, it stays on Lance; `kludge
  migrate-lance` retries, `kludge db restore-lance <backup>` goes back.
  Lance survives only in the migrator behind the `lance-migrate`
  feature (default on in 4.0.x) - **drop it in 4.1** along with the
  `KLUDGE_LANCE_PATH` alias.
- **Work clone**: no overlay files any more. Upgrade = `git fetch
  origin --tags && git checkout vX.Y.Z && ./scripts/install.sh
  --upgrade && kludge server restart`. OAuth presets, Adapt tables,
  ElastiCache caches are all data in profiles (`ELASTICACHE_CACHES`;
  discovery was removed in 4.3.0).

## Unverified at work (needs the real environment - ask for these lines)

Each prints a value-free line; adapt the parser from it.
- Ping SSO login (`CLOUD_LOGIN_URL`): the `credentials:` line of
  `kludge cloud check <profile>`; PingID second factor is deliberately
  refused (`CLOUD_LOGIN_CMD` is the bridge).
- Vault (`VAULT_ADDRESS`, AWS IAM auth, KV v2): `vault` line of
  `cloud check`; the role / mount / server-id header guesses.
- Adapt rev 2: the five table suffixes, the user-store field names,
  `A` on a Valkey hash.
- `ELASTICACHE_CACHES` in the profile (no discovery since 4.3.0); the
  one-time conversion of typed aws rows into the `shared` profile.
- DynamoDB query form and filter expressions; Lambda view; the
  resource-scoped S3 / Dynamo paths.
- HTTP: Digest / NTLM / SigV4 against real servers; client certs;
  `kludge http run` reports.
- The ship pipeline against a real `gh`; PR inline comments / suggestions
  / resolve.
- Notes vault sync with a real folder; `kludge notes import` of the
  OneNote-as-markdown folder.
- The session switcher and the update check over a real remote.

## Small follow-ups left by the builders

- `<leader> <leader> <leader>` (session switcher) does not open from
  inside an editor buffer (the editor owns the leader there); post
  `TabAction::OpenSessionSwitcher` from the editor's tree.
- The editor's which-key sheet / help do not list `<leader> t S`
  (ship pipeline) - add the row.
- Notes never claims `Tab`; decide whether it should (the `b` key
  focuses the Links section meanwhile).
- `ctrl+h = tab.http` in the default keymaps collides with terminals
  that send `^H` for Backspace.
- `percent_s_on_ten_thousand_lines_is_fast` and
  `sse_renders_incrementally` are timing-bound tests that can flake
  under load (the SSE one counts process-wide profile reloads).
- `work/upgrade-to-3.26.0.md` predates 4.0; the steps still hold with
  the newest tag, but the file name is stale.

## Deliberately out of scope (owner's call)

Chat utility commands (`!ts !uuid ...`), Cloud services beyond
Valkey / S3 / DynamoDB / Lambda / Vault / Adapt, the Files `fzf` jump,
Microsoft Graph for OneNote, PingID MFA.

## How work gets done here

- The session designs (`docs/plans/<slug>.md` with Goal / Design /
  Files / Tests that must pass / Measurement / Builder brief), briefs a
  `builder` agent, reviews the report (not the diff), gates, commits,
  releases. Builders never commit in the main tree; in a worktree they
  commit once on a named branch (the harness may name the branch
  `worktree-agent-<id>` instead - merge that one).
- **Parallel builders** run in `isolation: "worktree"` on disjoint
  crates; commit the plans first; rebase each branch onto main in its
  worktree (`CHANGELOG.md` conflicts every time - keep both blocks,
  HEAD first), `git merge --ff-only`, remove the worktree. Don't run the
  gate while others compile: load 20-60 flakes the network-timing
  tests. Each worktree builds its own `target/` (8 GB with
  `CARGO_PROFILE_DEV_DEBUG=0`); the main `target/` once reached 642 GB -
  delete it when it grows.
- **The gate** before any tag: `cargo test --workspace --no-fail-fast`
  (exit code, not a piped summary), a plain `cargo build -p kludge-core`
  (a `cfg(test)` import once broke the release binary while every test
  passed - v3.34.0), `cargo check --no-default-features -p kludge-core
  --tests`. Then: `Cargo.toml` line 11 version, `cargo update -w`,
  README `git checkout vX` pins, CHANGELOG header + Upgrading, commit
  `release: vX — ...`, annotated tag, push main + tag, `cargo build
  --release`, `SKIP_BUILD=1 ./scripts/install.sh --upgrade`, `kludge
  --version`. Every change ships as a bump (patch / minor / major).
  Build the release from a clean detached worktree of the tag if a
  builder is editing the tree.
- Commit trailer: `Co-Authored-By: Claude Fable 5.1 <noreply@anthropic.com>`.
- Rules that bit us are in `CLAUDE.md` under "Daemon-era rules" (tests
  never wait on the clock; no process-wide counters in assertions;
  every change source feeds `last_change`; no bare Space; every
  editable buffer is a full vim buffer; ASCII chrome with two guards).

## Owner preferences worth knowing

No Alt or Ctrl built-ins (Ctrl is available through the user keymap
now that he is on plyterm); no capitals in chords; `?` opens on the
Here section, never a hint bar; decide small UI fixes without asking;
install locally after every release; help / docs / Here tables updated
with every key; screenshots he drops into the repo are read then
deleted, never committed; secrets never in chat, logs, or exports.
