# Hoarder — User Guide

A quick tour of every keybind, setting, and flow.

## The popup

The popup is a small flat panel at the top-right of **the screen your
mouse cursor is on**: a search field, a `clips · pinned · secrets` tab
switch, and a list. That's all. There is no header, no toolbar and no
per-row decoration.

- **Clips** tab — the clipboard history, newest first. Each row is one
  line of the text; newlines collapse to spaces and long text is cut with
  an ellipsis.
- **Pinned** tab — clips you pinned with `Ctrl+p`. They never get evicted
  and survive restarts.
- **Secrets** tab — one line per saved secret showing its label. The
  value stays in the keychain until you paste it.

`Tab` / `⇧Tab` (or clicking a tab name) cycles through the three. A dim
`paused` appears next to the tabs while capture is paused. The slot
hotkeys `⌃⇧1`–`⌃⇧9` still work but are not displayed: slot 1 is the first
pinned item, then recent clips, then secrets.

Clicking a row selects it, the same as `Enter`. Clicking anywhere outside
the popup hides it.

Hoarder uses Control as its leader on every platform, so nothing here
changes on Windows; macOS just draws it as `⌃`.

## Selecting and pasting

`Enter` or a click puts the item on the clipboard, closes the popup and
hands focus back to the app you came from. Press `⌘v` (`Ctrl+v` on
Windows) there to paste. The slot hotkeys do the same without opening the
popup.

If you prefer one motion, turn on **Settings → Paste → "Paste on
select"**: Hoarder then also sends the paste keystroke. On macOS that
needs Accessibility permission; the popup shows a banner (click it to
open the right Settings pane) until the grant is in place.

## Keybinds

### Global (work anywhere on the system)

| Key             | Action                                                                  |
| --------------- | ----------------------------------------------------------------------- |
| `Ctrl+Shift+c`   | Copy in the current app (sends ⌘c / Ctrl+c for you), so the whole flow stays on Control |
| `Ctrl+Shift+v`   | Toggle the popup (rebindable in Settings)                               |
| `Ctrl+Shift+1..9`| Copy slot N to the clipboard, no UI (bound item, else positional)      |

### Inside the popup (input focused)

| Key             | Action                                                                  |
| --------------- | ----------------------------------------------------------------------- |
| Type text       | Filter the list (case-insensitive substring on item text / secret label)|
| `↑` / `↓`       | Move selection within the filtered list                                 |
| `Enter`         | Select the highlighted item: copy it, return to your app (⌘v pastes)   |
| `Esc`           | Hide the popup                                                          |
| `Tab` / `⇧Tab`  | Cycle through the Clips, Pinned and Secrets tabs                        |
| `Ctrl+p`         | Pin / unpin the highlighted clip                                        |
| `Ctrl+l`         | Name the highlighted clip / pinned item (rename a secret)               |
| `Ctrl+1`..`Ctrl+9`| Bind the highlighted pinned item or secret to slot N (`Ctrl+Shift+N`)    |
| `Ctrl+e`         | Convert the highlighted clip into a Secret (enter Save-Secret mode)     |
| `Ctrl+Backspace` | Delete the highlighted clip, pinned item or secret (also `Ctrl+Forward-Delete`) |
| `Ctrl+,`         | Switch popup to Settings view                                           |

### Naming (after `Ctrl+l`)

| Key       | Action                                                   |
| --------- | -------------------------------------------------------- |
| Type text | The new name (shown before the preview, searchable)      |
| `Enter`   | Save. An empty name removes the name from a clip         |
| `Esc`     | Cancel                                                   |

### Slot hotkeys

`Ctrl+Shift+1`–`Ctrl+Shift+9` select a slot without opening the popup
(copy it; with "Paste on select" also paste it). By default
slot 1 is the first pinned item (in the order the Pinned tab shows them,
newest copy first), then recent clips, then secrets. To make
a slot always mean one specific item, highlight it in the Pinned or
Secrets tab and press `Ctrl+N`: the row gets a `⌃⇧N` badge and that key is
taken away from whatever had it. Press `Ctrl+N` again on the same item to
unbind. On the Clips tab `Ctrl+N` pins the clip first.

### Save-Secret mode (after `Ctrl+e`)

| Key       | Action                                |
| --------- | ------------------------------------- |
| Type text | The label for the new secret          |
| `Enter`   | Commit — move into keychain & persist |
| `Esc`     | Cancel — back to search mode          |

### Tray icon

- **Left-click** toggles the popup
- **Right-click** opens the menu: `Show Hoarder`, `Settings…`,
  `Quit Hoarder`

## Command line

The `hoarder` binary is also a client for the running Hoarder. It talks
to it over `~/.hoarder/hoarder.sock` (owner-only); it never reads the
store files itself. If Hoarder is not running every command says
`daemon not running; start it with hoarder daemon` and exits 1.

