# Chat & agents

The chat pane sits below every tab. It sends your prompts to one or
several configured agents (ollama, claude, copilot, a local model...),
can fan one prompt out to several and merge the answers, turns an answer's
plan into steps you confirm one by one, and can drive the coder loop. The
keys are in [keys.md](keys.md#chat-when-focused); every `!` command is
listed in [keys.md](keys.md#chat-commands-), and `!help` prints the same
list in the chat.

## Focus

You want to type to the agent. The chat opens if it was hidden and its
input has the keys:

- `<leader> i`: focus the chat input from any tab, an editor buffer too.
- `i`: the same where the tab is not typing.
- `Esc`: leave chat focus; the chat stays shown and keeps what you typed.
- `<leader> c` (or `\` where the tab is not typing): cycle the pane
  collapsed, normal, maximized, focusing the input when it shows.

A fresh session starts with the chat collapsed. The pane title shows the
routing decision and the running token total.

## Browsing the transcript

With the chat focused, `Up` / `Down` scroll a line, `PgUp` / `PgDn` a
page, `Home` goes to the top and `End` follows the newest lines again.
When you scroll up, a chip at the bottom right reads ` N more below | End
to follow ` and new tokens do not pull you back. Sending a prompt follows
again.

## Setting up an agent

You want a different agent than the ones in the default config (ollama,
claude, copilot, and an echo agent for debugging).

1. Run `kludge config edit`, add an `[[agents]]` block (examples in
   [agents.md](agents.md)) and save. A save reloads every session; `!reload`
   re-reads the config by hand.
2. In the chat, run `!agents`: the new one is listed with its state.
3. Run `!route <name>` to send every prompt to it. `!route auto` hands
   the choice back to the router.

To start on it every time, set `[chat] default_routing = "<name>"`. The
child process spawns on the first prompt and is reused after.

## Routing

You want to know, or decide, which agent answers. By default the router
picks one per prompt (`[chat] default_routing = "auto"`). A short note
above each answer says what it decided, for example `router > claude
(rule `contains:explain`)`.

- Pin an agent for a while: `!route <name>`; `!route auto` undoes it.
- One prompt to one agent: `!<agent> <prompt>`, or `!<agent> <model>
  <prompt>` to pick one of its configured models (`@` plus a literal id
  also works).
- Fan out: see Broadcasting below.

## Modes (`[router] mode`)

`rules` (the default) matches your `[routes]` against the prompt and the
active tab, trying keys in alphabetical order. With no match it applies a
role heuristic (words like fix or bug prefer agents with the `edit` role,
explain or review prefer `review` / `plan` / `long-context`), then
`[router] fallback`, then the first agent. `embeddings` embeds the prompt
and each agent's `description` with the configured embedder and picks the
closest; on any failure it falls back to rules and says so. Details: the
[config guide](config.md#routes) and [agents.md](agents.md).

## Broadcasting

You want several agents to answer the same prompt. Run `!broadcast`, then
send the prompt: it goes to every matching agent. Answers arrive side by
side and are merged by the strategy. Set it with `!strategy first-good | vote | none | auto`
(`auto` returns to `[chat] broadcast_strategy`).

- `first-good` picks the first plan at or above `broadcast_threshold`,
  else votes.
- `vote` waits for everyone and scores each answer.
- `none` leaves all answers expanded.

Losing answers collapse to one line tagged `[loser | <agent> |
superseded]`.

## Attachments

You want the agent to see a file, command output or code.

- `!attach <path>` queues a file; `!file <path>:10-40` queues a line
  range.
- `!grep <pattern>` and `!sh <cmd>` run in the session's directory and
  queue their output (`running: ...`, then the byte count).
- `!ctx` shows what the next turn carries from the active tab, which is
  attached by default (`[chat] attach_active_tab`).
- `!detach` (or `@` then `x`) clears the queue.

`@` on an empty input opens the picker: `p` attaches a process snapshot,
`@` makes attachments sticky across turns.

## Help about kludge and your other tools

You ask the chat how to do something in kludge. A `help`-role agent
answers. A local model agent (`kind = "local"`) answers with the key
search: the five best keys and commands, then a `sources:` line, with no
model call. A remote agent such as Copilot (`help = "full"`) gets the
whole key reference in its prompt. `help = "retrieved"` makes a model
answer from retrieved excerpts; see the
[local model guide](local-model.md). `kludge keys <query>` does the same
search from the shell ([help.md](help.md)).

To answer for other tools from their markdown docs, add a
`[[chat.help_docs]]` table per tool (`name`, `about`, `docs`) to a
`retrieved` agent, as the [local model guide](local-model.md) shows.

## The code graph in the chat

You ask a question about your code. For a `help`-role agent that is not
the local model, the chat attaches the code graph around the question:
the best `[chat] rag_top_k` hits, the notes linking them, one signature
per definition, each repo's layout, then the code, cheapest first, up to
`[chat] rag_budget_tokens` (2000). A local agent gets it only when
`[router.local] chat_rag_tokens` is above 0. To skip it for one turn, send
`!<agent> !norag <prompt>`; typed alone, `!norag` is an unknown command.
A turn where it found nothing says `rag: skipped - <reason>` and still
goes out. Details in [indexing.md](indexing.md).

### `!design <question>`

You want design options grounded in your repos.

1. Type `!design <question>`. kludge builds the question's neighbourhood
   on a worker and shows only the counts: snippets, decision notes, hubs,
   about how many tokens. Nothing has left your machine.
2. Press `y` to send it to `[chat] design_agent` (empty: routed like any
   turn). Any other key cancels.
3. When the answer is in, `design: save as decision note? y / n`. `y`
   writes a note in the Notes tab with the question, the answer and links
   to the code it used.

If `left out` keeps appearing, raise `[chat] design_budget_tokens`.

### `!why <symbol | path> [--explain]`

You want to know why code is the way it is. `!why UserRepo.find` (or a
file path) prints a card, with no model: the notes linking it, the notes
naming it, what uses it and what it uses, and the last commits that
changed it. A name several symbols carry lists them as
`repo:path#qualname`; pick one. `--explain` also asks the routed agent to
explain, from the card, the decisions and the code, up to
`[chat] why_explain_budget_tokens`. In the Editor, `<leader> t w` runs
`!why` on the word under the cursor.

## Plans

You ask for a change and the agent answers with steps. If it returns a
`<plan>{...}</plan>` JSON block (summary, confidence, steps, touched
files), kludge shows a plan card tagged `json`. A free-form answer with
numbered steps gets a card tagged `heuristic`. Step kinds are edit, run,
test, read, question and other.

## Applying a plan

You want to run the last plan. Type `!apply`; each step shows first.

- An edit step shows a diff. `y` or `Enter` writes the file.
- A run or test step shows `$ <command>`. `y` runs it and prints its
  output when done.
- `n` skips the step, `a` runs the rest without asking, `q` stops.

`!apply --yolo` runs every step without asking. Plans from losing
broadcast answers are skipped.

## The coder loop

You want the agent to plan, edit and test. Type `!agent <task>`. The
planner splits the task, you answer `y` to run the plan or `n` / `q` to
abort, and each step is generated and confirmed like `!apply`, then your
test command runs. `!agent --dry <task>` shows the setup with no agent
call; `!skip 3` drops a step while the plan waits. See
[coder.md](coder.md).

## Cancelling

`!cancel` stops the turn every live agent is running. `!reset` drops the
current agent's cached session (`!reset all` every one), so the next turn
starts fresh.

## Timeouts and fallback

You want a slow agent to give up. Set `timeout_ms` on its `[[agents]]`
block. On expiry the chat cancels it and, if `[router] fallback` names a
different existing agent, asks that one once with the original text and
attachments.

## Token / usage accounting

Each finished answer ends with a `tokens:` line (in, out, total) and the
title bar keeps the session total. `!usage` (or `!cost`) lists totals per
agent. When an agent reports no usage, kludge estimates from the prompt
at about 1.3 tokens per word.

## Persisted transcripts

`!save <name>` stores the transcript (turns still streaming are left
out), `!transcripts` lists them and `!load <name>` appends one back.
`!clear` only clears the screen. To look at what the chat stored, open
the Notes tab's DB view (`2`; see [db.md](db.md)).
