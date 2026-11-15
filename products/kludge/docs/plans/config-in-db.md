# Config in the database, a settings editor, and environment profiles

## Goal

`~/.kludge/` stops being a config directory. The four user-level
config documents (`config.toml`, `keymaps.toml`, `debug.toml`,
`rules.toml`) and the profile overlays live in LanceDB, with history;
`~/.kludge/` keeps only the database, the models, the run/socket dir and
logs. A Settings tab edits them in place — a property grid with add /
delete / copy / paste, a raw-TOML mode with validation, and history —
and the same tab edits **environment profiles** (`local`, `dev`, `qa`,
`prod`, `sandbox`): named sets of `KEY=value` pairs (connection strings,
base URLs, tokens) that replace the HTTP tab's private environments,
drive `{{KEY}}` substitution, import/export `.env` files, and mask
secrets.

## Design

### Phase 1 — the store

- **Documents stay TOML text.** Each config document is one KV row:
  table `config/docs`, key = document name (`config`, `keymaps`,
  `debug`, `rules`, `profile:<name>`), value = the TOML text. Parsing is
  unchanged: `Config::from_toml_str` (extract from today's
  `load_or_default`), `KeyMap::parse`, `DebugConfig::parse`,
  `Rules::parse`. *Why:* zero churn in every consumer, comments and
  ordering survive (the editor uses `toml_edit`, already in the tree via
  `toml`), and export/import is a file copy.
- **History.** Every save appends `config/history` row
  `<doc>/<unix_ms>` with the previous text; the last 20 per document
  are kept. The Settings tab lists them and restores one.
- **Load order** (`ConfigStore::load(doc)`): the DB row → on first run,
  a one-time import of the matching file from `~/.kludge/` (moved to
  `~/.kludge/imported/` afterwards, never deleted) → `DEFAULT_TOML` /
  the built-in default for that doc. `$KLUDGE_CONFIG_PATH` /
  `$KLUDGE_DEBUG_CONFIG` / `$KLUDGE_RULES_PATH` remain as explicit
  overrides for tests and isolated daemons only, documented as such.
  Per-repo `<repo>/.kludge/rules.toml` stays a file — it belongs to the
  repo.
- **Profiles** (`[profile] active` / `$KLUDGE_PROFILE`) keep their
  semantics; the overlay text is the `profile:<name>` document.
- **Who reads what.** The server owns the store (`Services`). The thin
  client no longer loads a config file: `Welcome` carries
  `ClientSettings { image_protocol }` (bump `PROTOCOL_VERSION`), and the
  client builds its `Picker` from that. CLI subcommands that need config
  without a server (`init`, `fetch-models`, `models`, `config …`) open
  the store directly (LanceDB allows concurrent readers; writes go
  through the server when one is running via `ClientMsg::ConfigPut`,
  else directly).
- **Reload.** `!reload` and a Settings-tab save both call
  `Services::reload_config()`: re-read from the store, swap the shared
  `Arc<Config>`, re-apply the overlay background, and post
  `TabAction::ConfigChanged` to every session's tabs (tabs re-read what
  they can live: editor decorations, git repos list, HTTP defaults; the
  rest applies on next open — say so in the tab's status line).
- **CLI:** `kludge config export [doc] [> file]`, `kludge config import
  <doc> <file>`, `kludge config edit` (opens the Settings tab), `kludge
  config list` (docs + last-saved). `kludge init` seeds the store rows
  instead of writing files.
- **Install.** `scripts/install.sh` stops seeding `config.toml` and the
  `*.example` dirs; `examples/` is deleted from the repo (its content
  moves into `docs/guides/` where still useful); `INSTALL.md` / README
  updated. Full install = binary + `~/.kludge/lance` created on first
  run.

### Phase 2 — the Settings tab

- New addon crate `kludge-tab-settings` (feature `tab-settings`,
  default-on), tab 7. Left: a tree — **Config** (`config`, `keymaps`,
  `debug`, `rules`, `profiles/…`) and **Environments** (`local`, `dev`,
  `qa`, `prod`, `sandbox`, …). Right: the selected node.
