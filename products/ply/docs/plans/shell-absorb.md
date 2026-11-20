# Shell absorb: move what ply can do better out of `.zshrc`

## Goal

Make the user's interactive zsh lighter by having ply provide the
plugin features it is better placed to do: fixing the last command,
jumping to a directory, searching command history across every pane.
Startup time is a separate fix, and most of it isn't ply's to make. A
new shell takes ~1.2 s today and **92 % of that is nvm** (`zprof`:
`nvm_auto` 1.10 s). Nothing ply absorbs touches the line editor, the
PTY path or startup, so what works today keeps working.

## Design

### What stays in zsh, and why

| Plugin | Verdict | Reason |
|---|---|---|
| zsh-autosuggestions, zsh-syntax-highlighting | **stay** | They live inside zle (the line editor). A terminal can only do them by owning the input line, which is exactly what makes Warp-style terminals fragile with vim, ssh, REPLs. That's the thing not to sacrifice. |
| powerlevel10k | **stay** | The prompt, plus instant prompt, which hides startup cost. ply already marks prompts via OSC 133. |
| oh-my-zsh `git`, `pip`, `python`, `colorize`, `colored-man-pages` | **stay** | Aliases and env; ~25 ms total. Nothing for ply to add. |
| fzf `Ctrl-T` (files) | **already in ply** | ⌘e / ⌘g f. |
| thefuck (`eval $(thefuck --alias)` ×2, ~180 ms) | **replace** | ply knows the last command, its exit status and its output (OSC 133 + its own grid), and already has an AI pane that can type into the origin pane (`/paste`, `/run`). |
| zoxide interactive / fzf `Alt-C` / broot `br` / yazi `y` as "cd somewhere" | **replace** | ply sees every pane's cwd (OSC 7) and every command's cwd (133). A frecency picker across all sessions beats one shell's view. |
| fzf `Ctrl-R` | **replace (optional)** | A history picker across every pane and session, with cwd and exit status, stored in the encrypted state rather than a plaintext `~/.zhistory`. |
| zoxide typed `z foo` | **stay** (10 ms) | Muscle memory at the prompt is a shell thing; ply can't intercept typed words without owning the line. |
| nvm | **user-side fix** | Lazy-load it (below). This is the 1.1 s. |

### Decisions

1. **Phase A: "fix last command" (⌘g x), GUI only.** A new action
   gathers the focused pane's last command line, its exit status and
   its last output (the same `last_output` range "copy output" uses,
   capped at 200 lines). It opens the AI pane below (`ai down`) seeded
   via `PLY_AI_SEED` with a fixed prompt: "this command failed; reply
   with the corrected command in one code block". `/paste` and `/run`
   already put the answer into the origin pane. *Why:* no daemon, no
   protocol, no new storage. It reuses three things that already work.
   It refuses when the pane has no prompt marks or the last command
   succeeded ("nothing to fix").

2. **The shell reports the command line it ran.** `ply.zsh`'s preexec
   emits `OSC 133;C;cmdline_url=<percent-encoded $1>` (kitty's
   convention) instead of a bare `133;C`. `ply-term` stores it as the
   pane's `last_command`. *Why:* reading the command back off the grid
   breaks on multi-line commands and right prompts. The shell already
   has the exact string. A terminal that doesn't know the parameter
   ignores it, so it's backward compatible.

