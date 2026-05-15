# Changelog

All notable changes to kludge will land here. Following [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/) loosely; versions
follow [SemVer](https://semver.org/spec/v2.0.0.html).

## [1.0.0] — 2026-05-15

First proper release. The terminal workbench is feature-complete
across its v1 surface: file explorer, HTTP client, modal editor with
LSP + DAP, lazygit-flavored git tab, embedded DB browser,
markdown-with-images notes, the read-only Yoink vault viewer, the
Toonsmith runner, and the always-on chat agent that can drive any
tab.

### Tabs

- **Files** — yazi-style three-pane explorer (parent · current ·
  preview). Text / image / SVG previews; `f` and `/` fuzzy search;
  `Y` copies paths.
- **HTTP** — Bruno-style request builder: collections + envs in the
  sidebar; method / URL / params / headers / body / auth / scripts
  tabs; response pane with status / headers / cookies / logs.
  Multi-slot via swap-on-switch; `Y` / `y{h,p,q,y}` yank URL or
  pieces.
- **Editor** — vim-modal text editor (edtui) with syntect
  highlighting. LSP completion / hover / go-to-def / diagnostics /
  code actions / signature help. DAP step-debug (breakpoints,
  multi-thread, multi-session via vscode-js-debug parent/child).
  Splits, multiple buffers, workspaces.
- **Git** — repos discovered under `[git] repos`, with empty-`.git`
  directories filtered out. Branches / Status / Log / colored Diff
  pane with folding. Hunk-level stage/unstage. Stash management,
  blame popup (`gb`), conflict resolve (`M`), interactive rebase
  (`I`), full `gh` PR flow including review threads + replies
  (`t` / `r`).
- **DB** — embedded LanceDB browser plus vector search over the
  coder index.
- **Notes** — markdown notes with front-matter (title / tags /
  pinned / category). Vector search via the shared embedder.
  Per-note image attachments stored in a sibling `notes/images` KV
  table; rendered inline at the position the markdown declares
  (`![alt](kludge://image/<id>)`). Category filter via `C`; bulk
  export via `E`.
- **Yoink** — read-only viewer over the yoink password vault
  (master-password unlock, grouped browse + search, tap to copy).
  Compile with `tab-yoink` (default on).
- **Toonsmith** — viewer over the toonsmith agent store + remote-
  control runner via the desktop API. `tab-toonsmith` (default on).

### Chat agent

- ACP, ollama, echo, copilot, aider, claude — pluggable backends
  via `[[agents]]`.
- Routing: rules / embeddings / role-aware tiebreak.
- `@`-picker for ad-hoc context attachments; `~` system / process
  monitor popup.
- `!agent <utterance>` coding-agent loop: decompose → confirm →
  per-step generate → apply → test → review.
- Multi-hop retrieval (mines symbols from first hits, re-embeds,
  merges) — wired into the `!agent` paths.
- Resumable runs — checkpoints written between steps; `!resume`
  rebuilds from the last checkpoint after a restart.
- AST-based lints for Rust via `syn` (`rust/unwrap-call`,
  `rust/panic-macro`).
- Step-DAG analysis for parallelism-eligible groups (`!plan-deps`
  + plan-render annotations).

### Install

- `./scripts/install.sh` builds the release binary, installs to
  `~/.local/bin/kludge`, and seeds `~/.kludge/` with
  `config.toml` (preserved if already present) plus reference
  `agents.example/`, `routing.example/`, and `rules.example/`
  directories. Re-running is safe — live config is left alone.
- New `kludge --version` / `-V` prints the binary's release
  version.