- **Property grid** over a `toml_edit::DocumentMut`: rows are
  `table.key = value` with the value's type; tables fold. Keys:
  `j`/`k`, `Enter` edit the value inline (single-line vim buffer; arrays
  and inline tables open the raw editor), `a` add a property under the
  current table (key prompt, then value; the value is parsed as TOML so
  `true`, `4`, `"x"`, `[1, 2]` get their types), `A` add a table, `d`
  delete with confirm, `y` yank the value to the clipboard, `p` paste
  the clipboard into the value, `Y` yank the whole document, `R` raw
  mode, `u` history, `/` filter, `w` save, `?` help.
- **Raw mode** opens the document in the shared vim `Buffer` (the
  Notes-tab pattern); `:w` validates by parsing with the real
  deserializer (`Config` / `KeyMap` / `DebugConfig` / `Rules`); on error
  the message shows the line and the document is not saved.
- **Save** writes the row, appends history, and triggers
  `reload_config()`; the tab's status shows what applied live.
- **History** (`u`): a list of versions with time and a one-line diff
  summary; `Enter` restores (which itself makes a history entry).

### Phase 3 — environment profiles

- **Store:** table `env/profiles`, one row per profile: `{ name, vars:
  Vec<{ key, value, secret: bool }>, cookies }`, order preserved. Seeded
  with `local`, `dev`, `qa`, `prod`, `sandbox` (empty). HTTP's
  `http/envs` rows migrate once: same-named merge (HTTP vars win on
  conflict, flagged in the log), others become extra profiles.
  `EnvStore` lives in `kludge-storage` so the HTTP and Settings tabs
  share it without depending on each other.
- **Active profile is per session** (`App`), default `[env] active =
  "local"`; the tab bar shows `env:dev`. `s` in the Settings tab sets
  it; the HTTP tab's environment picker reads the same store and sets
  the same per-session value. `{{KEY}}` substitution in HTTP resolves
  from the active profile (falling back to a `shared` profile if
  present).
- **Secrets.** A var is `secret` when set so, or when imported with a
  key matching `(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)`.
  Secrets render as `********`; `v` reveals the one under the cursor
  while the cursor stays; `y` copies the real value. Stored as plain
  rows in LanceDB like today's HTTP auth — encryption at rest is a
  separate item, noted in the docs.
- **`.env` import/export:** `I` imports a file (`KEY=value`, `export
  KEY=value`, quoted values, `#` comments) into the selected profile
  (existing keys overwritten, confirm shown with counts); `E` exports
  the profile to a path; CLI `kludge env import <profile> <file>` /
  `kludge env export <profile>`; `kludge env list`.
- **Editing** uses the same grid: `a` add var, `Enter` edit, `d`
  delete, `y`/`p`, `S` toggle secret, `c` copy a var to another
  profile, `C` clone the whole profile.
- **Blocks, not just single vars.** A profile must be editable as a
  whole and by chunks:
  - `R` opens the profile as `.env` text in the shared vim `Buffer`
    (`KEY=value` lines, secrets shown masked unless revealed with `v`
    first, comments allowed); `:w` parses every line, reports the count
    added / changed / unchanged and any bad line with its number, and
    saves. Anything can be pasted into that buffer.
  - In the grid, `V` selects a range of vars; `y` yanks them as `.env`
    lines to the clipboard; `d` deletes the range with confirm.
  - `p` in the grid with multi-line clipboard text (`.env` lines) adds
    every pair, showing `added N, replaced M`; a single-line paste edits
    the current value as before.
  - `c` on a selected range copies those vars to another profile
    (picker), `S` toggles secret on the range.
  - Secrets: masked by default, `v` reveals / hides the one under the
    cursor (or the range); no encryption at rest — a plain row, as
    today's HTTP auth.

### Rules held throughout

ASCII only (both glyph guards); all store I/O off the render path
(`poll` merges); per-session state for the active profile and editor
cursors; `.lock().unwrap_or_else(|e| e.into_inner())`; no tab crate
depends on another; no Ctrl/Alt keys; every doc change is a version
bump.

## Files

- Phase 1: `crates/kludge-storage/src/config_store.rs` (new),
  `crates/kludge-config/src/lib.rs` (`from_toml_str`, `DEFAULT_TOML`
  seeding, override envs), `crates/kludge-core/src/{app.rs, server/mod.rs,
  server/session.rs, client.rs, main.rs, init.rs, fetch_models.rs,
  models_cmd.rs, keymaps.rs, rules.rs, chat.rs (!reload)}`,
  `crates/kludge-dap/src/config.rs`, `crates/kludge-ipc/src/proto.rs`,
  `crates/kludge-tab-api/src/lib.rs` (`TabAction::ConfigChanged`),
  `scripts/install.sh`, `examples/` (removed), `INSTALL.md`, `README.md`,
  docs.
