# Examples — sample configs for every knob

Drop-in samples for everything you can configure in kludge. The
install script (`./scripts/install.sh`) seeds copies of all of these
into `~/.kludge/*.example/` so they sit next to your live config and
you can read them without leaving the shell.

## What's here

| Path                                                  | What it covers                                                            | Goes into                                  |
| ----------------------------------------------------- | ------------------------------------------------------------------------- | ------------------------------------------ |
| [`config.default.toml`](config.default.toml)          | Whole-app config — chat, router, coder, git, editor                       | `~/.kludge/config.toml`                    |
| [`agents/`](agents/)                                  | Chat-agent definitions: echo, ACP, ollama-local, broadcast, coder-loop    | `[[agents]]` blocks in `config.toml`       |
| [`rules/`](rules/)                                    | Coder-loop rules: free-form guidance + machine-checkable lints            | `~/.kludge/rules.toml` and `<repo>/.kludge/rules.toml` |
| [`routing/`](routing/)                                | Router config: rules vs embeddings, per-tab + per-extension routes        | `[router]`/`[routes]` sections in `config.toml` |

## Suggested play-around order

1. **Get a baseline working.**
   ```sh
   ./scripts/install.sh
   kludge
   ```
   The bundled `echo` agent will respond to chat. Press `?` for the
   keymap, `1`–`4` to flip between tabs.

2. **Wire one real agent.** Pick one from `agents/` — `acp-agent.toml`
   is the most generic. Drop the `[[agents]]` block into
   `~/.kludge/config.toml`, set the `command` to a binary that's on
   your PATH, then in chat:
   ```
   !reload
   !agents
   !route <name>
   ```
   Press `?` for the keymap, `1`–`5` to flip between tabs (the fifth is
   the DB browser, useful for seeing what kludge has persisted).

3. **Try a routing strategy.** Replace the `[router]` + `[routes]`
   sections of your config with a snippet from `routing/`. `!reload`
   and watch the `router ▸ ...` line above each turn change.

4. **Set up the coder loop.** Copy `agents/coder-loop.toml` into your
   config (it adds three agents + the `[coder.roles]` mapping). Then:
   ```
   ollama serve &
   ollama pull nomic-embed-text
   # in chat:
   !reload
   !index
   !agent <something to do>
   ```

5. **Add lint rules.** Copy `rules/rules.user.example.toml` to
   `~/.kludge/rules.toml` and/or `rules/rules.project.example.toml`
   to `<repo>/.kludge/rules.toml`. In chat:
   ```
   !rules                    # show the merged active set
   !lint src/main.rs         # try a lint without running !agent
   ```

6. **Inspect what got persisted.** Hit **`5`** to open the DB tab.
   Read-only sled browser — three columns (Trees / Entries / Detail).
   After `!index` you'll see `coder/index/{chunks,meta,hnsw}` populated.
   Press **`v`** for inline vector search; `Enter` on a hit jumps to
   the file in the Editor tab.

## Reload, don't restart

Almost everything is picked up by `!reload` in the chat pane:

- `~/.kludge/config.toml` (chat / router / agents / coder / git / editor)
- `~/.kludge/rules.toml` and `<repo>/.kludge/rules.toml`

Things that **do** need a restart:

- The `[editor] leader` setting (intercepted at startup)
- New language-server registrations (those live in source today)

## Where the live state lives

| Path                              | Created by                              |
| --------------------------------- | --------------------------------------- |
| `~/.kludge/config.toml`           | `scripts/install.sh` (or auto on first run with defaults) |
| `~/.kludge/rules.toml`            | You (copy from `examples/rules/`)       |
| `<repo>/.kludge/rules.toml`       | You (copy from `examples/rules/`)       |
| `~/.kludge/db/`                   | Auto-created on first run               |
| `~/.kludge/agents.example/`       | `scripts/install.sh`                    |
| `~/.kludge/rules.example/`        | `scripts/install.sh`                    |
| `~/.kludge/routing.example/`      | `scripts/install.sh`                    |

The `*.example/` directories are reference-only — kludge never reads
them. Re-running `scripts/install.sh` rewrites them so you always have
the latest samples next to your config.
