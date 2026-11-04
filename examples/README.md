# Example scripts

Each registers commands in a running Ermine over RPC (`docs/RPC.md`) and keeps serving
them until it exits; start them from `startup = [...]` in `config.toml` or by hand.

| Script | Language | Commands |
|---|---|---|
| `python/tab_search.py` | Python | `:tab-search [text]` (bound to `,/`; searches every pane), `:tab-dedupe` |
| `python/pass_fill.py` | Python | `:pass [-u]`: fill the login form from `pass` (qute-pass, the RPC way) |
| `node/reader.js` | Node | `:reader [-p]` (bound to `,r`): the page's main text in a clean tab, or with `-p` in a pane beside it; `:summarize` with Claude (`ANTHROPIC_API_KEY`) |
| `rust/` | Rust | `:tab-sort`, `:tab-count` (`cargo build -p ermine-example-tabs`) |

All four ship in Ermine's bundle: the scripts and the SDKs in `plugins/`
(`/Applications/Ermine.app/Contents/Resources/plugins` on macOS,
`~/.local/lib/ermine/plugins` on Linux), `ermine-example-tabs` next to the `ermine`
executable. The starter `config.toml` lists each one, commented out, with its installed
path; `~/.ermine/config.example.toml` has the same lines for a `config.toml` that is
older. To run one, uncomment its line:

```toml
# ~/.ermine/config.toml
startup = [
  "python3 /Applications/Ermine.app/Contents/Resources/plugins/python/tab_search.py",
  "node /Applications/Ermine.app/Contents/Resources/plugins/node/reader.js",
  "/Applications/Ermine.app/Contents/MacOS/ermine-example-tabs",
]
```

The Python and Node scripts find the SDK beside them: `../sdks/` in the bundle, `../../sdks/`
in the repository; `ERMINE_SDK` overrides both. From a source checkout:
`startup = ["python3 ~/src/ermine/examples/python/tab_search.py"]`.