3. **Phase B: the daemon keeps a shell-history log.** On `133;D` the
   daemon (which already runs a `Term` per pane) appends
   `{ts, session, cwd, cmd, exit}` to an in-memory ring. The ring is
   flushed to a new `history` table in `state.db` by the existing 5 s
   `persist` tick, not per command. Directory frecency is derived from
   it (each command's cwd plus OSC 7 changes) at query time. Retention:
   50 000 rows, trimmed on flush. Commands starting with a space are
   never recorded (zsh's `hist_ignore_space` convention). *Why:* one
   mechanism feeds both pickers. It covers panes no window is looking
   at, and it lives in the encrypted DB. Flushing on the tick keeps it
   off the PTY hot path.

4. **New protocol messages, appended:** `ClientMsg::QueryHistory {
   kind: History|Dirs, query, limit }` → `ServerMsg::History(Vec<
   HistoryItem>)`. Appended at the end of both enums;
   `PROTOCOL_VERSION` bumps in the same commit. *Why:* the pickers run
   in the GUI, and the data lives in the daemon.

5. **Pickers reuse the finder UI.** ⌘g d: directories, ranked by
   frecency, typing filters. Enter types `cd -- '<dir>'` + Enter into
   the focused pane, **only if** it is at a prompt (`Term::at_prompt`);
   otherwise a toast. ⌘g r: history, newest first, with cwd and a red
   exit badge. Enter types the command without running it (Shift+Enter
   runs). *Why:* the finder is already fast and familiar. Typing only
   at a prompt is the same rule the AI pane uses, so a picker can never
   type into vim.

6. **Keys:** `⌘g x`, `⌘g d`, `⌘g r` in `[modes.go]` of `ply.toml`.
   None are taken in `go`. The zellij preset doesn't define `go`, so
   nothing merges in. Two keys, no third, per CLAUDE.md. *Why:* `go` is
   already "finding things".

7. **Opt-out:** `[shell] history = false` stops recording (and hides
   ⌘g r / ⌘g d). *Why:* it's a log of everything typed; it must be
   possible to turn off.

8. **User-side `.zshrc` changes, not part of ply's code, done only
   with the user's go-ahead and a backup:**
   - lazy-load nvm (define `nvm`/`node`/`npm`/`npx` stubs that source
     `nvm.sh` on first use): about −1.1 s per shell;
   - after Phase A ships: drop both `thefuck` evals (about −180 ms);
   - after Phase B ships, and only if the pickers are liked: drop
     `eval "$(fzf --zsh)"`, the `br` launcher and the `y()` function.
     Keep zoxide for typed `z`;
   - fix the dead `$PYRE` guard around the p10k node-segment tweaks
     (ply sets `$PLY` since the rename), and drop the duplicate
     `brew shellenv`.

## Files

Phase A:
- `crates/ply-daemon/shell/ply.zsh`: `133;C;cmdline_url=…` in preexec.
- `crates/ply-term/src/term.rs`: parse `cmdline_url`; `last_command()`.
- `crates/ply-gui/src/app.rs`: `Action::FixLast`, seed builder, the
  refusal toasts, the `help_overlay_sections` chip.
- `crates/ply-gui/src/keymap.rs`: action name `fix last`.
- `crates/ply-config/keymaps/ply.toml`: `[modes.go] "x"`.
- `crates/ply-ai/src/main.rs` / `repl.rs`: a fix-mode seed preamble if
  the plain seed isn't enough (check first).

Phase B:
- `crates/ply-protocol/src/lib.rs`: `QueryHistory`, `History`,
  `HistoryItem`; bump `PROTOCOL_VERSION`.
- `crates/ply-daemon/src/mux.rs`: history ring fed from each pane's
  `Term` on `133;D`; flushed in the `persist` tick.
- `crates/ply-daemon/src/storage.rs`: `history` table (`CREATE TABLE IF
  NOT EXISTS`), append + trim + query (frecency for dirs).
- `crates/ply-daemon/src/connection.rs`: handle `QueryHistory`.
- `crates/ply-gui/src/app.rs`, `crates/ply-finder/src/lib.rs`: the two
  pickers; type-at-prompt.
- `crates/ply-config/src/lib.rs`: `[shell] history`.
- `crates/ply-config/keymaps/ply.toml`: `"d"`, `"r"` in `[modes.go]`.

Both: `docs/USER_GUIDE.md`, `README.md` (any ⌘ claims),
`CHANGELOG.md`.

## Tests that must pass

Phase A:
1. `ply-term`: feeding `133;C;cmdline_url=git%20psuh%20origin` then
   `133;D;1` gives `last_command() == "git psuh origin"` and
   `last_exit_status() == Some(1)`. A bare `133;C` still works and
   leaves `last_command` unset. A malformed percent-escape doesn't
   panic.
2. `ply.zsh` (shell test, real zsh, no user rc: `ZDOTDIR=<tmp>`):
   running `echo 'a b'; false` in an interactive zsh under a pty emits
   the encoded cmdline. Prove it with a marker the typed line can't
   contain (`printf 'PLY%s' …` pattern from CLAUDE.md).
3. Seed builder unit test: failing command plus 500 output lines gives
   a seed with the command, the exit code and only the last 200 lines.
   A successful last command → "nothing to fix", no AI pane spawned.
4. Keymap: `⌘g x` resolves to `fix last` in the `ply` preset. The
   `zellij` preset is unchanged (`Keymap::preset("zellij")` snapshot).
   The help overlay lists it.

Phase B:
5. Daemon integration (scratch plyd, short tag): run three commands in
   a pane via `SendInput` (one failing, one starting with a space, one
   in another cwd). `QueryHistory{History}` returns two, newest first,
   with the right cwd and exit. The space-prefixed one is absent.
6. Persistence: after the flush tick, kill the daemon with SIGTERM and
   restart it. The history is still there. `QueryHistory{Dirs}` ranks
   the more-used dir first.
7. Retention: 50 010 appended → 50 000 kept, the oldest dropped.
8. `[shell] history = false`: nothing recorded, the query returns
   empty.
9. Type-at-prompt: the picker's Enter on a pane running `sleep 30`
   types nothing (the pane's input is unchanged) and shows a toast.
10. Each Phase B test fails when its feature is sabotaged once
    (CLAUDE.md).
11. The full workspace loop stays green.

## Measurement

- **Startup (user-side):** `for i in {1..10}; do /usr/bin/time -p zsh
  -i -c exit; done` and `zprof`. Baseline 2026-11-17: 1.15–1.27 s warm
  (first run 2.40 s cold). nvm ≈ 1.10 s, thefuck ≈ 0.18 s, everything
  else ≈ 0.10 s. Target after nvm lazy-load plus thefuck removal:
  ≤ 0.15 s. Hold constant: warm runs only (discard the first), the same
  machine load, no Spotlight indexing, `_ZO_DOCTOR=0`.
- **ply hot path unchanged:** `PLY_LATENCY=1` keystroke-to-frame
  p50/p95 before and after Phase B, 3 × 500 keystrokes, same window
  size and font, one idle pane. No regression beyond run-to-run noise.
- **History cost:** time spent in the flush (log it at debug) under a
  burst of 1 000 commands (`for i in {1..1000}; do true; done` typed
  as separate commands by a script). It must stay well under the 5 s
  tick: < 20 ms per flush.
- **Picker latency:** ⌘g r to first frame with 50 000 rows: < 50 ms.

## Builder brief

You are implementing "shell absorb" for plyterm
(`/Users/vgupta/source/rust/plyterm`) in two phases. Read `CLAUDE.md`
first and follow it exactly: the loop, one focused commit per change,
CHANGELOG entries, the keymap rules (two keys, `[modes.go]`, check the
zellij preset, update the hand-written ⌘ claims), the test rules
(short `/tmp/p{pid}xx` dirs, marker printing, sabotage once), and
never typing into or probing the user's live windows or plyd. Then
read `crates/ply-daemon/shell/ply.zsh`, the OSC 133 handling in
`crates/ply-term/src/term.rs` (search `133`, `at_prompt`,
`last_exit`), how "copy output" and `ai down` + `PLY_AI_SEED` work in
`crates/ply-gui/src/app.rs`, and `/paste` / `/run` in
`crates/ply-ai/src/repl.rs`.

**Phase A: fix last command (no daemon or protocol change).**
1. `ply.zsh` preexec: emit `133;C;cmdline_url=<percent-encoded
   command>`. Encode `%`, `;`, ESC, BEL, control chars and non-ASCII
   bytes. Keep it a pure-zsh function with no subprocess: it runs
   before every command.
2. `ply-term`: parse the optional `cmdline_url` on `133;C`, store it
   per pane, and expose `last_command()`. Tests 1–2.
3. `app.rs`: an action `fix last` that, for the focused pane, refuses
   with a toast when there are no prompt marks or the last exit status
   was 0. Otherwise it builds a seed: the command, the exit status, the
   last ≤ 200 lines of its output, and the instruction "reply with
   only the corrected command in one shell code block". It opens the AI
   pane below with that seed, the way the existing copy-mode → ⌘i
   seeding does. Test 3. Look at how `ply-ai` treats a seed. If it
   sends the seed as the first user turn, nothing in ply-ai needs to
   change.
4. Keymap `[modes.go] "x" = ["fix last", "normal"]`, help overlay
   chip, USER_GUIDE, README if it lists ⌘g letters. Test 4.
5. CHANGELOG, commit, release (minor), install with `PLY_SKIP_MACAPP=1
   ./scripts/install.sh --upgrade`. Stop and report: the user decides
   whether to drop thefuck from their `.zshrc`. **Do not edit
   `~/.zshrc` yourself.**

**Phase B: history and directory pickers.** Start only when the user
says go after Phase A.
1. Protocol: append `ClientMsg::QueryHistory { kind, query, limit }` and
   `ServerMsg::History(Vec<HistoryItem>)` at the **end** of their enums.
   `HistoryItem { ts, session, cwd, cmd, exit }`. Bump
   `PROTOCOL_VERSION` in the same commit with a doc-line like the
   existing ones.
2. Daemon: when a pane's `Term` sees `133;D` with a known
   `last_command` (not starting with a space), push an item onto a
   `Mux`-level ring (bounded at 4 096). Respect the lock order: the item
   is produced where the pane's output is processed, so hand it over
   without taking the `Mux` lock while holding a `Session` lock (a
   channel or a separate small mutex). The existing `persist` tick (not
   `persist_with_replay`) drains the ring into `storage.rs`'s new
   `history` table and trims it to 50 000 rows. `QueryHistory{History}`
   returns a substring filter, newest first. `QueryHistory{Dirs}` ranks
   by frecency, `count × recency weight` (zoxide's buckets: < 1 h ×4,
   < 1 d ×2, < 1 w ×0.5, else ×0.25), and drops dirs that no longer
   exist. `[shell] history = false` disables recording and the query.
   Tests 5–8, each sabotaged once.
3. GUI: ⌘g d and ⌘g r pickers on the finder UI. Enter types into the
   focused pane only if `at_prompt()`, otherwise a toast. ⌘g d types
   `cd -- '<dir>'` and Enter. ⌘g r types the command without Enter;
   Shift+Enter runs it. Test 9.
4. Docs, CHANGELOG, release, install. Report the Measurement numbers:
   `PLY_LATENCY` before/after, flush time, picker latency.

Hard limits: no change to how bytes flow from a PTY to a window; no
work per keystroke or per output chunk beyond what `Term` already does;
nothing on `persist_with_replay`; no edits to the user's dotfiles.
