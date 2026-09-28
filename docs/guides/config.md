# Config file (`~/.kludge/config.toml`)

Loaded on startup; reload at runtime with **`!reload`** in chat.

Override the path with the `KLUDGE_CONFIG_PATH` env var.

For a guided first-time setup, run `kludge init` — it walks
profile name → embedding backend → optional bundled-model
download and writes a sensible default config without you having
to hand-edit. See [`init`](#init) below.

## Top-level structure

```toml
[chat]    # chat-pane behavior
[router]  # how prompts get routed to agents
[router.embeddings]   # only used when router.mode = "embeddings"
[[agents]]            # one block per agent
[routes]  # rule-router patterns → agent name lists
[editor]  # editor tab, plus the detached-session cache shed
[lsp]     # language-server lifecycle
[ui]      # overlay background
```

## `[chat]`

| Key                  | Type   | Default        | Effect                                                  |
| -------------------- | ------ | -------------- | ------------------------------------------------------- |
| `default_routing`    | string | `"auto"`       | `"auto"` · `"broadcast"` · `"<agent name>"`             |
| `attach_active_tab`  | bool   | `true`         | Attach the active tab's `ChatContext` to each prompt    |
| `max_tokens`         | int    | `4096`         | Suggested ceiling for agent replies (advisory)          |
| `plan_temperature`   | float  | `0.2`          | Suggested temperature when extracting plans (advisory)  |
| `broadcast_strategy` | string | `"first-good"` | `"first-good"` · `"vote"` · `"none"`                    |
| `broadcast_threshold`| float  | `0.5`          | Minimum plan confidence for first-good                  |

`max_tokens` and `plan_temperature` are forwarded to the agent shim
when the protocol supports them; they're intentionally generic.

## `[router]`

| Key       | Type   | Default   | Effect                                                |
| --------- | ------ | --------- | ----------------------------------------------------- |
| `mode`    | string | `"rules"` | `"rules"` · `"embeddings"` (LLM-based mode TBD)       |
| `fallback`| string | `"echo"`  | Agent to fall back to on timeout / no-match           |

## `[router.embeddings]`

Used only when `router.mode = "embeddings"`.

| Key          | Type   | Default                    | Effect                                            |
| ------------ | ------ | -------------------------- | ------------------------------------------------- |
| `endpoint`   | string | `"http://localhost:11434"` | Ollama HTTP endpoint                              |
| `model`      | string | `"nomic-embed-text"`       | Embedding model (must be pulled in Ollama)        |
| `timeout_ms` | int    | `1500`                     | Per-call timeout; on miss the router falls back   |
| `top_k`      | int    | `1`                        | Number of agents to pick                          |
| `idle_unload_minutes` | int | `5`                | `bundled` only: drop the in-process model after this many minutes without an embed call; `0` keeps it resident |
| `threads`    | int    | `4`                        | `bundled` only: ONNX Runtime intra-op threads; `0` = one per core |

The `bundled` model is never loaded at startup. The first call that
needs it — a semantic search, `!search`, `!index`, `!agent`,
embeddings routing — loads it on a worker thread (the chat shows
`embeddings: loading model...` meanwhile; no terminal freezes), and an
idle check every 30 s unloads it again. The `?` help modal's semantic
pass only runs while the model is already resident; it never loads it.

Run `ollama serve` separately and `ollama pull nomic-embed-text` (or
your preferred model). On any HTTP error or timeout the router falls
back to `rules` and tags the explanation `embeddings unavailable → ...`.

## `[[agents]]`

Each `[[agents]]` block declares one agent. Order matters only as a
fallback when the router can't decide.

| Key             | Type     | Default    | Effect                                                       |
| --------------- | -------- | ---------- | ------------------------------------------------------------ |
| `name`          | string   | (required) | Unique identifier; what `!route` and rules reference         |
| `kind`          | string   | `"echo"`   | `"echo"` (in-process) or `"acp"` (spawn child, JSON-RPC)     |
| `command`       | array    | `[]`       | Argv for `kind = "acp"`. First entry is the binary           |
| `roles`         | array    | `[]`       | Free-form tags used by the rule + role tiebreakers           |
| `weight`        | float    | `1.0`      | Multiplied into embedding similarity scores                  |
| `description`   | string   | `""`       | Free-form blurb embedded by the embeddings router            |
| `system_prompt` | string?  | (none)     | Prepended to every outgoing prompt                           |
| `timeout_ms`    | int      | `0`        | Per-turn timeout in ms; 0 disables. On expiry: cancel + try `router.fallback` once |
| `env`           | table    | `{}`       | Extra env vars passed to the spawned child                   |
| `shim`          | string?  | (none)     | Reserved for per-agent ACP shims                             |

### Built-in `echo`

Useful for testing the chat plumbing without a real backend.

```toml
[[agents]]
name   = "echo"
kind   = "echo"
roles  = ["debug", "fallback"]
weight = 0.1
```

Removing the echo block is fine; just make sure `[router] fallback`
points at something that exists.

### ACP example

```toml
[[agents]]
name        = "claude"
kind        = "acp"
command     = ["claude-code-acp"]
roles       = ["plan", "review", "long-context"]
description = "long-context plan/review specialist"
weight      = 1.0
timeout_ms  = 30000
system_prompt = "Wrap structured plans in <plan>...</plan> JSON."
```

The `command` binary must speak ACP (JSON-RPC 2.0 over stdio with
LSP-style `Content-Length` framing) and accept `initialize` /
`session/new` / `session/prompt` / `session/cancel`.

## `[routes]`

Used by `router.mode = "rules"`. Each entry is `<rule key> = [agent
names...]`. Rule keys are comma-separated `<kind>:<value>` conditions —
**all** must match for the rule to fire. The first matching rule (in
TOML map order) wins, agents that don't exist in `[[agents]]` are
skipped.

| Condition kind       | Matches if…                                                |
| -------------------- | ---------------------------------------------------------- |
| `tab:<name>`         | active tab's `ChatContext.kind` == name (`files`, `http`, …) |
| `ext:<ext>`          | any attachment's file extension equals `ext`               |
| `contains:<word>`    | prompt (lowercased) contains the word                      |
| `role:<name>`        | reserved tag-only condition (always matches today)         |

```toml
[routes]
"tab:files,ext:rs"   = ["aider", "claude"]
"tab:http"           = ["claude"]
"contains:explain"   = ["claude"]
"contains:fix"       = ["aider", "ollama-local"]
```

If no rule matches, the router falls back to a role heuristic
(`fix`/`bug` → `edit` agents, `explain`/`review` → `review/plan`, …),
then to `[router] fallback`, then the first agent in the list.

## `[coder]`

Coding-agent layer settings (RAG indexing, planner / coder / reviewer
roles, test runner, iteration limits). All wired today. See
[`docs/CODER.md`](../CODER.md) for the design and the
[coder guide](coder.md) for usage.

| Key            | Type   | Default | Effect                                                |
| -------------- | ------ | ------- | ----------------------------------------------------- |
| `enabled`      | bool   | `true`  | Master gate for `!agent` / `!index` / `!search`       |
| `auto_index`   | bool   | `true`  | `!agent` kicks off `!index` if no index exists yet    |
| `top_k`        | int    | `8`     | Retrieval count for the decomposer                    |
| `step_top_k`   | int    | `4`     | Focused retrieval per step                            |

### `[coder.roles]`

Each role falls back to the chat default routing if unset.

| Key        | Type    | Effect                                       |
| ---------- | ------- | -------------------------------------------- |
| `planner`  | string? | Agent that decomposes utterances             |
| `coder`    | string? | Agent that writes code                       |
| `reviewer` | string? | Agent that reviews diffs (advisory)          |

### `[coder.index]`

| Key                 | Type     | Default                                                             | Effect |
| ------------------- | -------- | ------------------------------------------------------------------- | ------ |
| `chunk_lines`       | int      | `80`                                                                | Window size |
| `chunk_overlap`     | int      | `16`                                                                | Overlap between adjacent windows |
| `respect_gitignore` | bool     | `true`                                                              | Honor `.gitignore` during the walk |
| `max_file_bytes`    | int      | `1000000`                                                           | Skip files larger than this |
| `exclude`           | array    | `["target/", "node_modules/", ".git/", "dist/", "build/", ".kludge/"]` | Path prefixes to skip |

The embedding model is read from `[router.embeddings]` (default
`nomic-embed-text`); see [indexing.md](indexing.md).

### `[coder.test]`

Auto-detected from project markers when `command` is empty:
`Cargo.toml` → `["cargo","check"]`,
`package.json` → `["npm","test"]`,
`pyproject.toml` → `["pytest"]`,
`go.mod` → `["go","test","./..."]`.

| Key           | Type    | Default | Effect                                          |
| ------------- | ------- | ------- | ----------------------------------------------- |
| `command`     | array   | `[]`    | Override the auto-detected command              |
| `timeout_ms`  | int     | `120000`| Hard cutoff for the test run                    |

### `[coder.iteration]`

| Key                    | Type    | Default | Effect                                              |
| ---------------------- | ------- | ------- | --------------------------------------------------- |
| `max_steps_total`      | int     | `12`    | Cap on decomposed steps                             |
| `max_retries_per_step` | int     | `3`     | Retries on test-failure feedback                    |
| `fail_open`            | bool    | `true`  | Continue past a step that exhausts retries (logged) |

## `[editor]`

| Key                   | Type     | Default      | Effect                                                             |
| --------------------- | -------- | ------------ | ------------------------------------------------------------------ |
| `leader`              | string   | `"space"`    | Pane-navigation leader key                                          |
| `line_numbers`        | string   | `"absolute"` | `"absolute"` / `"relative"` / `"off"`                               |
| `render_whitespace`   | string   | `"boundary"` | `none` / `boundary` / `trailing` / `selection` / `all`              |
| `indent_guides`       | bool     | `true`       | `│` guides in leading whitespace                                    |
| `unicode_whitespace_glyphs` | bool | `false`  | `·` / `→` for whitespace instead of ASCII `.` / `>` — off because they are ambiguous-width and shift borders in some terminals |
| `indent_width`        | string   | `"auto"`     | `"auto"` (first indented line decides) or a column count            |
| `cursor_line`         | bool     | `true`       | Band the cursor's row in the focused pane                           |
| `trailing_whitespace` | bool     | `true`       | Dark-red tint on trailing runs                                      |
| `bracket_pairs`       | bool     | `true`       | Colour `()[]{}` by depth; the cursor's pair is bold + underlined    |
| `rulers`              | int list | `[]`         | Ruler columns to tint; `[]` disables                                |
| `tab_width`           | int      | `2`          | Cells a tab occupies (matches edtui's own default; VS Code users may prefer 4) |
| `wrap`                | bool     | `true`       | Wrap long lines instead of scrolling horizontally                   |
| `fold_gutter`         | bool     | `true`       | `+` closed / `-` open fold markers left of the line numbers (folding keys work either way) |
| `detached_shed_minutes` | int    | `5`          | Minutes a session may sit with no terminal attached before its tabs drop their render caches (syntax spans, bracket tables, the Files preview, the search modal); they rebuild on the first frame after `kludge --attach`. `0` = never |

The background tints (cursor line `Indexed(236)`, trailing whitespace
`Indexed(52)`, rulers `Indexed(235)`) are **picked for a dark
terminal**. On a light theme, set the ones you don't want to `false`;
a `[editor.colors]` table is a follow-up, not shipped here.

`render_whitespace` and `indent_width` warn at load time when the value
isn't recognised and fall back to `boundary` / `auto`. Every key has a
runtime `:set` equivalent — see the [Editor tab
guide](../../crates/kludge-tab-editor/CLAUDE.md).

## `[lsp]`

| Key                     | Type | Default | Effect |
| ----------------------- | ---- | ------- | ------ |
| `idle_shutdown_minutes` | int  | `10`    | Stop a language server (one per language and project root) once no session has had a file of it open for this long; opening a file starts it again, and its diagnostics come back as usual. `0` keeps servers for the life of the kludge server |

A server with any file open is never stopped. The check runs every 30
seconds, so a server stops up to half a minute after the interval.

## `[ui]`

| Key                  | Type   | Default     | Effect |
| -------------------- | ------ | ----------- | ------ |
| `overlay_background` | string | `"#141620"` | Background painted under every popup / overlay (help, palette, which-key sheet, search, pickers, completion / hover popups, Git modals and review view, HTTP / Notes popups). `"#rrggbb"`, or `"none"` to keep overlays on the terminal's default background |

kludge paints no background anywhere else, so tabs keep the terminal's
own palette. An overlay cleared to the *default* background is
see-through in a transparent terminal and whatever is behind the window
bleeds into its text; the opaque fill keeps it readable. An
unparseable value behaves like `"none"`. `!reload` applies a change.

## Rules files (`rules.toml`)

Separate files, loaded together with project winning. See the
[rules guide](rules.md) for the full schema.

| Path                                   | Purpose                                |
| -------------------------------------- | -------------------------------------- |
| `~/.kludge/rules.toml`                 | User defaults across every project     |
| `<repo>/.kludge/rules.toml`            | Per-project rules (checked in)         |

## Env var overrides

| Variable               | Effect                                                |
| ---------------------- | ----------------------------------------------------- |
| `KLUDGE_CONFIG_PATH`   | Path to use instead of `~/.kludge/config.toml`        |
| `KLUDGE_LANCE_PATH`    | Path to the LanceDB store instead of `~/.kludge/lance`|
| `EDITOR` / `VISUAL`    | Used by Files tab `e` / `:open` to launch your editor |
| `SHELL`                | Used by `!` (suspend) and the inline pty terminal     |

## init

```sh
kludge init           # interactive; refuses if config already exists
kludge init --force   # overwrite (old file moved to <path>.bak first)
```

The wizard prompts (defaults in `[brackets]`):

1. Profile name — blank for none; non-empty writes
   `~/.kludge/profiles/<name>.toml` as the embedder overlay and
   uncomments `[profile] active` in the base.
2. Embedding backend — `ollama` (default) · `openai_compat` ·
   `bundled` · `disabled`.
3. (If `bundled`) Model name + optional `kludge fetch-models`
   invocation right now.

Output mutates `DEFAULT_TOML` in place via minimal textual edits
so the commented `[[agents]]` examples and per-section docs stay
intact for later reading. Per-backend overlays carry just the
embedder-specific keys; the base config keeps ollama defaults
even when a profile is selected, so a no-profile load still
works.

## Session restore

Kludge persists a tiny JSON blob at KV table `session/v1` (key
`state`) on quit and reads it back on the next launch. Fields:

| Key                             | What it carries                       |
| ------------------------------- | ------------------------------------- |
| `active_tab`                    | Tab index at quit time (clamped)      |
| `chat_viewport_top`             | Where the chat scroll was sitting     |
| `chat_auto_follow`              | Whether chat was tracking the bottom  |
| `editor_last_project_root`      | Last project root the editor was in   |

The editor's actual buffer set + split layout + cursors live in
the existing `editor/workspaces` auto-workspace blob
(`.proj<absolute-path>` key); the session record just remembers
which project to re-enter. Missing-file restore failures are
silent — the editor falls back to its empty state.

No config knob today; turn it off by wiping `session/v1` if it
ever causes trouble (`!reload` in chat doesn't reload sessions,
since they're per-process).

## Tips

- **Recover from a broken config**: kludge prints `config: <error>` in
  the chat transcript on bad TOML and falls back to defaults. Fix the
  file and `!reload`.
- **Try a new agent without changing the default**: leave
  `default_routing = "auto"` and use `!route <name>` for one session.
- **Quiet down a noisy embedded preview**: set `attach_active_tab =
  false` to stop sending tab context with every prompt.
