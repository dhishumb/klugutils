# kludge-tab-api — the Tab contract

Tiny stable crate every tab depends on. Defines `Tab`, the trait
the app shell calls into, plus the cross-tab message + context
types. Pulled out of `kludge-core` during the Phase 1.3 revamp so
tab crates don't have to learn the whole app shell to compile.

## Types

- **`Tab`** — render / event / role / chat-context surface. Default
  impls keep additions backwards-compatible (e.g. `actions()` /
  `as_any_mut()` were added without breaking existing tabs).
- **`TabAction`** — outgoing requests a tab can post for the shell
  to perform between events (e.g. `OpenInEditorTab`, `SuspendAndRun`,
  `FzfSelect`, `RunChatCommand`, `IndexProject`). The shell drains
  one per tick via `take_pending_action`.
- **`TabRole`** — stable identity for the role-y tabs (`Editor` /
  `Explorer` / `Git`). The shell builds `HashMap<TabRole, usize>`
  once at registration so role-keyed routes (e.g.
  `OpenInEditorTab`) survive addon-tab feature flips and tab
  reordering.
- **`ChatContext` + `Attachment`** — snapshot the focused tab hands
  to the chat agent so prompts can reference what's on screen. No
  I/O during the call.
- **`HelpSection`** — `(title, Vec<(key, desc)>)` rows surfaced in
  the `?` overlay and stitched into the chat agent's help system
  prompt.
- **`whichkey`** — the which-key sheet's *content* layer:
  `WhichKeySheet` / `WhichKeyEntry`, `which_key_rows` (one level of a
  tab's chord tree), `wk_transition` (`Clear` / `Arm` / `Pin` /
  `Keep`), and `which_key_layout` (column packing). All pure. A tab
  with chords declares a `&[(chord, desc)]` tree plus group names and
  reports its pending level from `Tab::which_key`; the shell owns the
  clock and the drawing. Prose help strings are not parsed for this —
  the tree is the exact source of truth.
- **`Tab::which_key_pin(on)`** — the other half of the same hook, for
  the explicit `keys` action (palette word / `which_key.pin`). The
  shell arms *its own* `<leader>` when nothing is pending — but on a
  tab where `captures_input()` is true the shell's leader block never
  runs, so that flag could never resolve: it would show the shell's
  `c`/`s` rows instead of the tab's tree, the sheet would stick, and
  the stale flag would replay a leader into the next tab. So for an
  input-capturing tab the shell calls `which_key_pin(true)` instead and
  the tab arms its own prefix, returning `false` if it can't right now
  (mid-`:` command, a picker open, not in normal mode) — in which case
  no sheet opens. `which_key_pin(false)` cancels, and is what closing a
  pinned sheet calls. Default is `false` / no-op, which is correct for
  every tab that doesn't capture input.
- **`SearchMode` + `Tab::search_root` / `Tab::open_path_at`** — the
  workspace search modal's hooks. `search_root()` says which directory
  "the workspace" is while the tab is in front (default `None` → the
  shell uses the repo root of the session cwd). `TabAction::OpenSearch
  { mode, query }` opens the modal from an input-capturing tab;
  `TabAction::OpenAt { path, line, col }` (1-based) is routed to the
  `Editor`-role tab's `open_path_at`, whose default ignores the position
  and calls `open_path`.
- **`Tab::follow_root(&Path)`** — called by the shell when it brings a
  `TabRole::Git` tab forward, with the previous tab's `search_root()`
  (skipped when that is `None`). Every switch path goes through one
  helper, `App::activate`, so digits, `<leader> N`, `Tab` / `S-Tab`,
  the palette and `TabAction::SwitchTab` / `CycleTab` all follow.
  Default is a no-op; keep implementations to cheap stats — it runs on
  the key path.
- **`Tab::config_changed(&Arc<Config>)`** — the shared config was
  reloaded (`!reload`, a CLI import, a Settings-tab save). Called on
  every session, from `App::sync_config`, when the hub's generation
  moved. Re-read what can change live and say so in the tab's own
  status line (the editor: leader, line numbers, fold gutter,
  decorations; Git: rescans `[git] repos`); the default is a no-op.
  This is why `kludge-tab-api` depends on `kludge-config` (serde +
  toml, in-repo). `TabAction::ConfigChanged` is the other direction:
  a tab that saved a config document asks the shell to reload.
- **`Tab::env_changed(&str)`** — this session's active environment
  profile is now `name`: called on every tab of the session by
  `App::new_session` (the `[env] active` start) and `App::set_env`
  (after a `TabAction::SetEnv`). Default no-op; the HTTP tab re-reads
  its profiles (off the render path), the Settings tab marks the active
  one. `TabAction::SetEnv(name)` is the other direction: the HTTP
  picker and the Settings tab's `s` ask the shell to switch. Per
  session by design — another session's tabs never hear it.
- **`Tab::shed_caches()`** — drop render-only caches that rebuild on
  the next draw. The shell calls it once a session has been detached for
  `[editor] detached_shed_minutes` (`App::tick_attach`). Default no-op;
  the Editor (every buffer's `Buffer::shed_caches`) and Files (preview,
  reloaded on the next render) implement it. Never drop state the user
  would notice — text, cursors, open files, closed folds.
- **`overlay`** — opaque popup backgrounds. `overlay::clear(frame,
  area)` renders `Clear` and then fills `area` with the `[ui]
  overlay_background` colour (when set), so a popup stays readable in a
  transparent terminal. Every popup / overlay clears through it; a bare
  `render_widget(Clear, ..)` anywhere under `crates/*/src` fails the
  `no_bare_clear_renders_outside_overlay_rs` scan. The colour is a
  process-wide `RwLock` (config is shared by every session), set by
  `set_background` from `Services::new` and `!reload`; unset (tests,
  `"none"`) means plain `Clear`. `clear_buf` is the pure form.
- **`SessionCtx`** — the directory and shell a session was launched
  from. Cheap to clone (`Arc` inside), immutable by design.

## Never read the process cwd

`std::env::current_dir()` and `$SHELL` are *process*-global. Under the
daemon one server serves many clients, each launched from a different
terminal in a different directory, so the process values belong to
whichever shell happened to start the daemon — not to any user.

Take a `SessionCtx` at construction and read `ctx.cwd()` / `ctx.shell()`
instead. `SessionCtx::from_process_env()` seeds one for standalone mode
and tests, which is why the change was behaviour-preserving.

## Design rules

- **No tab-to-tab deps.** Cross-tab communication routes through
  `TabAction`. Tab crates never import each other.
- **Add traits methods with defaults.** Anything new lands as a
  default impl so existing addons don't break (see `as_any_mut`,
  added in v2.0 to enable typed downcast from `Box<dyn Tab>` for
  session restore).
- **Cheap snapshots.** `chat_context()` and `hints()` are called
  every render tick — no I/O, no allocation churn.

## When to edit this crate

- Adding a new cross-tab message → new `TabAction` variant, then
  match it in `crates/kludge-core/src/app.rs::App::run`.
- Adding a new tab role → new `TabRole` enum variant, then hook
  registration in `App::new` and update consumers.
- Adding a global hook every tab might opt into → trait method with
  a sane default impl.
