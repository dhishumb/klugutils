# Chat & agents

The chat pane sits below every tab. It can route prompts to one or
several configured agents (claude, aider, opencode, copilot, ollama, …)
over ACP, fan out for comparison, extract a structured `Plan` from
responses, and execute that plan with confirmation.

If you've never set up an agent before, see the **Setting up an agent**
section below.

## Focus

- `i` (any tab, no widget capturing input): focuses the chat input.
- `Esc`: leave chat focus.
- `\`: collapse / expand the chat pane.
- `` ` ``: toggle inline pty terminal in the chat slot (chat
  disappears while terminal is open).

The pane title shows the current routing decision and running token
total: `chat (focused) | route: auto->claude | sum 12.3k in / 4.2k out`.

## Browsing the transcript

While chat is focused:

| Key             | Action                                |
| --------------- | ------------------------------------- |
| `↑` / `↓`       | Scroll one line                       |
| `PgUp` / `PgDn` | Scroll one viewport                   |
| `Home`          | Top of transcript                     |
| `End`           | Jump to bottom and re-arm auto-follow |

When you scroll up, a yellow `↓ N more · End to follow` chip pins to
the bottom-right so you know more is below. New tokens / replies don't
yank you back to the bottom unless you're already there or you press
`End`. Submitting a new prompt also re-arms auto-follow.

## Setting up an agent

The default config ships with one in-process **echo** agent so you can
sanity-check the plumbing. Real agents live behind ACP — kludge spawns
their binary and speaks JSON-RPC 2.0 over stdio.

1. Run `kludge config edit`. The default document already has stubs
   for claude / aider / opencode / copilot / ollama-local. Uncomment
   one (or write your own):

   ```toml
   [[agents]]
   name        = "claude"
   kind        = "acp"
   command     = ["claude-code-acp"]   # ACP-speaking binary on $PATH
   roles       = ["plan", "review", "long-context"]
   weight      = 1.0
   description = "long-context plan/review specialist"
   # optional:
   timeout_ms    = 30000
   system_prompt = "You answer in plans wrapped in <plan> tags."
   ```

2. In chat, run **`!reload`** to re-read the config.
3. **`!agents`** to confirm it shows up (`live`/`idle` per-agent).
4. **`!route claude`** pins routing to it for the rest of the session.
   `!route auto` reverts.
5. To make it the default at startup, set in `[chat]`:
   `default_routing = "claude"` and `!reload`.

The first prompt after pinning lazily spawns the child process; the
session is cached and reused for subsequent prompts.

## Routing

The router runs every time you submit a prompt. It picks one or more
agents to send the message to.

| `[chat] default_routing` | Effect                                          |
| ------------------------ | ----------------------------------------------- |
| `"auto"`                 | Use `[router]` rules (default)                  |
| `"broadcast"`            | Always fan out to every matching primary        |
| `"<agent name>"`         | Always send to that agent                       |

Override per-session:

| Command           | Action                                                 |
| ----------------- | ------------------------------------------------------ |
| `!route <name>`   | Pin routing to one agent                               |
| `!route auto`     | Revert to config-driven routing                        |
| `!broadcast`      | Toggle one-shot fan-out for the next prompt            |

### Modes (`[router] mode`)

- **`rules`** (default) — match `[routes]` keys against the prompt and
  active tab. First match wins. See the [config guide](config.md) for
  the rule syntax.
- **`embeddings`** — embed the prompt + each agent's `description`
  (or `roles`) via a local Ollama instance, rank by cosine similarity,
  pick top-`top_k`. Falls back to rules on any error or timeout.
  Requires `ollama serve` running with the `model` pulled.

A short note above each turn shows what the router decided:
`router > claude (rule key)` or `router > claude, aider (broadcast | embeddings | claude=0.78, aider=0.61)`.

## Broadcasting

When you fan out to multiple agents, kludge merges the results using
one of three strategies:

| Strategy      | Behavior                                                                |
| ------------- | ----------------------------------------------------------------------- |
| `first-good`  | Declare a winner the moment any plan ≥ `broadcast_threshold` lands. Falls back to vote if nobody crosses. |
| `vote`        | Wait for everyone, score each on `0.5·conf + 0.2·steps + 0.1·touches + 0.2·body_len`, pick highest |
| `none`        | No merge — all responses stay expanded side by side                     |

