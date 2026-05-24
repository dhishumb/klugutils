# kludge-tab-yoink — read-only password vault viewer

Addon tab over the cross-repo `yoink` password vault. Read-only by
design: kludge never writes the vault — edits happen exclusively in
the standalone yoink TUI binary. Compile gate `tab-yoink`
(default-on); hide per-user with `[yoink] enabled = false` in
`~/.kludge/config.toml`.

## Why read-only

The vault format + master-password derivation live in the yoink
repo; pulling write paths into kludge would mean tracking two
copies of the crypto and re-validating both on every yoink
release. The read path is a stable subset (decrypt, walk the
group tree, surface entries) — kludge gets the browse-and-copy
ergonomics without the maintenance tax.

## Flow

1. On first focus, prompt for the master password (modal — captures
   input).
2. Decrypt the vault into memory; group tree on the left, entry
   detail on the right.
3. `Enter` / `c` copies the focused field (username / password /
   note) to the system clipboard via `arboard`.
4. `/` opens substring filter against entry titles.

## Keys

| Key       | Action                                         |
| --------- | ---------------------------------------------- |
| `j` / `k` | Move cursor in the entry list                  |
| `h` / `l` | Move between group tree and detail pane        |
| `/`       | Filter prompt (substring on title)             |
| `c` / `⏎` | Copy focused field to clipboard                |
| `R`       | Re-prompt master password + reload vault       |

## Implementation notes

- Decrypted state lives in memory for the lifetime of the tab —
  switching tabs keeps it loaded so re-focusing is instant. Clear
  by re-locking with `R`.
- `Tab::captures_input` returns `true` while the password prompt
  is open so global keys don't eat the typed chars.
- Depends on the cross-repo `yoink-core` (path dep) for the
  vault format + crypto. Pin the path in `Cargo.toml` to whatever
  sibling checkout the user has.
