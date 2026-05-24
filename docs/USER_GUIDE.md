# pyre user guide

This is the day-to-day reference — task recipes, not a tour. If
you're brand new, read the README first.

## Contents

- [Starting and quitting](#starting-and-quitting)
- [Working with splits](#working-with-splits)
- [Working with sessions](#working-with-sessions)
- [Finding files and text](#finding-files-and-text)
- [Selecting and yanking](#selecting-and-yanking)
- [The command palette](#the-command-palette)
- [The AI sidecar](#the-ai-sidecar)
- [Configuration recipes](#configuration-recipes)
- [Diagnostics](#diagnostics)
- [Uninstalling](#uninstalling)

## Starting and quitting

```sh
pyre                       # re-attach to the last session you used
pyre attach <name>         # attach (or create) a named session
pyre ls                    # list sessions on the daemon
pyre rename <old> <new>    # rename a session
pyre delete <name>         # destroy a session (kills shells)
PYRE_SESSION=foo pyre      # one-shot override of which session to land in
```

- `⌘q` quits the current window. The daemon keeps every session running.
- Close the window with the OS chrome — same effect; sessions persist.
- `⌘⇧X` then `y` wipes **every** session on the daemon (destructive;
  confirmation required).

## Working with splits

| Goal                                  | Chord                |
| ------------------------------------- | -------------------- |
| Split right (side-by-side)            | `⌘d`                 |
| Split down (stacked)                  | `⌘⇧d`                |
| Close focused pane                    | `⌘w`                 |
| Move focus                            | `⌘h ⌘j ⌘k ⌘l`        |
| Resize the divider                    | `⌘⇧← → ↑ ↓`          |
| Rename a pane                         | `⌘r`                 |

The resize chord targets the **nearest matching split**:
left/right arrows for side-by-side splits (`|`), up/down for stacked
splits (`—`).

Splits themselves don't have names — only panes do. Rename a pane
either inline (`⌘r` in terminal mode) or from the session popup
(`⌘o` → Tab to expand → highlight the pane → `⌘r`).

## Working with sessions

`⌘o` opens the session manager.

- **↑ ↓** moves through sessions; **Tab** expands a session to show
  its panes; **↑ ↓** also moves into those panes once expanded.
- **Enter** on a session attaches to it; on a pane row jumps focus
  to that pane.
- **`⌘r`** renames the highlighted row (session or pane).
- **Type a name not in the list** + Enter creates a new session.

CLI mirrors the popup — `pyre ls`, `pyre rename`, `pyre delete`.

The full nuke option is `⌘⇧X` → `y`.

## Finding files and text

- **`⌘p`** — file picker. Uses `fd` if installed, otherwise the
  built-in walker. Nucleo ranks fuzzy matches.
- **`⌘f`** — ripgrep over cwd. Type `pat` for raw matches; add
  ` filter` after a space to refine fuzzy-style, e.g.
  `rg pat ▏ filter`.
- **`⌘⇧p`** — the command palette (see below).

The picker header always shows `in <cwd>` so you know what's being
searched.

## Selecting and yanking

`⌘⇧K` enters vim-style copy mode. The hint bar lists everything;
the high-value chords:

- **`hjkl`** / arrows move; **`0`/`$`** line ends; **`g`/`G`** top/bottom.
- **`v`** linear visual; **`Ctrl+v`** block visual (block-mode skips
  trailing blanks, so you see exactly what `y` will yank).
- **`y`** copies the selection to the system clipboard.
- **`d`** stages the word at cursor as a file path for the
  delta-based two-file diff. Press `d` on a second path to run
  `delta $f1 $f2` directly. `c` cancels staging.
- **`t`** runs `gtrash put` on the file at the cursor (requires
  `brew install gtrash`).
- **`Esc`** exits copy mode without yanking.

Mouse drag also selects; **Shift**+scroll-wheel browses scrollback.

## The command palette

`⌘⇧p` opens it. Currently understood commands:

```
sp · split            new horizontal split (stacked)
vsp · vsplit          new vertical split (side-by-side)
close                 close focused pane
focus h | j | k | l   move focus
rename <name>         rename focused pane
new <name>            spawn a new session
```

Esc cancels without running anything.

## The AI sidecar

**`⌘i`** toggles a pyre-ai pane to the right; **`⌘⇧i`** toggles
one below. A second press closes the existing sidecar (it picks the
focused AI pane first, then falls back to the most-recent).

If you have text selected in copy mode when you press `⌘i`, that
selection is sent into the new sidecar as context. The REPL prints
it visibly under a `selection captured` heading and waits for your
first prompt — your question is then combined with the selection
automatically.

### Slash commands inside the pane

| Command          | Effect                                                                  |
| ---------------- | ----------------------------------------------------------------------- |
| `/models [name]` | List installed Ollama models. With a name, switch right away.           |
| `/reset`         | Clear history (in-memory **and** the per-session log file).             |
| `/q` / `/quit`   | Close the pane.                                                         |
| `/help`          | Reminder list.                                                          |

Colon prefixes (`:models`, `:q`, `:reset`) also work.

### Picking a provider

Default is Ollama, no API key needed. Configure others in
`~/.pyre/config.toml`:

```toml
[ai]
default = "ollama"

[ai.providers.ollama]
kind = "ollama"
# url   = "http://localhost:11434"
# model = "llama3.2"   # omit → auto-detect from `ollama list`

[ai.providers.claude]
kind        = "anthropic"
api_key_env = "ANTHROPIC_API_KEY"
model       = "claude-sonnet-4-6"

[ai.providers.gpt]
kind        = "openai"
api_key_env = "OPENAI_API_KEY"
model       = "gpt-4o"
```

Switch on the fly with `pyre-ai --provider claude` or by editing
`default`. Custom OpenAI-compatible endpoints (vLLM, DeepSeek,
local servers, corp gen-AI gateways) — same `kind = "openai"` block
with a different `url`.

### Profiles — home vs work vs whatever

Profiles let one config serve multiple environments by swapping
which provider is the default. Typical use case: Ollama at home,
Copilot or a corporate gateway at work.

```toml
[ai]
default_profile = "home"           # active profile when no --profile flag

[ai.profiles.home]
default = "claude"

[ai.profiles.work]
default = "copilot"

# providers as above ↑
```

Active profile picked by (in order):
1. `pyre-ai --profile work`
2. `PYRE_AI_PROFILE=work` env var
3. `[ai].default_profile`

Within a profile, the *provider* is still pickable per-launch via
`--provider`. So `--profile work --provider gateway` is a perfectly
valid one-off override. Inside the REPL, `/models` continues to
switch the model within the active provider.

### GitHub Copilot

`kind = "copilot"` is a thin wrapper over the Copilot Chat API.
Requires:
- `gh` CLI on `$PATH` and logged in (`gh auth status` shows your account)
- An active Copilot license on that GitHub account

```toml
[ai.providers.copilot]
kind  = "copilot"
model = "gpt-4o-mini"          # free on every Copilot subscription
# Optional knobs — only touch these if your corp policy gates by them:
# gh_bin            = "gh"
# editor_version    = "pyre/0.1.3"   # default; spoof to "vscode/1.x" if needed
# integration_id    = "vscode-chat"
# token_exchange_url = "https://api.github.com/copilot_internal/v2/token"
```

pyre-ai runs `gh auth token` once per session, exchanges the result
for a short-lived Copilot session token, caches it in-memory, and
refreshes 60 s before expiry. No clear-text tokens hit disk.

Free Copilot models worth trying: `gpt-4o-mini`, `gpt-4o`,
`claude-3.5-sonnet`, `o1-mini`, `gemini-2.0-flash`. The exact set
depends on your subscription tier.

### Chat history

Stored at `~/.pyre/ai_history/<session>.jsonl`. One `Message` per
line; the file grows append-only. `/reset` truncates it.

Session names with `/`, spaces, or `..` get sanitised to underscores
so the file path can't escape `ai_history/`.

Running `pyre-ai` directly from a shell (no `PYRE_AI_SESSION`
env) keeps everything in-memory — no surprise files.

### Standalone use

```sh
pyre-ai --once "explain $(cat err.log)"
pyre-ai --model llama3.1:8b
pyre-ai --list-models
pyre-ai --help
```

## Configuration recipes

### Make the window opaque

```toml
[theme]
bg_opacity = 1.0
```

### Switch to a pre-set palette

```toml
[theme]
preset = "one_dark"   # or "dracula"
```

### Bigger font

```toml
[font]
size        = 16.0
line_height = 20.0
```

### Pin pyre to a different binary directory

```sh
PREFIX=/usr/local ./scripts/install.sh
```

### Run with debug logging

```sh
RUST_LOG=info pyre 2> pyre.log
RUST_LOG=pyre_ai=debug,pyre_gui=info pyre 2> pyre.log
```

## Diagnostics

```sh
pyre --version
pyre ls                     # what sessions does the daemon know about?
pgrep -laf pyre             # is pyred running? from which binary?
gh release view v$(pyre --version | awk '{print $2}') --json assets
```

If image previews refuse to render in a third-party tool, the
quickest disambiguation is the probe script (also shipped in `dist/`
release tarballs):

```sh
python3 /tmp/pyre_kitty_probe.py
```

It sends the same cap-detect cascade `ratatui-image` does and prints
which of (Kitty OK / DA1 sixel / DSR sentinel) made the round trip.

For AI sidecar problems, peek at the per-session history file —
malformed lines are logged but never crash the REPL.

## Uninstalling

```sh
rm ~/.local/bin/{pyre,pyred,pyre-ai}
rm -rf ~/.pyre/               # nuclear: also drops every session + AI history
```

`pyred` will exit on the next attach attempt if the binary is gone.
