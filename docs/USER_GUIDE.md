# Hoarder — User Guide

A quick tour of every keybind, setting, and flow.

## The popup

The popup is a small flat panel pinned to the top-right of your primary
screen: a search field, a `clips · secrets` tab switch, and a list. That's
all. There is no header, no toolbar and no per-row decoration.

- **Clips** tab — pinned items first, marked with a thin blue bar on the
  left, then a hairline, then the clipboard history newest-first. Each
  row is one line of the text; newlines collapse to spaces and long text
  is cut with an ellipsis (hover for the first 200 characters).
- **Secrets** tab — one line per saved secret showing its label. The
  value stays in the keychain until you paste it.

`Tab` (or clicking the tab name) switches between the two. A dim `paused`
appears next to the tabs while capture is paused. The slot hotkeys
`⌘⇧1`–`⌘⇧9` still work but are not displayed: slot 1 is the first row of
pinned-then-recent, and secrets follow after those.

## Keybinds

### Global (work anywhere on the system)

| Key             | Action                                                                  |
| --------------- | ----------------------------------------------------------------------- |
| `Cmd+Shift+V`   | Toggle the popup (rebindable in Settings)                               |
| `Cmd+Shift+1..9`| Paste history/permanent/secret slot N directly, no UI                   |

### Inside the popup (input focused)