| Command | What it does |
| --- | --- |
| `hoarder copy` | Store stdin as text and put it on the clipboard (like `pbcopy`). |
| `hoarder copy --image` | Store stdin (PNG bytes) as an image. |
| `hoarder copy FILE...` | Store the files (as absolute paths) — pasting into Finder copies them. |
| `hoarder copy --image FILE.png` | Store the image in `FILE.png`. |
| `echo hi \| hoarder` | No subcommand with something piped in: same as `hoarder copy`. |
| `hoarder paste [-n N]` | Print item N (0 = newest): text as-is, an image as PNG bytes, files one path per line. |
| `hoarder paste --image > out.png` | The newest image (with `-n N`: fail unless item N is an image). |
| `hoarder paste -n N --clipboard` | Put item N on the clipboard instead of printing it (it moves to the top). |
| `hoarder ls [-n N]` | One line per item: `index  kind  age  preview`, newest first. |
| `hoarder rm N` | Remove item N (and its image file). |
| `hoarder pin N` | Pin or unpin item N. |
| `hoarder clear` | Remove every unpinned item. Pinned items and secrets stay. |
| `hoarder show` | Open the popup. |
| `hoarder status` | `running`, pid, uptime, item / pinned / secret counts, hotkeys, version. |
| `hoarder daemon` | Run Hoarder itself (what the login item and Finder start). |

Item numbers are positions in the list `hoarder ls` prints, which holds
pinned and unpinned items newest first. Secrets are never reachable from
the command line. Kinds: `¶` text, `▣` image, `▤` files. A wrong option
prints the usage and exits 2; any other failure exits 1.

`hoarder` with no arguments and nothing piped in starts Hoarder, as
before. A `hoarder copy` is recorded even while capture is paused (you
asked for it explicitly), and is not recorded a second time when it
lands on the clipboard. The command line is macOS-only for now.

## Sections explained

### Recent (FIFO history)

