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