- Phase 2: `crates/kludge-tab-settings/` (new), `Cargo.toml` feature,
  `crates/kludge-core/src/app.rs` registration, help/palette rows.
- Phase 3: `crates/kludge-storage/src/env_store.rs` (new),
  `crates/kludge-tab-http/src/lib.rs` (envs → store, picker, `{{}}`),
  `crates/kludge-tab-settings/` (env grid), `crates/kludge-core/src/main.rs`
  (`env` CLI), `app.rs` (active profile, tab bar), config `[env]`.

## Tests that must pass

Gates: `cargo test --workspace`, `cargo check --no-default-features -p
kludge-core` (Settings off), clippy clean on touched lines, glyph
guards + Clear scan green.

1. **Store round-trip:** save/load each doc; history keeps 20; restore
   makes a new history entry.
2. **First-run import:** a temp `~/.kludge` with the four files →
   store rows equal the files, files moved to `imported/`, second start
   imports nothing.
3. **Defaults:** empty store → `Config` equals `DEFAULT_TOML`'s;
   `$KLUDGE_CONFIG_PATH` still overrides.
4. **Profiles:** `profile:work` overlay merges as before.
5. **Client settings:** `Welcome` carries `image_protocol`; the client
   builds its picker from it (unit test on the message + a codec
   round-trip).
6. **Reload:** a save from session A swaps `Services.config`; session B
   sees the new overlay background on its next frame and receives
   `ConfigChanged`.
7. **CLI:** `config export` / `import` round-trip a doc; `init` seeds
   rows and writes no file.
8. **Grid:** editing `editor.tab_width` writes `4` typed as integer;
   `a` under `[editor]` adds `foo = "bar"`; `d` removes it; comments in
   the document survive a grid edit (byte compare outside the changed
   line).
9. **Raw mode:** an invalid document (`tab_width = "x"`) is rejected
   with the line number and the row is unchanged.
10. **Env store:** seed has the five profiles; HTTP migration merges
    same-named envs; `.env` import parses quotes/`export`/comments and
    flags secrets by name; export reproduces the vars.
11. **Substitution:** HTTP `{{DB_URL}}` resolves from the active
    profile; switching profile in session A doesn't change session B.
12. **Masking:** a secret renders as `********`; `v` reveals; `y` copies
    the real value; the render guard sees no secret text on screen.
14. **Blocks:** pasting three `.env` lines into the grid adds three vars
    (one replacing an existing key, reported); `V` over two vars then `y`
    puts two `KEY=value` lines on the clipboard; raw mode `:w` with a bad
    line (`NOEQUALS`) reports line 3 and saves nothing; a masked secret in
    raw mode is written back unchanged unless the user replaced it.
13. **Slim build:** `--no-default-features` compiles without the
    Settings tab; the store still works.

## Measurement

`--release`, isolated daemon: server start time with the store (target
within 20 ms of v3.7.3); a Settings-tab save-to-reload round trip under
100 ms; opening the tab on `config.toml` (~300 lines) under 20 ms.

## Builder brief

Three sequential builder runs, one per phase, each briefed from its
Design section above with the tests it owns (phase 1: 1–7, 13; phase
2: 8–9; phase 3: 10–12, 14). Each run: read `CLAUDE.md`,
`crates/kludge-storage/CLAUDE.md`, `crates/kludge-config/CLAUDE.md`,
`crates/kludge-tab-api/CLAUDE.md`, the phase's crates' `CLAUDE.md`, and
this plan; do not commit; tree rules (single writer, no tree-reverting
git commands, no `cargo fmt` without a path); no live binary; isolated
daemons only. Docs per phase: the affected crate `CLAUDE.md` files,
root `CLAUDE.md` (the "Client / server" and config sections), README,
`INSTALL.md`, `docs/guides/config.md` (+ a new `docs/guides/settings.md`
in phase 2 and `env.md` in phase 3), `CHANGELOG.md` `[Unreleased]`.
Report: files, the store/grid/env design as built, per-test results,
measurements, deviations, unverified.