Every clipboard copy is captured here, newest at top: copied files
(`▤`, kept as their paths) win over an image (`▣`, kept as PNG), which
wins over text (`¶`), so copying a file in Finder records the file, not
its icon or name. Image rows show a small thumbnail; file rows show the
file names. The search box matches text, names and file names. The cap
is configurable (`history_size`, default 100, max 1000) and counts
unpinned items only; when it is exceeded the oldest unpinned item is
evicted (an image's file with it).

Copying something that is already in Recent moves that item back to the
top (same id, fresh timestamp) rather than adding a duplicate — the same
text, the same image bytes, or the same list of files. Copying something
that matches a Pinned item leaves Recent alone. Text larger than **Max
item size** (default 1 MiB) and images whose PNG is larger than
`max_image_bytes` in `config.json` (default 20 MiB) are skipped.

Selecting an image pastes the image; selecting files pastes file
references (into Finder: a copy of the files). Only text can become a
Secret.

Items are persisted to `~/.hoarder/items.json`, image bytes to
`~/.hoarder/blobs/<id>.png` (all encrypted with XChaCha20-Poly1305).
With **Persist history across restarts** off, only pinned items are
written to `items.json`.

### Pinned

Highlight any clip and press `Ctrl+p` (or run `hoarder pin N`) to pin
it: it moves from the Clips tab to the Pinned tab. Pinned items are
flagged in `items.json` and never get evicted by FIFO. `Ctrl+p` on a
pinned row un-pins it; it goes back to Clips at its place in the
newest-first order.

### Secrets

Highlight a clip and press `Ctrl+e` to convert it into a Secret. The search
field becomes a name field (`Name this secret, then ⏎`); type a label and
press `Enter`. The secret then shows up on the Secrets tab. The value is removed from the encrypted JSON files and stored in
the **macOS Keychain** under service `Hoarder`, keyed by the entry id.
Only metadata (id + label + timestamp) lives in `secrets.json`.

Pasting a Secret (press `Enter` or use the slot hotkey) fetches the value
from the keychain on demand and synthesizes `Cmd+v` into the previously
focused app.

`Ctrl+Backspace` (or `Ctrl+Forward-Delete`) on a highlighted Secret removes
both the keychain entry and the metadata.

## Settings (in-popup, `Ctrl+,`)

### Appearance

- **Follow system theme** — on by default. The popup tracks the OS
  Light/Dark mode in real time.
- **Background** / **Text color** — only shown when "Follow system theme"
  is off. Accept `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)`, `rgba(...)`
  or a basic color name (`white`, `black`, `transparent`).

### Layout

- **Width (px)** / **Height (px)** — popup size. Drag the number or
  double-click it to type. Applied live.
- **Top margin** / **Right margin** — distance from the screen edges.
  Applied on the next popup show.

### Capture

- **Trim surrounding line breaks** — on by default. Newlines at the very
  start or end of a copied item are dropped (a whole-line selection in a
  terminal otherwise pastes with an extra Enter). Lines inside the item
  are kept. Applied when capturing and again when you select an item, so
  clips recorded before this setting existed are cleaned too.
- **History size** — 1 to 1000. New cap is honored on the next capture.
- **Max item size (KB)** — 1 KB to 64 MB, default 1024 KB. Larger copies
  are not recorded (the clipboard itself is untouched). Together with
  History size this bounds how much memory Hoarder can hold. Lowering it
  also drops oversized items from the persisted history on the next
  launch.
- **Pause capture** — when on, the clipboard watcher discards everything.
  Existing history is preserved. A dim `paused` shows next to the tabs.
- **Persist history across restarts** — on by default. Turning off deletes
  `history.json` immediately and keeps future captures in memory only.
- **Skip password-manager copies** — on by default. Hoarder reads the
  pasteboard's UTI list and drops any payload tagged
  `org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`,
  `org.nspasteboard.AutoGeneratedType`,
  `com.agilebits.onepassword.concealed`, or `com.apple.is-sensitive`.

### Startup

- **Launch at login** — installs `~/Library/LaunchAgents/Hoarder.plist`
  and loads it with `launchctl`. launchd also restarts Hoarder within 5 s
  if it ever crashes. Quit (`Ctrl+Shift+q` or Settings → Quit) unloads it,
  so quitting really quits until the next login. macOS only; on macOS
  Sequoia+ you'll see a one-time background-item notice the first time.

### Keybinds

- **Toggle popup** — the global hotkey, default `Ctrl+Shift+v`. Format is
  `global-hotkey`'s accelerator syntax: modifiers joined by `+`, ending
  with the key — e.g. `CmdOrCtrl+Shift+v`, `CmdOrCtrl+Shift+v`, `Ctrl+Space`,
  `Super+P`. `CmdOrCtrl` resolves to Cmd on macOS and Ctrl elsewhere.
- **Copy** — default `Ctrl+Shift+c`. Hoarder sends the OS copy keystroke
  to the app you're in; plain `Ctrl+c` is deliberately not used because
  it is the interrupt key in terminals.
- **Slot modifier** — the modifier(s) in front of `1`–`9` for the slot
  hotkeys, default `Ctrl+Shift` (so `Ctrl+Shift+1` … `Ctrl+Shift+9`). `CmdOrCtrl+Shift` works too.
- **Quit** — default `Ctrl+Shift+q`.

All three are read at startup: **restart Hoarder** after changing them.

## Privacy & security

- **History on disk is encrypted.** XChaCha20-Poly1305 with a fresh
  24-byte random nonce per file write. Key is 32 random bytes in
  `~/.hoarder/.key` (mode `0600`).
- **Secret values never touch disk in plaintext.** They live in the OS
  keychain, fetched on demand.
- **Secrets don't stay on the system clipboard.** Saving one clears the
  clipboard if it still holds the value. Selecting one puts it on the
  clipboard for your `⌘v`, then restores whatever was there before (or
  clears it) after 30 s or as soon as you copy something else; with
  "Paste on select" that happens half a second after the paste. Hoarder
  does not record the secret while it passes through.
- **Sensitive clipboard payloads are skipped at the source.** Password
  managers tag their clipboard items with community UTIs; Hoarder
  respects them before the text ever enters memory.
- **Manually-typed passwords**, however, look like regular text to the
  clipboard. Either pause capture before copying them, or use `Ctrl+e` to
  immediately move the item from history into the keychain.

If you delete `~/.hoarder/.key`, the encrypted files become unreadable.
The app handles this gracefully by treating them as empty and starting
fresh.

## Troubleshooting

**Pasting goes into the terminal that launched Hoarder, not where my cursor
is.** Hoarder snapshots the frontmost app before stealing focus and
re-activates it before synthesizing `Cmd+v`. If you still see this, it's
usually that the source app is no longer the frontmost — Hoarder uses
macOS's `NSWorkspace.frontmostApplication` at the moment you press the
hotkey.

**The popup opens but arrow keys / Enter do nothing.** The search input
needs to be focused. Hoarder puts the focus there on every show and
whenever nothing else in the popup has it — click once on the field if
it ever gets lost.

**My toggle hotkey doesn't work after changing it.** Restart Hoarder. The
hotkey is registered once at startup; the new string takes effect on the
next launch.

**The synthesized `Cmd+v` doesn't paste** (the item lands on the clipboard,
but you have to press `Cmd+v` yourself). Hoarder lacks Accessibility
permission. The popup shows a banner while that is the case; click it (or
go to System Settings → Privacy & Security → Accessibility) and enable
Hoarder. The banner clears the next time the popup opens. If Hoarder is
already toggled on there and pastes still don't land, the entry is stale
(an earlier build signed differently, e.g. `HOARDER_SKIP_CODESIGN=1`):

```bash
tccutil reset Accessibility com.dhishumb.hoarder
```

then enable it again when the dialog appears. `~/.hoarder/hoarder.log`
(written when Hoarder is launched from Finder or the login item; each
line timestamped, kept across launches, rotated to `hoarder.log.1` past
1 MiB) says `accessibility: trusted` or `NOT trusted` at startup, and
records each paste attempt.

**`hoarder` exits immediately with "another instance is already running".**
That's the single-instance lock (`~/.hoarder/hoarder.lock`). Use the one
that's running (⌃⇧v), or quit it first with ⌃⇧q.

**A Keychain prompt appears when pasting a Secret after upgrading.** The
secret was saved by an earlier build with a different code identity. Click
*Always Allow* once; builds installed via `scripts/install.sh` share one
identity from then on.
