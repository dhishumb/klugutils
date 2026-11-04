# The local help chat answers for the owner's other tools

## Goal

At work the owner asks the chat about kludge, plyterm (terminal), ermine
(browser) and tatami (window manager). 6.3's retrieved help knows only
kludge's shipped reference and guides. Let a `help = "retrieved"` agent
(the local model) also answer from those tools' own markdown docs, read
from disk where each tool is cloned, with no new crate and no
cross-repo build dependency. Copilot's full-help prompt does not change.

## Design

1. **Config: `[[chat.help_docs]]`, one table per tool.**
   ```toml
   [[chat.help_docs]]
   name  = "plyterm"
   about = "a terminal emulator: panes, tabs, a which-key sheet"
   docs  = ["~/source/rust/plyterm/README.md", "~/source/rust/plyterm/docs/USER_GUIDE.md",
            "~/source/rust/plyterm/docs/WHICH_KEY.md"]
   ```
   - `docs`: files, or directories whose `*.md` files are taken (one
     level, sorted; `CHANGELOG*`, `CLAUDE.md` and dot-files skipped).
     `~` is `$HOME`; a relative path is refused at parse (the daemon has
     no meaningful cwd). Why: the docs live in each tool's clone, which
     sits at a different path at work; config is per machine.
   - `name` must be unique, lowercase `[a-z0-9-]+`, and not `kludge`.
   - Caps: a file over 256 KB is skipped; a tool's text stops at 1 MB.
     Both counted, never silent (see 6).
   - Empty by default: nothing changes until the owner adds a table.
     `DEFAULT_TOML` gets a commented example; an older document parses
     unchanged.

2. **The corpus grows by the tools' chunks.** `corpus_chunks` (kludge's
   reference and guides, unchanged) is followed by each tool's files,
   chunked with the guide chunker (headings, fences respected, ~180
   words). Chunk heading `<tool> > <doc title> > <heading path>`, source
   `<tool>:<path relative to the docs entry's dir or the file>#<heading>`,
   excerpt header `--- plyterm > User guide > Panes (plyterm:
   docs/USER_GUIDE.md) ---`. The tool's name in every heading is what
   lets BM25 and the vectors tell "split a pane in plyterm" from kludge's
   own panes. The guide chunker takes owned text (today `&'static str`).

3. **Reading the files: off every lock, refreshed by stat.** The config
   reaches `HelpSlot` as a list (`set_help_docs`, from `ChatPane::
   sync_config` and `ChatPane::new`: a swap, no I/O). `HelpSlot::index()`
   - already on the `kludge-chat-prepare` worker - stats each listed file
   (path, size, mtime) and re-reads only when that signature changed;
   the corpus sha moves, BM25 rebuilds, and only new chunks embed (the
   existing keep-the-old-vectors path). Disk wins: an edited doc is in
   the next turn's index. Rule from CLAUDE.md: a cache of disk state
   needs a refresh story on day one.

4. **The fixed prompt names the tools.** With help docs configured,
   `compact_system_prompt` adds, after `LOCAL_HELP_PROMPT`'s first
   paragraph: `You also answer questions about these tools, from the
   excerpts only: plyterm (<about>); ermine (<about>); ... When a
   question names one of them, never answer with kludge's keys.` Still the
   same text on every turn for one config (prefix reuse holds); the
   `OnceLock` becomes a cache keyed by the help-docs list. With none
   configured the text is byte-identical to 6.3's (the v2 model trained
   on it; test).

5. **Routing is configuration.** The local agent's `description` must
   name the tools for the embeddings router to send their questions
   local: the guide shows `description = "how to use kludge, plyterm,
   ermine and tatami: keys, commands, settings; small unit tests"`.
   `is_about_kludge` already passes any non-generic word.

6. **Visible state.** `kludge server status` gets one line when help docs
   are configured: `help docs: plyterm 4 files, ermine 3 files (1
   missing), tatami 2 files` (from the slot's last read; `not read yet`
   before the first retrieved turn). A missing / unreadable / oversized
   file is one server-log line per change and counted in that line.

7. **Eval.** `slm eval --set chat --items <file>` already exists; items
   with a `<tool>:<path>#<heading>` source resolve against the
   configured tools (`sets::cli_index` builds the same corpus the server
   does, from the config the eval runs under). A set
   `docs/slm/tools-eval.jsonl` (written separately, ~30 items over the
   three tools plus a few "not in <tool>" items) ships in the repo; the
   `the_shipped_slm_sets_parse` test checks it structurally only - its
   sources resolve only where the tools are cloned, so the resolve check
   runs in `slm eval`, not in tests.

8. **Out of scope.** Training on the tools' docs (a later chat dataset
   can add them; retrieval alone first, rated at work); Copilot / `full`
   agents (byte-identical prompt, golden test unchanged); fetching docs
   from a URL.

## Files

- `crates/kludge-config/src/lib.rs` - `ChatConfig::help_docs:
  Vec<HelpDocs { name, about, docs }>`, validation, `DEFAULT_TOML`
  comment, parse tests.
- `crates/kludge-core/src/help_corpus.rs` (+ `help_corpus_tests.rs`) -
  owned-text chunking, tool chunks, the file reader with stat
  signatures, `HelpSlot::set_help_docs`, the keyed system prompt, the
  status summary.
- `crates/kludge-core/src/chat.rs` - hand the config to the slot on new /
  sync.
