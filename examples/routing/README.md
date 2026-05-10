# Routing samples

How prompts get sent to agents. Lives inside `~/.kludge/config.toml`
under `[router]` + `[router.embeddings]` + `[routes]`.

Three modes shown here, each in its own file. Pick one and paste it
into your config (replacing the existing `[router]` / `[routes]`
sections), then `!reload` in the chat pane.

| File                                                           | Mode                       | When to use                                                  |
| -------------------------------------------------------------- | -------------------------- | ------------------------------------------------------------ |
| [`rules-mode.toml`](rules-mode.toml)                           | `[router] mode = "rules"`  | Predictable: regex-style patterns map prompts → agent lists  |
| [`embeddings-mode.toml`](embeddings-mode.toml)                 | `[router] mode = "embeddings"` | Smart: prompt is embedded via Ollama and cosine-matched against agent descriptions |
| [`tab-aware.toml`](tab-aware.toml)                             | `[router] mode = "rules"`  | Routes that fire on the active tab + attachment extension    |

## Inspect what the router decided

Above each turn in the transcript, kludge prints a one-line note:

```
router ▸ claude (tab:files,ext:rs)
router ▸ aider, claude (broadcast · embeddings · claude=0.78, aider=0.61)
router ▸ echo (no rule matched · fallback)
```

That's the easiest way to confirm a routing change actually took
effect.

## Per-session overrides

You don't have to commit to a config change to try something:

| Command            | Effect                                        |
| ------------------ | --------------------------------------------- |
| `!route <name>`    | Pin every prompt to one agent                 |
| `!route auto`      | Revert to config-driven routing               |
| `!broadcast`       | Toggle one-shot fan-out for the next prompt   |
| `!strategy vote`   | Set merge strategy (`first-good`/`vote`/`none`) |

## Field reference

`[router]`:

| Key       | Type   | Default   | Notes                                                |
| --------- | ------ | --------- | ---------------------------------------------------- |
| `mode`    | string | `"rules"` | `"rules"` · `"embeddings"`                           |
| `fallback`| string | `"echo"`  | Agent to use on timeout / no-match. Must exist in `[[agents]]`. |

`[router.embeddings]` (only used when `mode = "embeddings"`):

| Key          | Type   | Default                    | Notes                                       |
| ------------ | ------ | -------------------------- | ------------------------------------------- |
| `endpoint`   | string | `"http://localhost:11434"` | Ollama HTTP endpoint                        |
| `model`      | string | `"nomic-embed-text"`       | Must be pulled in Ollama                    |
| `timeout_ms` | int    | `1500`                     | On miss → fall back to rules                |
| `top_k`      | int    | `1`                        | How many agents to pick per turn            |

`[routes]` (only used when `mode = "rules"`):

Each entry is `<rule key> = [agent names...]`. Rule keys are
comma-separated `<kind>:<value>` conditions — **all** must match. The
first matching rule wins. Conditions:

| Condition         | Matches when…                                              |
| ----------------- | ---------------------------------------------------------- |
| `tab:<name>`      | active tab's `ChatContext.kind` equals `name` (`files`, `http`, `git`, `editor`) |
| `ext:<ext>`       | any attachment file's extension equals `ext`               |
| `contains:<word>` | prompt (lowercased) contains `word`                        |
| `role:<name>`     | reserved tag-only condition (always matches today)         |

Full reference: [`docs/guides/config.md`](../../docs/guides/config.md)
and [`docs/guides/chat.md`](../../docs/guides/chat.md).
