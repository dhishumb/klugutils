# Help search: keybindings and commands from an index, no model

## Goal

Help needs no language model. Three trained models reached 61% right on
the kludge help eval; a plain vector search over one entry per key line
already shows the right key first 59% of the time and in the top 3 74%
(BGE small, untuned, 2026-11-10), instantly and never inventing a key.
Make that the help: `kl keys split` prints the matching keybindings and
commands, and a chat help question to a local agent answers with the same
results instead of a generated answer. Bar: the right key in the top 3
for >= 85% of the 54 kludge items of `docs/slm/chat-eval.jsonl`.

## Design

1. **One entry per key line.** The corpus `help_corpus.rs` already ships
   (the key reference and `docs/guides/*.md`), cut finer: every
   `` - `key` - what `` line and every table row whose first cell is
   backticked becomes an entry `{key, what, tab, section, source}`; plus
   every CLI verb from the areas' `VERBS` tables (the ones the shell
   completions read) as `kludge <area> <verb> ...` with its one-line
   description, so "make the database smaller" finds `kludge db
   compact`. The question index (`docs/slm/help-queries.jsonl`) adds its
   phrasings to the entries of the section it names. Sections of tabs the
   build lacks are dropped, as today.
2. **Hybrid ranking, the code index's way.** BM25 over key + what +
   section + question phrasings (backticked keys kept whole), cosine over
   the shared embedder's vectors (query with the BGE query prefix when the
   model is BGE), weighted fusion; an exact key match (`kl keys gc`) goes
   first. In memory per process: 2-3 thousand short entries.
3. **Vectors live in the store.** A vector table `help/keys` (sqlite-vec,
   like `notes/items`), rows keyed by entry id, its model recorded the way
   every vector table records it, plus the corpus hash; a stale or missing
   table is rebuilt on first use (the server on its first help search, on
   a worker; the CLI in its own process, writing the store directly as
   `kludge notes import` does). While vectors are unavailable the search is
   text only, with the `kludge: vectors unavailable: <reason>; text matches
   only` stderr line `notes search` prints. It shows in `kludge server
   status` / `embeddings check` like any vector table.
4. **`kludge keys <query|-> [--tab <t>] [-n 8] [--json]`** (`kl keys`):
   rows `key  what  (tab > section)`, best first; `--tab` filters by the
   tab name or letter; `--json` `[{key, what, tab, section, source,
   score}]`; `-` reads the query from stdin (`stdin_query.rs`). `cli_out`
   contract (0 / 1 no match / 2 usage); completions offer the tab names.
5. **The chat stops generating help on the local model.** A new
   `[[agents]] help = "search"` mode, and the default for `kind = "local"`
   (was `retrieved`): a help turn to that agent is answered by the search
   - the top 5 entries as lines `` `key` - what (tab > section) `` and a
   `sources:` line - with no model call, so it needs no model installed.
   `help = "retrieved"` still works for anyone who sets it; `full` stays
   the default for other kinds (Copilot keeps writing answers).
6. **Training for help stops.** `docs/guides/local-model.md` says the
   local model drafts commits and PRs; help is the search. The datasets
   and evals stay in the tree, untouched.

## Files

- `crates/kludge-core/src/help_corpus.rs` (or a new `help_keys.rs` beside
  it): entries, the hybrid search, the vector table.
- `crates/kludge-core/src/keys_cmd.rs` (new), `main.rs` dispatch,
  `completions.rs`.
- `crates/kludge-core/src/chat.rs` / `crates/kludge-agents/src/local.rs`:
  `help = "search"`.
- `crates/kludge-config/src/lib.rs`: `HelpMode::Search`, the local default,
  `DEFAULT_TOML` comment.
- Docs: root `CLAUDE.md` (a `kludge keys` row, the Help retrieval row),
  `crates/kludge-core/CLAUDE.md`, `crates/kludge-config/CLAUDE.md`,
  `docs/guides/local-model.md`, a short `docs/guides/keys.md` or a
  section in an existing guide, `docs/security.md` if a row is needed,
  `CHANGELOG.md`.

## Tests that must pass

- Entries: both line shapes, the VERBS rows, a dropped tab's lines absent,
  question phrasings attached.
- Search: exact key first; `kl keys split` finds the editor's split keys;
  "make the database file smaller" finds `kludge db compact` (hash
  embedder, so lexical carries it).
- The table: built once, reused while the corpus hash and model match,
  rebuilt when either changes; text-only fallback with the stderr line.
- CLI: output rows, `--json` shape, `--tab`, `-` from stdin, exit codes.
- Chat: a `help = "search"` turn answers with entries and `sources:` and
  never reaches a generator (a fake that panics on use); `retrieved` and
  `full` unchanged; config default for local is `search`.
- An `#[ignore]` measurement test with the real BGE model (path from an
  env var, skipped when unset) printing top-1 / top-3 / top-5 over the
  kludge items of `chat-eval.jsonl` and each miss.
- Gate: `cargo test --workspace`, `cargo build -p kludge-core`, `cargo
  check -p kludge-core --no-default-features`, zero warnings dev and
  release.

## Measurement

The `#[ignore]` test with BGE small; nothing else running. Report top-1 /
top-3 / top-5 and the misses. Ship at top-3 >= 85%; below that, report
the misses and stop.

## Outcome (7.6.0, 2026-11-11)

Measured with the bundled BGE small model over the 54 kludge items:
top-1 23/54 (43%), top-3 40/54 (74%), top-5 40/54 (74%) - below the
85% top-3 bar. Shipped anyway on the owner's call: it beats the trained
v3 model (61%, one answer, sometimes an invented key), answers at once
and never invents a key. Most remaining misses are valid other keys or
questions whose words the docs never use (c26 profile import from .env,
c19 config history, c31 tab order, c35 inline terminal, c39 kg search);
the fix for those is entries, not a model.