Configure default in `[chat]` (`broadcast_strategy`, `broadcast_threshold`).
Override per session with **`!strategy first-good | vote | none | auto`**.

Loser lanes get tagged `[loser · agent · superseded]` and collapsed to a
one-line preview. Their incoming tokens are dropped.

## Attachments

You can hand the agent extra context for the next turn.

| Command                | Action                                                   |
| ---------------------- | -------------------------------------------------------- |
| `!attach <path>`       | Queue a file as `Attachment::File`                       |
| `!detach`              | Clear all queued attachments                             |
| `!file <p>[:s[-e]]`    | Read file (with optional 1-indexed line range), queue it |
| `!grep <pattern>`      | Run `rg` (or `grep -rn`); attach output                  |
| `!sh <cmd>`            | Run `sh -c <cmd>`; attach `cmd / exit / stdout / stderr` |
| `!ctx`                 | Dump the active tab's `ChatContext` into transcript      |

`!grep` and `!sh` run async on the runtime; you'll see
`running: <label> …` then `<label>: N bytes · ok|failed` when done.

In addition, the active tab's `ChatContext` is auto-attached when
`[chat] attach_active_tab = true` (default). Files tab provides the
current path / dirty buffer; HTTP tab provides the current request +
last response summary.

## Help about kludge and your other tools

A `help`-role agent answers questions about kludge itself. A remote one
(Copilot, `help = "full"`) gets the whole key reference as its system
prompt; the local model (`help = "retrieved"`) gets a short fixed prompt
and, per question, the few excerpts of the key reference and these
guides that match it best (see the [local model guide](local-model.md)).
Its answer ends with a line naming where those excerpts came from -
`sources: Git tab > Review view (docs/guides/git.md), Git tab - Preview
pane (key reference)` - so a key it gives can be checked against the
guide.

