# Workspace search

`F3` / `<leader> f` (Files) and `<leader> /` (Text) open one modal that
searches the workspace five ways - **Files** (fuzzy path), **Text**
(grep: `rg` if installed, else in-process), **Vector** (plain nearest
neighbours: every indexed root's code chunks and every note, by
cosine, best first), **RAG** (the code graph's neighbourhood of the
query, packed to a token budget: what the chat's RAG would send) and
**Ask** (a one-shot answer over the same pack, sources cited); `Tab` /
`S-Tab` switch mode and keep the query. The keys of each mode are in
[keys.md](keys.md#workspace-search); `F1` in the modal opens them on the
current mode and `Esc` closes it. `F3` and `F4` do nothing while the chat
input or the terminal has the keys: press `Esc` first.

`Enter` opens the selection in the Editor at its line. In Ask, `Enter`
sends the question first; `Enter` again on the same question opens the
selected source. With no agent to answer, Ask says `no agent for Ask |
set [search] ask_agent` where the answer would be. In RAG and Ask a chunk or the definitions open at the
line, a repo hub opens its manifest, and a note stays (`notes open in
the Notes tab`); in Vector a code row opens at the chunk's line and a
note row in the Notes tab. `F6` searches another folder (a path,
`~/...`, or relative to the current root - `..` works; `Up` / `Down`
recall this session's last 8 roots) and `F7` is the filter form (types,
include globs, exclude globs, path prefix - kept for the session).

`F2` is the hand-off: in Ask it sends the finished answer to chat as
context, in RAG the packed sections (labelled `RAG (<summary>)`), and
in Text it starts a project replace - type the replacement (`$1`
groups), `Enter` reviews the `old -> new` preview, `t` excludes /
includes a hit, `Enter` applies in the Editor (open buffers one undo
each, other files written; `N files, M replacements`), `Esc` steps back.

The footer's right side names the mode's main keys, `F1 help` always
third, and over an empty query Files and Text show three dim lines:
`type to search  (F1 help)`, `narrow: in:src/  t:py  g:*.rs
!g:*_test.py`, `F6 another folder  F7 filter form`.

## Vector mode

Vector mode is the vectors alone: the query is embedded once (as you
pause, 3+ characters) and compared by cosine with every chunk of every
indexed root - not just the modal's root - and every note, the 50
nearest chunks and 25 nearest notes merged, highest first. Rows read
`0.62  code  repo:path:start-end  kind symbol` and `0.58  note
<title>`; the preview is the file at the chunk's line or the note's
body. When it cannot answer it says why where the rows would be:
`embeddings unavailable: <reason>`, `vector search failed: <the
store's error>` (a table embedded at another dimension names both
dimensions), or `nothing indexed yet - i indexes this root, kludge notes
import adds notes`. Press `i` there to index the root, then run the
search again. `F7` filters narrow the code rows.

## RAG mode

RAG mode shows what the chat would retrieve for the question - the
same `Index::neighbourhood` and packer the chat's RAG, `!agent` and
`kludge kg neighbourhood` use: one row per packed section, in pack
order (`[decision]` / `[note]` notes, `[def] definitions`, `[hub]
<repo>`, `[chunk] repo/path:start-end kind qualname`), each followed by
its first body lines; the footer is the pack's summary and `~T tokens
of B, L left out`. Every printable key is query text until `Down` /
`Up` hands the rows the keys; then `j` / `k` move by section, `=` / `-`
raise / lower the token budget by 500 and re-pack (for this open only -
`[search] rag_budget_tokens`, else `[chat] rag_budget_tokens`, is where
it starts; `F2` queues the packed sections as context for the chat), `w` runs `!why` on a chunk or the definitions (what the
editor's `<leader> t w` runs), `d` runs `!design <query>` in the chat,
and `Esc` / `Backspace` go back to the query.

When RAG or Ask comes back empty the modal says why: no index for the
root (`press i to index it`, with `indexing N/M files` in the footer
while it runs), the model loading, or `embeddings unavailable:
<reason>` (missing bundled model files name `kludge fetch-models`).

## Narrowing a search

Filter tokens in the query narrow every mode and show as chips in the
header: `t:py` / `t:rs` (file types - rg's names), `g:services/billing/**`
(include glob, repeatable), `!g:*_test.py` (exclude glob), `in:src/`
(path prefix). A token overrides the same field of the `F7` form for
that query. A glob with a `/` matches the path from the root, one
without matches the file name.

`[search] exclude = ["target/", "*.lock", "node_modules/"]` and a
per-repo `.kludge/search-ignore` (both gitignore syntax) keep paths out
of Files, Text and `!index`. `:grep --root <dir> <pattern>` opens Text
mode over another folder from the editor.

## Ask from the shell

`kludge ask "<question>"` is Ask without the modal - for scripts and
other tools (Pluck calls it):

```
kludge ask "how does auth work"
kludge ask "why is the retry capped" --repo ~/src/api --agent claude
echo "what does the users endpoint return" | kludge ask - --json
```

It retrieves in its own process, from the store as it is: the code and
notes around the question (the same neighbourhood as RAG / Ask, over
every indexed root or `--repo`) and the best few rows of the HTTP
history. Files that look like they hold secrets (`*password*`,
`*secret*`, `*credential*`, `.env*`, `*.pem`, `*.key`) are left out, and
every value that looks secret - `password = ...`, `API_TOKEN=...`,
`Authorization: ...`, a bearer token, `?api_key=...`, an HTTP header or
body field named like a secret - is masked before anything is packed or
sent. When the embedder is down it answers from the text matches and
says `vectors unavailable: <reason>; text matches only`; when nothing in
the store matches it still asks, without context, and says so.

The answer streams to stdout, then a blank line and the sources:

```
sources:
  note  Decision: auth uses bearer tokens
  code  api:auth.py:4-7  check_token
  http  GET https://api.example/auth/me?api_key=********  #1730000000000000
```

| Flag | |
| --- | --- |
| `--agent <name>` | Who answers; default `[search] ask_agent`, else the chat's default agent |
| `--profile <p>` | Whose `[env]` part the agent gets (default `[profiles] active`) |
| `--repo <root>` | Only that root's code (notes and HTTP history still searched) |
| `--k <n>` | Hits per source (default: 8 code, 6 notes, 3 HTTP rows) |
| `--budget <tokens>` | What the context is packed to (default `[search] rag_budget_tokens`; `0` there means `[chat] rag_budget_tokens`, 2000) |
| `--dry-run` | Print what an ask would use and stop - no retrieval, no agent call; the question may be left out |
| `--json` | JSON lines: `{"type":"text",...}` per chunk, `{"type":"source","kind":"note\|code\|http","ref":...,"score":...}` (a `code` source adds `"root"`, its root's absolute path, after `ref`), `{"type":"done","agent":...}`; `{"type":"error","message":...}` last on a failure |

Exit 0 on an answer, 1 when there is no agent or it fails, 2 for a usage
error. It opens the store read-only and
writes nothing; no terminal is needed and it never prompts.

`kludge ask --dry-run` answers "which agent, which model?" without
reading the config yourself:

```
$ kludge ask --dry-run
agent     claude (kind acp, from [search] ask_agent)
embedder  bundled bge-small-en-v1.5
budget    2000 tokens
k         code 8  notes 6  http 3
```

The agent's source is `--agent`, `[search] ask_agent` or `chat default`.
With `--json` it is one line, `{"type":"plan","agent":{"name","kind",
"source"},"embedder":{"backend","model"},"budget":N,"k":{"code",
"notes","http"}}`; with no agent configured it exits 1 with the reason
(and the `error` event with `--json`).

