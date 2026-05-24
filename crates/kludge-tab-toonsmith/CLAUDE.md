# kludge-tab-toonsmith — toonsmith agent store viewer + runner

Addon tab pairing a **read viewer** over the cross-repo toonsmith
agent store (redb at `~/.toonsmith/store.redb`) with a **remote-
control runner** that talks to the toonsmith desktop API. Compile
gate `tab-toonsmith` (default-on); hide per-user with
`[toonsmith] enabled = false`.

## Layout

- **Left pane** — list of agents from `toonsmith-storage-redb`.
- **Right pane** — detail of the focused agent (name, description,
  prompt, tool list, recent runs).
- **Footer** — remote-control row: `s` starts a run via
  `toonsmith-api-client::start_run`, `Enter` opens the run output
  pane.

## Cross-repo deps

| Crate                        | Purpose                          |
| ---------------------------- | -------------------------------- |
| `toonsmith-schema`           | Row types (Agent, Run, …)        |
| `toonsmith-storage-redb`     | Read-side opener for the store   |
| `toonsmith-contracts`        | Wire types for the desktop API   |
| `toonsmith-api-client`       | Thin reqwest-based client        |

Path deps to sibling checkouts (`../../../toonsmith/crates/...`);
relative paths assume the standard layout
`~/source/rust/{kludge,toonsmith}/`.

## Read-only on the store

kludge never writes the redb file. Edits happen in the standalone
toonsmith desktop app (which also serves the API kludge calls
into for runs). The viewer just opens the store in read-mode and
re-snapshots on tab focus.

## Config

```toml
[toonsmith]
enabled   = true                        # default
store     = "~/.toonsmith/store.redb"   # default
api_url   = "http://localhost:7281"     # default — desktop API listens here
```

## Keys

| Key       | Action                                         |
| --------- | ---------------------------------------------- |
| `j` / `k` | Move cursor in the agent list                  |
| `h` / `l` | Move between list and detail pane              |
| `s`       | Start a run for the focused agent (POSTs API)  |
| `R`       | Reload the store from disk                     |

## When the desktop API is unreachable

kludge surfaces a single status line ("toonsmith API not
reachable at $api_url"). The viewer half stays functional —
browsing the local store doesn't need the API.