The local model can also answer for other tools you use - a terminal, a
browser, a window manager - from their own markdown docs on disk: add a
`[[chat.help_docs]]` table per tool (`name`, a one-line `about`, the
`docs` files or directories, absolute or `~/` paths) and name the tools
in the local agent's `description`. Their excerpts are headed with the
tool's name (`--- plyterm > User guide > Panes (plyterm:
docs/USER_GUIDE.md) ---`); an edited doc is in the next answer, and
`kludge server status` counts the files (`help docs: plyterm 4 files,
...`). Copilot's prompt does not change.

## The code graph in the chat

A `help`-role agent's turn (ollama) gets RAG context: the code graph
around the question (`kludge_kg`'s neighbourhood: the hybrid hits, the
definitions they hold, the notes linking them, the repos' hubs),
packed **cheapest first** to `[chat] rag_budget_tokens` (2000, counted
as chars / 3.5 before anything is sent): linked decision notes, other
decision notes, one signature line per definition, each repo's layout,
then the code chunks under `--- repo/path:start-end  kind qualname ---`
headers. The attachment's label says what made it (`RAG (2 of 3 hits,
1 notes, 2000-token budget, for: ...)`).

### `!design <question>`

A design question over every indexed repo:

1. kludge builds the question's neighbourhood (on a worker; nothing
   leaves the machine), packs it to `[chat] design_budget_tokens`
   (4000) and shows **only the counts** -
   `design: 5 snippets (api 3, web_lib 2), 2 decision notes, 1 hub,
   ~3,400 tokens -> y to send, anything else cancels` (`, N left out`
   when the budget cut some). The text itself never goes to the
   transcript.
2. `y` sends the question to `[chat] design_agent` (empty: routed like
   any turn) with the pack as one attachment, `design context`, and a
   system framing: options with trade-offs against this codebase, the
   repo / symbol / decision each option leans on, a one-line
   recommendation. Any other key cancels (`design: cancelled`; `n` /
   `Esc` are used up, another key is typed as usual; scrolling keeps
   the offer); so does another command.
3. When the answer is in, `design: save as decision note? y / n`. `y`
   writes a note (needs the Notes tab built in, else `notes tab not
   built in`): `Decision: <question>` (60 chars), the `decision`
   template, `## Context` the question, `## Decision` the answer, `##
   Links` every `[[repo:path#symbol]]` the neighbourhood held, tags
   `decision` and `repo:<name>` per repo that sent code, filed under
   `[notes] decisions_category`. The Notes tab lists it on its next
   reload (`R`).

The pack is cut cheapest-first to the budget; a two-step "names first,
then the bodies you pick" flow is not there - raise the budget if
`left out` keeps appearing.

### `!why <symbol | path> [--explain]`

Local and quick, no model: a card for a symbol (`UserRepo.find`,
`find`, `api:app/users.py#UserRepo.find`) or a file (`app/users.py`):

```
why UserRepo.find  (api/app/users.py:3-6, method)
  decisions:  Decision: Client retries  (line 10)  [[api:app/users.py#UserRepo.find]]
  notes:      Onboarding checklist  (mentions find)
  used by:    1: app/main.py#handler (2)
  uses:       1: web_lib:web_lib/http.py#Client.get (1)
  git:        a1b2c3d  add find by id  (2026-09-01)
              9f8e7d6  users repo  (2026-08-20)
```

`decisions` are the notes linking the symbol (then its file); `notes`
the notes whose text names it (full text, five, the linked ones left
out); `used by` / `uses` its `uses` edges one hop each way (count, then
the busiest); `git` the last eight commits that changed how often the
name appears (`git log -S<name>`; for a file, the commits touching it).
A name several symbols carry lists them as `repo:path#qualname` to pick
from. `--explain` also sends the card, the linked decisions and the
symbol's code, packed to `[chat] why_explain_budget_tokens` (2000), to
the routed agent with "explain why this code is the way it is, citing
the decisions and commits". The editor's `<leader> t w` runs `!why` on
the symbol under the cursor.

## Plans

Agents can return a structured plan inside a `<plan>{...}</plan>` JSON
block at the end of their response. kludge parses it and renders a card
under the response. Free-form responses with numbered or bulleted steps
get a heuristic plan as a fallback.

```json
<plan>{
  "summary": "split out the kv renderer",
  "confidence": 0.85,
  "steps": [
    { "kind": "edit", "target": "src/tabs/http.rs",
      "description": "extract render_kv_table",
      "content": "..." },
    { "kind": "run", "description": "check",
      "command": "cargo check" }
  ],
  "touches": ["src/tabs/http.rs"]
}</plan>
```

The card tags itself `json` or `heuristic` so you can tell at a glance
how structured the answer is.

## Applying a plan

| Command            | Action                                                 |
| ------------------ | ------------------------------------------------------ |
| `!apply`           | Execute the most recent plan, gating each step on y/n  |
| `!apply --yolo`    | Same, no per-step prompts                              |

Per-step preview:

- **edit** — unified diff against the file on disk (via the `similar`
  crate). On `y` kludge writes the new `content` to `target`,
  creating any missing parent dirs.
- **run / test** — prints the literal `$ <command>`. On `y` kludge
  spawns `sh -c <command>`, streams stdout / stderr / exit code into
  the transcript when it finishes.
- **read / question / other** — just the description.

While confirming: `y` runs · `n` skips · `a` switches the rest to yolo
· `q` / `Esc` aborts. Loser entries from broadcast turns are skipped
when picking the most recent plan.

## Cancelling

| Command       | Action                                              |
| ------------- | --------------------------------------------------- |
| `!cancel`     | Send `session/cancel` to every live agent session   |
| `!reset`      | Drop the cached session for the active agent        |
| `!reset all`  | Drop every cached session                           |

`!cancel` over ACP becomes a `session/cancel` JSON-RPC notification.
For the in-process echo agent it flips an atomic flag so the streaming
loop bails between chunks.

## Timeouts and fallback

Set `[[agents]] timeout_ms = N` to arm a per-agent timeout. On expiry
the chat sends `session/cancel`, mutes the lane, finalises whatever
streamed in, and — if `[router] fallback` is set, exists, and isn't the
same agent — re-prompts the fallback exactly once with the original
text and attachments.

## Token / usage accounting

Each finalised assistant entry shows:

```
tokens: 1.2k in · 380 out · 1.6k total
```

The chat title bar shows running session totals (`| sum 12.3k in / 4.2k out`).

ACP shims try to read `result.usage.{input,output}_tokens` (and
`prompt_tokens` / `completion_tokens` aliases). If absent, kludge
estimates from the rendered prompt at ~1.3 tokens/word.

## Persisted transcripts

| Command           | Action                                            |
| ----------------- | ------------------------------------------------- |
| `!save <name>`    | Persist the current transcript to `chat/transcripts` |
| `!load <name>`    | Append a saved transcript back into the live pane |
| `!transcripts`    | List saved transcripts                            |

In-flight assistant turns are skipped on save so you don't get half
streams. Transcripts are stored as JSON in the store's
`chat/transcripts` KV table (`~/.kludge/kludge.db`).

## Command reference

| Command               | Action                                                |
| --------------------- | ----------------------------------------------------- |
| `!help`               | List commands in transcript                           |
| `!agents`             | List agents and per-agent session state               |
| `!route <name>` / `auto` | Pin / unpin routing                                |
| `!broadcast`          | Toggle one-shot fan-out                               |
| `!strategy <name>` / `auto` | first-good · vote · none · auto                 |
| `!attach <path>`      | Queue file attachment                                 |
| `!detach`             | Clear queued attachments                              |
| `!file <p>[:s[-e]]`   | Read file (optional range) into next-turn context     |
| `!grep <pattern>`     | Run rg/grep, queue output as attachment               |
| `!sh <cmd>`           | Run `sh -c <cmd>`, queue output                       |
| `!ctx`                | Dump the active tab's ChatContext                     |
| `!reload`             | Re-read the config documents                          |
| `!reset` / `!reset all` | Tear down current / every cached session            |
| `!apply [--yolo]`     | Execute most recent plan                              |
| `!cancel`             | Send `session/cancel` to every live session           |
| `!save <name>`        | Save transcript to the store                          |
| `!load <name>`        | Append a saved transcript                             |
| `!transcripts`        | List saved transcripts                                |
| `!clear`              | Clear the transcript view (sessions stay live)        |
| `!index [path] [--reset]` | Walk + embed the repo, capture a directory map. See [indexing.md](indexing.md). |
| `!search <query>`     | Cosine top-k snippets over the indexed repo           |
| `!design <question>`  | The code graph around the question, packed to `[chat] design_budget_tokens`: the counts first, `y` sends, then `y` saves the answer as a decision note (see above) |
| `!why <sym\|path> [--explain]` | The card: linking notes, naming notes, `uses` both ways, the commits (`--explain`: to the agent) |
| `!tree`                | Show the directory map captured by the last `!index`. Capped by `[coder.index] max_dir_map_chat_lines` (default 1000; 0 = unlimited). |
| `!rules` / `!rules reload` | List or reload merged rules. See [rules.md](rules.md). |
| `!lint <path>`        | Run native lints over one file in the worktree        |
| `!agent [--dry] <utt>`| `--dry` prints a snapshot · without it, runs the full coder loop: planner decomposes, you `y/n/q` the plan card, per-step the coder role generates a diff via `!apply`, then the configured test command runs (with retry-on-fail) and the reviewer leaves advisory notes. |
| `!skip <n> [n...]`    | While a plan is awaiting confirm, mark steps as skipped. They render `[skipped]` and the loop walks past them. |
| `!unskip <n> [n... \| all]` | Reverse `!skip`. `all` clears every skip.        |
| `!runs` / `!run <id>` | List persisted coder runs (newest first) / dump one in full. Survives restart. |
| `!resume [id]`        | Resume an in-flight coder run after a restart. Defaults to the newest record with `status = "in_flight"`; accepts an id prefix. Chat startup lists any in-flight records. |
| `!plan-deps`          | Dump the active plan's parallelism-eligible step groups (target-files overlap analysis). |
| `!usage` / `!cost`    | Per-agent token totals for the session                |

## Browsing what got persisted (DB tab)

The chat pane writes a few things to the embedded store (`~/.kludge/kludge.db`):
saved transcripts (`!save`), the coder index (`!index` chunks +
meta), coder run records (`coder/runs` — drives `!resume`), notes
(if you use the Notes tab), and any session state. To look at
what's actually there without having to know the schema, hit
**the DB view** (Notes tab, `L`) — it's a read-only store browser that discovers
tables automatically and decodes JSON-shaped payloads
pretty-printed.

The same tab also exposes vector search inline (`v` to prompt, `M` to
double top-K, `Enter` on a hit to jump to that file in the Editor
tab). It's the visual sibling of `!search`: same backing index,
different surface.