| Key             | Action                                                                  |
| --------------- | ----------------------------------------------------------------------- |
| Type text       | Filter the list (case-insensitive substring on item text / secret label)|
| `↑` / `↓`       | Move selection within the filtered list                                 |
| `Enter`         | Paste the highlighted item (fetches from keychain if it's a secret)     |
| `Esc`           | Hide the popup                                                          |
| `Tab` / `⇧Tab`  | Switch between the Clips and Secrets tabs                               |
| `Cmd+P`         | Pin / unpin the highlighted clip                                        |
| `Cmd+E`         | Convert the highlighted clip into a Secret (enter Save-Secret mode)     |
| `Cmd+Backspace` | Delete the highlighted secret (also `Cmd+Forward-Delete`)               |
| `Cmd+,`         | Switch popup to Settings view                                           |

### Save-Secret mode (after `Cmd+E`)

| Key       | Action                                |
| --------- | ------------------------------------- |
| Type text | The label for the new secret          |
| `Enter`   | Commit — move into keychain & persist |
| `Esc`     | Cancel — back to search mode          |

### Tray icon

- **Left-click** toggles the popup
- **Right-click** opens the menu: `Quit Hoarder` (show / settings live on
  the hotkeys above and `⌘,`)

## Sections explained

### Recent (FIFO history)

Every plain-text clipboard copy is captured here, newest at top. The cap is
configurable (`history_size`, default 100, max 1000). When the cap is
exceeded the oldest unpinned item is evicted.

Copying text that is already in Recent moves that item back to the top
(same id, fresh timestamp) rather than adding a duplicate. Copying text
that matches a Pinned item leaves Recent alone. Copies larger than **Max
item size** (default 1 MiB) are skipped entirely.

Items are persisted to `~/.hoarder/history.json` (encrypted with
XChaCha20-Poly1305) unless **Persist history across restarts** is turned
off in Settings.

### Pinned

Highlight any clip and press `Cmd+P` to pin it: it moves to the top block
of the Clips tab with a blue bar on its left. Pinned items live in
`permanent.json` (also encrypted) and never get evicted by FIFO. `Cmd+P`
on a pinned row un-pins it (moves back to the front of Recent).

### Secrets

Highlight a clip and press `Cmd+E` to convert it into a Secret. The search
field becomes a name field (`Name this secret, then ⏎`); type a label and
press `Enter`. The secret then shows up on the Secrets tab. The value is removed from the encrypted JSON files and stored in
the **macOS Keychain** under service `Hoarder`, keyed by the entry id.
Only metadata (id + label + timestamp) lives in `secrets.json`.

Pasting a Secret (press `Enter` or use the slot hotkey) fetches the value
from the keychain on demand and synthesizes `Cmd+V` into the previously
focused app.

`Cmd+Backspace` (or `Cmd+Forward-Delete`) on a highlighted Secret removes
both the keychain entry and the metadata.

## Settings (in-popup, `Cmd+,`)

### Appearance

- **Follow system theme** — on by default. Uses CSS
  `prefers-color-scheme` so the popup tracks macOS Light/Dark mode in
  real time.
- **Background** / **Text color** — only shown when "Follow system theme"
  is off. Accept any CSS color string (`rgba(...)`, `#hex`, named).

### Layout

- **Width (px)** / **Height (px)** — popup size. Applied live; commit a
  typed number with Enter or by clicking away.
- **Top margin** / **Right margin** — distance from the screen edges.
  Applied on the next popup show.

### Capture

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

- **Launch at login** — uses the `auto-launch` crate. Toggling triggers an
  immediate enable/disable; on macOS Sequoia+ you'll see a one-time
  permission prompt the first time.

### Keybinds

- **Toggle popup** — change the global hotkey. **Restart required** to
  apply. Format is `global-hotkey`'s accelerator syntax: modifiers joined
  by `+`, ending with the key — e.g. `CmdOrCtrl+Shift+V`, `Alt+Space`,
  `Super+P`. `CmdOrCtrl` resolves to Cmd on macOS and Ctrl elsewhere.

## Privacy & security

- **History on disk is encrypted.** XChaCha20-Poly1305 with a fresh
  24-byte random nonce per file write. Key is 32 random bytes in
  `~/.hoarder/.key` (mode `0600`).
- **Secret values never touch disk in plaintext.** They live in the
  macOS Keychain, fetched on demand.
- **Sensitive clipboard payloads are skipped at the source.** Password
  managers tag their clipboard items with community UTIs; Hoarder
  respects them before the text ever enters memory.
- **Manually-typed passwords**, however, look like regular text to the
  clipboard. Either pause capture before copying them, or use `Cmd+E` to
  immediately move the item from history into the keychain.

If you delete `~/.hoarder/.key`, the encrypted files become unreadable.
The app handles this gracefully by treating them as empty and starting
fresh.

## Troubleshooting

**Pasting goes into the terminal that launched Hoarder, not where my cursor
is.** Hoarder snapshots the frontmost app before stealing focus and
re-activates it before synthesizing `Cmd+V`. If you still see this, it's
usually that the source app is no longer the frontmost — Hoarder uses
macOS's `NSWorkspace.frontmostApplication` at the moment you press the
hotkey.

**The popup opens but arrow keys / Enter do nothing.** The search input
needs to be focused. Hoarder re-focuses it on every show via
`requestAnimationFrame + setTimeout` chains, but some macOS focus glitches
can still confuse it — click once on the input to force focus.

**My toggle hotkey doesn't work after changing it.** Restart Hoarder. The
hotkey is registered once at startup; the new string takes effect on the
next launch.

**The synthesized `Cmd+V` doesn't paste.** Grant Accessibility permission
in System Settings → Privacy & Security → Accessibility. Until granted,
Hoarder still writes the item to the clipboard — you can manually press
`Cmd+V`. If it stopped working right after an upgrade, the build was not
signed with the stable local certificate (`HOARDER_SKIP_CODESIGN=1`, or the
cert creation failed): toggle Hoarder off and on in that Accessibility
list.

**`hoarder` exits immediately with "another instance is already running".**
That's the single-instance lock (`~/.hoarder/hoarder.lock`). Use the one
that's running (⌘⇧V), or quit it first with ⌘⇧Q.

**A Keychain prompt appears when pasting a Secret after upgrading.** The
secret was saved by an earlier build with a different code identity. Click
*Always Allow* once; builds installed via `scripts/install.sh` share one
identity from then on.
