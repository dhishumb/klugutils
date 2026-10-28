# Example scripts

Each registers commands in a running Ermine over RPC (`docs/RPC.md`) and keeps serving
them until it exits; start them from `startup = [...]` in `config.toml` or by hand.

| Script | Language | Commands |
|---|---|---|
| `python/tab_search.py` | Python | `:tab-search [text]` (bound to `,/`; searches every pane), `:tab-dedupe` |
| `python/pass_fill.py` | Python | `:pass [-u]`: fill the login form from `pass` (qute-pass, the RPC way) |
| `node/reader.js` | Node | `:reader [-p]` (bound to `,r`): the page's main text in a clean tab, or with `-p` in a pane beside it; `:summarize` with Claude (`ANTHROPIC_API_KEY`) |
| `rust/` | Rust | `:tab-sort`, `:tab-count` (`cargo build -p ermine-example-tabs`) |

The Python and Node ones find the SDK next to them in the repository (`sdks/`), or set
`ERMINE_SDK` to where it lives.

```toml
# ~/.ermine/config.toml
startup = [
  "python3 ~/src/ermine/examples/python/tab_search.py",
  "node ~/src/ermine/examples/node/reader.js",
]
```