- `crates/kludge-core/src/server/*` / `client.rs` - the status line
  (inside `ServerStatus::index`'s extra lines, as the llm line; protocol
  unchanged).
- `crates/kludge-core/src/slm_cmd/sets.rs`, `eval_chat.rs` - the corpus
  from the run's config; tool sources.
- `docs/guides/local-model.md` (section 4), `docs/guides/chat.md`,
  `crates/kludge-core/CLAUDE.md`, CHANGELOG `[Unreleased]`.

## Tests that must pass

1. Config: a document with two `[[chat.help_docs]]` parses; a relative
   path, a duplicate name, `kludge` as a name and a bad name are each
   refused with the line; a document without the table parses unchanged.
2. `tool_chunks_carry_the_tool_name`: a temp dir with a README and a
   docs dir -> chunks headed `<tool> > ...`, sources `<tool>:...#...`,
   CHANGELOG / CLAUDE.md / dot-files skipped, a 300 KB file skipped and
   counted, the 1 MB cap counted.
3. `retrieval_prefers_the_named_tool`: kludge corpus + a fixture tool
   whose doc has a "Panes" section -> "how do I split a pane in <tool>"
   ranks the tool's chunk first; "how do I split a pane" (no tool) does
   not lose kludge's own pane chunk from the top three.
4. `an_edited_doc_is_in_the_next_turn`: index, rewrite the file (size
   changes), next `index()` has the new text; an unchanged file is not
   re-read (a read counter).
5. `the_system_prompt_names_the_tools_and_is_6_3_without_them`: no help
   docs -> byte-identical to 6.3's `compact_system_prompt()` (golden
   string in the test); with two -> the tools line, the same text on two
   turns.
6. `a_missing_doc_is_counted_not_fatal`: the corpus builds, the status
   summary says `(1 missing)`.
7. `help_docs_reach_the_turn_off_the_lock`: an `App` test with a
   retrieved echo agent and a fixture tool: the turn's excerpts include
   the tool's chunk; no file I/O under the chat lock (the read happens
   on the prepare worker - assert via the slot's read counter after
   `tick` with the worker gated).
8. The 6.3 tests (`help_corpus::tests`, `app_local_chat_tests`,
   `prompt_tests::copilot_prompt_is_unchanged`, `slm_cmd::tests`) pass
   unchanged.
9. Gate: `cargo test --workspace`, `cargo build -p kludge-core`, `cargo
   check -p kludge-core --no-default-features`, zero warnings dev and
   release.

No test reads `~/source`, `~/.kludge` or the network; fixtures are temp
dirs.

## Measurement

On the home Mac with the three real tools configured (paths under
`~/source/rust/{plyterm,qute,aerospace}`), Llama v2, budget 700:

- corpus size: chunks added per tool, the index build time (embedding
  the new chunks once), the cached vectors' size, RSS growth (bar: under
  +10 MB more than 6.3's +7.7 MB);
- `slm bench --set chat` over kludge's 40: first text p50 still under
  2 s and within 0.1 s of 6.3's 1.08 s (the tools must not slow kludge
  answers);
- `slm eval --set chat --items docs/slm/tools-eval.jsonl --no-rate`:
  first text p50 under 2 s; the drafts rated afterwards (bar for the
  owner to judge at work: 80% 2s + 3s, as kludge chat);
- noise: as 6.3 (aalpaca's resident models named, nothing generating).

## Builder brief

Implement `docs/plans/help-other-tools.md` (Design 1-7) in kludge. Work
in your worktree; don't commit.

- Read first: root `CLAUDE.md`, `crates/kludge-core/CLAUDE.md` (sections
  "The chat's help corpus" and "The local model"), `help_corpus.rs` and
  its tests, `chat.rs`'s `prepare_turn` / `sync_config`, kludge-config's
  `ChatConfig` and `DEFAULT_TOML`, `slm_cmd/sets.rs`, `eval_chat.rs`.
- Constraints: no new crate; no file I/O under the chat lock or on the
  session thread (only on the prepare worker / the slm process); no
  `include_str!` of another repo; with no `[[chat.help_docs]]` every
  6.3 behaviour and prompt is byte-identical; `.lock()` on shared state
  via `unwrap_or_else(|e| e.into_inner())`; tests use temp dirs only,
  never wait on the clock (gate workers on channels), never touch
  `~/.kludge`, `~/source` or the network; ASCII-only literals.
- Tests: the nine in "Tests that must pass".
- Gate: `cargo test --workspace`, `cargo build -p kludge-core`, `cargo
  check -p kludge-core --no-default-features`, and zero warnings
  (`cargo build --workspace --all-targets 2>&1 | grep '^warning: ' |
  grep -Evc 'linker stderr|generated [0-9]+ warning'` prints 0, dev and
  `--release`). Never `cargo fmt --all`; never `git stash` / `checkout
  --` / `restore` / `reset --hard`.
- Docs: `docs/guides/local-model.md` section 4 (the table, the
  description, what Copilot does not get), `docs/guides/chat.md`,
  `crates/kludge-core/CLAUDE.md`, CHANGELOG `[Unreleased]`. Don't bump
  the version. If `docs/slm/tools-eval.jsonl` is not in your tree, make
  the parse test skip a missing file only for that set.
- Report: files changed; each test's name and result; the gate counts
  and warnings; anything unverified.
