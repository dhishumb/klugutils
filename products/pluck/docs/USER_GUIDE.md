# Pluck — User Guide

Every key, setting and flow. Pluck has two faces on one history: the
**panel** (`Ctrl+Shift+v`) for picking an item and pasting it where you were,
and the **command line** (`pluck copy`, `pluck paste`, …) for scripts
and terminals. Both talk to the same background daemon, which launchd
keeps running. Since 3.4.0 the same panel is also a small **launcher**
(`Ctrl+Shift+Space`): a list of sources (Clipboard, Notes, Processes,
Tatami, Containers) to search and act on, and `pluck menu` turns it into
a dmenu for shell scripts.

## The panel

`Ctrl+Shift+v` (or `pluck show`) opens the panel **centred on the
screen your mouse cursor is on**, its top edge a third of the way down.
It has three parts:

- a **header** with the search field and the `TEXT · MEDIA · PINNED · SECRETS`
  tabs;
- the **list**, one row per item: the item's name if it has one, a
  one-line preview, a small thumbnail for images, and the slot hotkey if
  one is bound;
- a **footer** with the keys: `Enter paste  Ctrl+p pin  Ctrl+s secret  Ctrl+n name
  Ctrl+, settings  esc`.

The panel is as tall as the rows it shows: it shrinks while you type and
fewer items match, and grows up to **Panel rows** (Settings →
Appearance, default 8) before the list scrolls. Width is Settings →
Appearance → **Panel width** (default 640).

**Big lists** (3.32.0): "can you try it with s3 and other github loading
a lot of data? i think we should so lazy laods if possible and use search
to effectively show data". A list draws only the rows in view (the 15 or
so on screen), whatever it holds, so an S3 folder of 70,000 keys costs a
frame what 20 rows do. Typed text over a level of more than 5,000
entries (an S3 folder listed whole, a big repository's paths) is
filtered on a worker thread 60 ms after your last key: what showed stays
meanwhile, the footer says `searching 70,000…`, and a newer text stops
the one running. `Enter` acts on what is typed: a filter still waiting
is done there and then. Up to 5,000 entries filter at once. A frame of
50 ms or more is logged in `~/.pluck/pluck.log` as `slow frame`.

- **Text** tab — text items, newest first; pinned ones are marked with
  a dot. Each row is one line; newlines collapse to spaces and long text
  is cut with an ellipsis.
- **Media** tab — images and files (documents, folders), newest first,
  with a thumbnail for images and the file names for files. Pinned ones
  are marked the same way.
- **Pinned** tab — items you pinned with `Ctrl+p`. They never get
  evicted and survive restarts.
- **Secrets** tab — one line per saved secret showing its label. The
  value stays in the keychain until you paste it.

`Tab` / `Shift+Tab` (or clicking a tab name) cycles through the three. A dim
`paused` appears next to the tabs while capture is paused. Without an
explicit binding, slot 1 of the slot hotkeys `Ctrl+Shift+1`–`Ctrl+Shift+9` is the first
pinned item, then recent items, then secrets.

Clicking a row selects it, the same as `Enter`.

The panel stays open when you click somewhere else (3.22.1): a run in it
keeps going and stays on screen. `Esc` closes it (in a view opened from
another one, `Esc` goes back first), and so does `Ctrl+Shift+v`. When it
is open behind another app, `Ctrl+Shift+v` (or any Pluck hotkey) brings
it back where it is, as it was; clicking on it does too. A paste then
goes to the app you were in last. To get it out of the way without
closing anything, press `Ctrl+Shift+h`: the panel is tucked away with
everything kept (the view, a run still going, what you typed, a pending
`pluck menu`), and `Ctrl+Shift+h` again, from any app, or `Ctrl+Shift+v`
brings it back exactly as it was, on the screen under the mouse. A run
that ends while it is tucked away does not bring it back; its result
waits for you. Values shown with `Ctrl+e` are hidden again when the panel
is tucked away. Every view says so (3.50.0): `Ctrl+Shift+h tuck away`
sits in the footer's right corner, or in the header's right corner when
the view's own keys fill the footer, so it never pushes them out.

What is tucked is kept until you bring it back (3.25.3: "the tuck away
works great but when i bring it back its a new start i have lost what i
was tucking away"). Any other Pluck hotkey (the launcher, Browser, HTTP
…), `pluck show` or a menu opens its own view as usual, and what was
tucked waits beside it: a run keeps going and keeps all it prints. Every
view's footer then starts with `Ctrl+Shift+h back to <what>` (for
example `Ctrl+Shift+h back to HTTP run: kludge http send get-items`),
and `Ctrl+Shift+h` brings it back, in the panel or, after `Esc`, from
any app. Only what cannot wait goes as before: a pending `pluck menu` is
answered by the other view, and the Import curl or Edit and send form
closes (what is typed in it can hold a token); the view it was opened
from waits instead. `Ctrl+Shift+h` is taken from other apps only while
something is tucked; the rest of the time it is theirs. If another app
holds it, the footer says so once, and `Ctrl+Shift+v` still brings it
back.

The panel never gets tiled by tatami, yabai or AeroSpace: it declares
itself a floating window and stays above the tiles. Its window title is
`Pluck panel` if you want a window rule for it anyway (see the
README).

Every chord is written out as `Ctrl+`, `Shift+`, `Cmd+`, never as the
⌃ ⌘ ⇧ glyphs. Control is the leader inside the panel and for the global
keys; on macOS Cmd works inside the panel too, unlabelled.

## Selecting and pasting

`Enter` or a click closes the panel, hands focus back to the app you came
from and pastes the item there. The slot hotkeys do the same without
opening the panel.

On macOS the paste keystroke needs Accessibility permission. Until it is
granted, selecting puts the item on the clipboard and returns you to your
app, and the footer reads `Cmd+v to paste · click to enable Accessibility`:
press `Cmd+v` yourself, or click the footer to open the right System
Settings pane. The footer goes back to the key hints the next time the
panel opens after the grant.

If you'd rather always paste yourself, turn off **Settings → General →
"Paste on select"**.

## The launcher

`Ctrl+Shift+Space` (Settings → Hotkeys → **Show launcher**), or `pluck
menu` typed in a terminal, opens the panel one level up, on the **main
menu**. `Ctrl+Shift+p` (**Show processes**) skips it and opens Processes
directly; `Ctrl+Shift+n` (**New note**) opens the [note editor](#notes).

Since 3.22.0 ("i also think it would be a good time to maybe organize
the dmenu a little since it is getting big. we should also maybe rename
the items to more generic terms rather than products that i have") the
main menu is named by what each entry does, four of its rows groups;
3.35.0 adds **Passwords** after Notes (when `yoink` is found), so it is
eight rows, what the panel shows by default:

```
┌──────────────────────────────────────────────────────────┐
│ Search                                                   │
│ Clipboard      copy history                              │
│ Notes          quick notes                               │
│ Passwords      logins; Enter opens one                   │
│ Browser        tabs, panes, search the web               │
│ Code           repos, folders' git, search code, ask,   › │
│ Data & cloud   cloud storage, databases, HTTP requests  › │
│ Run            projects, containers, artifacts         › │
│ System         windows, processes, settings            › │
│ Enter open   Ctrl+, settings   Esc                       │
└──────────────────────────────────────────────────────────┘
```

| Group | Holds |
|---|---|
| Code | Repos (3.29.0: a GitHub repository without a clone, see [Repos](#repos)), Folders (Unreleased: your terminal tabs' folders and their git, see [Folders](#folders)), Search code (Kludge's `kg`), Ask, Knowledge notes (Kludge's notes), Open editor (Kludge in one of your terminal sessions) |
| Data & cloud | Cloud (S3, DynamoDB, Valkey, Vault, then Account: Profile, Login, Logout), Databases (Kludge's DB), HTTP |
| Run | Projects (Issei), Containers, Artifacts (Artifactory's trash can) |
| System | Windows (Tatami), Processes, Settings (`Ctrl+,`), Check tools (Kludge's check) |

A member shows only when its tool is installed (Search code, Ask,
Knowledge notes, Open editor, Cloud, Databases, HTTP and Check tools need
`kludge`; Projects `issei`; Containers Podman or Docker; Artifacts
`/usr/bin/curl`; Windows `tatami`), and a group with no member is not
listed. Browser is always there (without Ermine it searches in your
default browser), and so is Repos (without `gh` it says how to install
it), so Code always shows. Folders needs `git` (Homebrew's, or the
developer tools'). Labels are generic; the product shows in grey hints,
errors and version messages (`kludge cloud logout`, `needs Kludge
7.4.0`), where it says what to install.

- `Enter` or `Right` opens the highlighted entry or group; inside it the
  search field says where you are (`Search Cloud (local)`, `Search
  Projects`), and the footer gains `Left back`.
- `Left` (with an empty search field; otherwise it moves the cursor) or
  `Esc` goes back one level: an entry to its group, a group to the main
  menu, with where you came from highlighted; `Esc` at the main menu
  closes the panel.
- A source can have levels of its own (Kludge's menus): `Enter` or
  `Right` opens a group, `Left` or `Esc` goes back up one level and puts
  the highlight back where it was. See [Kludge](#kludge).
- The tab strip appears only for a source with sections: the Clipboard
  keeps `TEXT · MEDIA · PINNED · SECRETS`, Processes has none.
- **Typing at the main menu still searches everything**: the entries
  and groups whose name matches, then up to 20 matches from each source
  (the clipboard's TEXT tab, the notes, the processes, Tatami's windows,
  the containers, Kludge's notes, HTTP's requests), each after its
  source's name in grey. `Enter` acts on a match directly: a clip is
  pasted, a note opens in the editor, a process is sent SIGTERM, a
  window is focused, a container's shell opens.
- **The old names still work.** Each entry answers to the product names
  and obvious synonyms: `kludge` lists Code, Cloud and Databases, `issei`
  Projects, `tatami` Windows, `artifactory` Artifacts, `ermine` Browser,
  `aws` and `s3` Cloud, `db` and `sql` Databases; the word you typed shows
  grey after the entry (`Cloud · kludge`).
- **Two or more characters typed add a web search** at the end of the
  list: `Search Google: <what you typed>` (and one per engine you added,
  such as Confluence). `Enter` opens the results in a new tab of Ermine,
  `Shift+Enter` in a new pane, `Ctrl+Enter` private. See
  [Browser](#browser).
- The clipboard's `Ctrl+` keys (`Ctrl+p Ctrl+s Ctrl+n Ctrl+1–9 Ctrl+Backspace`) work only inside the
  Clipboard; `Ctrl+,` works everywhere.
- The first time 3.22.0 opens the main menu its footer says once: "The
  menu is grouped now: type to find anything, or Settings › Help for
  where things went."

### Jump keys (3.35.0)

"can each entry get a shortcut? ... it gets tedious sometimes to search"
(the user). On the main menu (or a group) with nothing typed, press
`Space`, or the launcher's key again (`Ctrl+Shift+Space` and, still
holding `Ctrl+Shift`, `Space` once more). The list becomes the jump keys,
each with its letter, and one letter opens that entry wherever it is:

```
b  Browser
g  Google search          Browser
w  Confluence search      Browser
k  Passwords
h  HTTP                   Data & cloud
d  DynamoDB               Data & cloud › Cloud
s  S3                     Data & cloud › Cloud
r  Valkey                 Data & cloud › Cloud
q  Databases              Data & cloud
a  Ask                    Code
c  Search code            Code
e  Open editor            Code
n  Notes
x  Containers             Run
p  Projects               Run
o  Processes              System
m  Windows                System
f  Artifacts              Run
y  Keys                   System
l  Folders                Code
```

- An entry whose tool is not found has no letter (no `kludge`: no h, d,
  s, r, q, a, c, e), and Confluence has one only once its search is set
  up (Settings › Browser).
- `g` and `w` open Browser with that engine's search first: type, then
  `Enter`.
- `Up`, `Down` and `Enter` work on the jump rows too; `Esc` leaves jump
  mode (the menu stays). A space after typed text is a plain space.
- The footer says so (3.47.0): with nothing typed, the menu's (and a
  group's) reads `Enter open  Space jump keys  Ctrl+, settings  Esc
  Ctrl+/ keys`; the `Space` hint goes once you type; in jump mode it
  reads `a letter opens it  Up Down Enter  Esc leave  Ctrl+/ keys`.
- Change a letter in Settings › Hotkeys › **Jump keys** (`jump_keys` in
  config.json), as `name=letter`, comma-separated: `dynamodb=y, s3=3`.
  A letter you give takes it from the entry that had it.

`Ctrl+Shift+v` and `pluck show` still open straight into the Clipboard,
with no root above it and no `Left back`: the everyday path has no extra
step.

### Where things went (3.22.0)

| Before | Now |
|---|---|
| Processes | System › Processes |
| Tatami | System › Windows |
| Containers | Run › Containers |
| Kludge › Code index (kg) | Code › Search code |
| Kludge › Ask Kludge… | Code › Ask |
| Kludge › Notes | Code › Knowledge notes |
| Kludge › Open Kludge | Code › Open editor |
| Kludge › Cloud | Data & cloud › Cloud |
| Kludge › Profile | Data & cloud › Cloud › Account › Profile |
| Kludge › DB | Data & cloud › Databases |
| Kludge › Check Kludge | System › Check tools |
| Kludge › "HTTP moved to the main menu" | gone (it was for 3.18.0 only) |
| HTTP | Data & cloud › HTTP |
| Issei | Run › Projects (its Open Issei row: Open project runner) |
| Artifactory | Run › Artifacts |
| `Ctrl+,` | still works; also System › Settings |

The hotkeys follow: **Show Code** (`kludge_hotkey`) opens the Code
group, **Show Projects** (`issei_hotkey`) Projects, **Show Artifacts**
(`artifactory_hotkey`) Artifacts, **Show Windows** (`tatami_hotkey`)
Windows. Config keys, the log's names and the `pluck` commands are
unchanged.

### The expanded viewer (3.22.0)

"cant we increase the size of the viewing area. sort of like a floating
pane. something that is still keeps the spirit and is easy on the eyes".
Lists stay the compact panel. The expanded viewer is the same panel,
grown in place and centred on its screen, 72 % × 78 % of the screen's
visible area (Settings: `viewer_width`, `viewer_height`), at most
1400 × 1000 points and never smaller than the compact panel.

Since 3.25.3 only code search opens expanded: a code hit's lines and the
code search's list with its preview (the preview beside the list) ("the
pane that opens for response is really large. i think it might be too
large for most things that require pluck. code search yes but rest of
them its too much"). The JSON viewer, a run's output (an HTTP send
too), Ask's answer, a clipboard item or note opened with `Ctrl+o`, any
other detail, and Edit and send open compact; `Ctrl+Shift+m` gives one
more room, and that kind opens expanded from then on. A kind you set
before 3.25.3 keeps your setting.

- 13 pt monospace with lines 1.35 high, 16 pt inside the frame, the text
  column about 110 characters wide and centred.
- Same theme, keys and search field; still a floating window, so a tiler
  (Tatami) leaves it alone. Going back to a list shrinks it again.
- **`Ctrl+Shift+m`** flips the view between expanded and compact, and the
  choice sticks for that kind of view (`viewer_expand` in config.json):
  expand the JSON viewer and a run's output still opens compact.
  (`Ctrl+Shift+f`, the first choice, formats JSON in the note editor;
  in the note editor `Ctrl+Shift+m` is still monospace.)
- A compact reading view's footer shows its keys in order until they no
  longer fit and ends with `Ctrl+Shift+m more room`; expanded, it has
  room for all of them. The Help view (`Ctrl+/`) lists them all.
- Secrets are masked as before in both sizes: a multi-line secret is one
  masked block until `Ctrl+e`.

## Passwords

3.35.0 (plan `docs/plans/yoink-2.0.md`): Yoink, the password manager,
from the panel. Passwords is on the main menu after Notes when the `yoink`
CLI (Yoink 2.0.0 or later) is found on `PATH` or in `~/.local/bin`;
`Ctrl+Shift+y` (**Show Passwords**) opens it straight away, and `k` is its
jump key.

```
┌──────────────────────────────────────────────────────────┐
│ Search Passwords                                         │
│ ▸  New password…   length and symbols; Enter copies one  │
│ GitHub             vgupta                     github.com │
│ Work VPN           vikram.gupta         vpn.work.example │
│ Visa card                                           card │
│ Enter open   Ctrl+u copy username   Ctrl+o open site   Esc │
└──────────────────────────────────────────────────────────┘
```

- **The list** is `yoink ls --json`, read once each time the panel opens
  (no password is in it). Type to search titles, usernames, sites and
  tags. Typing at the main menu finds a login by its title.
- **`Enter`** (or `Right`) opens the entry (3.36.0; it copied the
  password before), from the list or from a main-menu search hit. The
  entry lists the fields it has, the secret ones hidden, then its tags
  and when it was updated:

  ```
  ┌──────────────────────────────────────────────────────────┐
  │ Search Passwords › GitHub                                │
  │ Password           ••••••••                              │
  │ Username           vgupta                                │
  │ Site               github.com                            │
  │ Notes              ••••••••                              │
  │                    work, code · updated 2026-11-20       │
  │ Enter copy   Ctrl+e reveal   Left back   Esc             │
  └──────────────────────────────────────────────────────────┘
  ```

  A card lists Number, Holder, Expiry, CVV and Notes; a secure note its
  Note. Only the fields the entry has are listed (Yoink 2.0.1 says which;
  with Yoink 2.0.0 every row for the kind is).
- **`Enter` on a field** copies it. A hidden field goes as a secret: it
  is read from Yoink's output, never put on a command line or in the log,
  never kept in your clipboard history, marked concealed and transient so
  other clipboard tools skip it too, and taken off the clipboard once
  pasted (with Paste on select), or after 30 seconds, as a Clipboard
  secret is. Username copies as a normal clip; Site opens the site and
  copies the password, as `Ctrl+o` does. Password is first and
  highlighted, so `Enter`, `Enter` copies a password.
- **`Ctrl+e` on a hidden field** shows its value in place, and `Ctrl+e`
  again hides it. It is hidden by itself after 30 seconds, when you leave
  the entry, and when the panel hides or is tucked away. A revealed value
  is held only in Pluck's memory (wiped when hidden): never in the log,
  the clipboard history or the search. (`Ctrl+r` stays the reload it is
  in every list with levels.)
- **`Ctrl+u`** on a login copies the username, as a normal clip.
- **`Ctrl+o`** on a login opens the site in Browser (Ermine, else your
  default browser), then puts the password on the clipboard for your own
  `Cmd+v` (no paste keystroke: the focus is in the browser).
- **New password…** asks the length and symbols in the search field
  (`24`, `no symbols`, `32 no symbols`; 8 to 128, 20 with symbols when
  nothing is typed): `Enter` runs `yoink gen` and copies the result as a
  secret. **Save as login…** under it asks `title, username, URL` (the
  last two can be left out) and runs `yoink gen --save`, which stores the
  new password as a login and copies it.
- **Locked** (Yoink exits 3: this Mac has no key for the vault, or the
  Keychain would have to ask; also when it happens during a `Ctrl+e`):
  the list is one row, "The vault is locked · Enter unlocks it in a
  terminal". `Enter` runs `yoink store unlock` in
  a terminal window (Plyterm first, as Containers' shells do), where the
  Keychain can ask; the list is read again the next time the panel
  opens.
- A copy that fails after the panel hid (Yoink locked meanwhile, a
  missing entry) is written to Pluck's log (`yoink: not copied: …`); the
  panel does not reopen to say so.

## Browser

3.22.0: "can i also get an entry for ermine browser, with submenu to
create tab, pane, maybe search something in google. if possibe
searching something on work confluence, maybe have shortcuts for tools,
extensions we have built". The **Browser** entry drives Ermine through
`ermine-cli` (found in `/Applications/Ermine.app`, `PATH`,
`~/.local/bin`, `/opt/homebrew/bin` or `/usr/local/bin`; once, so the
main menu opens without starting anything):

3.23.0: "the browser has too many entries for blank opening. i think
maybe they can be oraganized a little better. maybe we keep a key bind
for new tab/pane and it is just tied to each entry where its opened".
Browser opens on at most five rows, and the search field says what
typing does (`type to search Google / Confluence, or a URL`):

```
New tab                   Enter: new tab · Shift+Enter: new pane · Ctrl+Enter: private
Tabs                    › every tab, its panes under it; Enter goes to it
Bookmarks               › Ermine's bookmarks by folder
Extensions              › Jump to a tab or bookmark (:jump), Pull requests (:prs),
                          Terminal for this repo (:term)
Help                      the keys; setting up Confluence search
```

3.28.0: "seconding the browser stuff is just not helpful right now ...
the idea is to use ermine and broser in pluck for easy access ... the
:jump is good but i want to that and search in pluck and not use ermines
if it makes sense. also can pluck have its own search to get to where i
want to go". Browser's top is now a jump list, and Tabs, Extensions and
Help are gone (setting up Confluence is in Settings › Browser):

```
Browser          type: tabs, bookmarks, PRs, PROJ-12, @user, words
  t1   Jira board · work.atlassian.net
  t2   PR #812 fix retry · github.com
  t2.2 Grafana · grafana.work
  ──
  Pull requests  ›   mine · review · my repos · orgs
  Bookmarks      ›
  New tab
```

- **The jump rows** are every tab and pane of every Ermine window
  (`ermine-cli --json tabs`), labelled as Ermine's `:jump` labels them:
  `t3` a tab of the active window, `t3.2` its second pane (panes are
  listed only for a tab with several), `w2:t1` the first tab of window
  2. `Enter` goes to it and raises Ermine. They are read once each time
  the panel shows, with Ermine running, never on a key; `Ctrl+r` at the
  top reads them again. Ermine not running: the section is one row,
  `Ermine isn't running · Enter starts it`.
- **Typing** in Browser lists, in this order: `Open PROJ-2134 in Jira`,
  `Jira: assigned to …` and `Open: <address>`; every tab and pane it
  matches; the bookmarks it matches (five, then `N more in Bookmarks`);
  the pull requests it matches (five, then `N more in Pull requests`,
  which opens Pull requests searched for the same text); the
  `Search <engine>: …` rows. Each word you type must appear, in order and
  in any case, in the label, the title or the address (a bookmark's
  folder too; a pull request's `owner/repo#N`, title and author), so
  `work board` finds `Work/Jira/Board` but not `Board/Work`; rows whose
  label starts with what you typed come first. `#812` is pull request
  812.
- **`pr`**: a leading `pr` or `prs` (any case, then a space or nothing)
  lists only pull requests, the rest of what you typed filtering them:
  `pr`, `PR retry`. A Jira key such as `PRAB-21` is not one (no space
  after `pr`), nor is `print`.
- **Pull requests** has four lists, each `gh search prs --state=open`
  (100 at most), newest first, each row `owner/repo#812  title` with
  `author · 3h · draft` at the right:

  | List | What it asks `gh` |
  | --- | --- |
  | Mine | `--author=@me` |
  | Waiting on my review | `--review-requested=@me` |
  | My repos | `--repo owner/name` for each local clone |
  | Orgs | `--owner <org>` for each org in Settings › Browser › Pull request orgs |

  A pull request opens as any page (`Enter` a new tab, `Shift+Enter` a
  pane, `Ctrl+Enter` private) and starts Ermine when it is not running.
  "Assigned to me" is not offered. The GitHub host is Settings › Browser
  › **GitHub host**, else Ermine's `~/.ermine/extras.toml` `[github]
  host`, else `github.com`, and every `gh` call runs with `GH_HOST` set
  to it. A local clone is a directory up to four levels under Settings ›
  Browser › **Clone roots** (else extras.toml's `[repos] roots`, else
  `~/source`) whose `.git/config` names a repository on that host as
  `origin`; hidden directories, `node_modules`, `target`, `vendor`,
  `build`, `dist` and `Library` are skipped. The clones are found once
  per run (and again on `Ctrl+r` in Pull requests), and asked for in
  batches, since GitHub caps how long a search can be. Without `gh`, or
  without a login, each list is one grey row saying what to run (`brew
  install gh`, `gh auth login --hostname <host>`); Pluck never runs `gh
  auth` itself.
- **Search GitHub for what you typed** (3.32.0): "can you try it with s3
  and other github loading a lot of data? i think we should so lazy
  laods if possible and use search to effectively show data". A list
  holds GitHub's 100 at most. In a full list (100) with text typed, its
  last row is `Search GitHub for "<text>"`: `Enter` runs that list's
  `gh search prs` with the list's qualifiers and your words (after `--`,
  so a typed `-x` is a word), on a thread, and the pull requests the list
  did not hold follow its own, then `GitHub found 3 more for "<text>"`.
  A list of 99 or fewer is all there is, so it has no such row.
- **Cached for 5 minutes.** Browser's top and Pull requests show what
  was read last at once (`updated 3 min ago`) and read again in the
  background when it is older; `Ctrl+r` in Pull requests reads it now.
  The main menu reads Mine and Review again when they are 15 minutes
  old. Typing never runs `gh`.
- **The main menu's search** (two characters or more) lists, after the
  Search rows, three tabs or panes (tagged `tab`, `pane`), three
  bookmarks (`bookmark`) and three pull requests (`PR · author · age`)
  at most; `pr` works there too.

- **Where a page opens.** On every row that opens a page (New tab, a
  search, Open, a bookmark, a pull request, and the main menu's `Search
  Google: …` rows) the keys are the same:

  | Key           | Opens it                                  |
  | ------------- | ----------------------------------------- |
  | `Enter`       | in a new tab                              |
  | `Shift+Enter` | in a new pane beside the page, in the current tab |
  | `Ctrl+Enter`  | private                                   |

  The footer shows them while such a row is selected. On a tab or a
  pane, `Enter` goes to it; `Shift+Enter` and `Ctrl+Enter` there only
  say they do nothing.
- **Searching.** Type in Browser's search field: the rows are
  `Search Google: <what you typed>` (one per engine), then the rows above
  that match. When what you typed is an address (it starts with a scheme
  such as `https://`, or has no space and a dot, `localhost` or a
  `:port`: `docs.rs/serde`, `localhost:3000`), `Open: <it>` comes first.
  Words always go to the Search rows. Pluck builds the address itself
  (your words percent-encoded), so Google is Google whatever Ermine's
  own default engine is. **Show Browser** (`browser_hotkey`, off by
  default) opens Browser ready to type: the hotkey, the words, `Enter`.
- **Text results (3.41.0).** "can it instead show me a text layout of
  top 10 results with an ai preview". With Ermine 3.9 or newer,
  `Enter` on `Search Google: …` stays in the panel: Ermine loads Google's
  results page out of sight (no tab, no history entry, your Google
  cookies) and Pluck lists what it read. `Shift+Enter` and `Ctrl+Enter`
  on the row open the page in a pane or privately, as before.

  ```
  Browser › Google          (the field holds the words)  │ Sports Results · Matches  table · 6 rows
    Sports Results · Matches  6 rows · Today 1:00 PM…     │ Today  1:00 PM  Bengals     Browns
    AI Overview               There are no NFL games…     │ Today  1:00 PM  Lions       Falcons
        NFL.com · nfl.com                       source     │ Today  1:00 PM  Chargers    Buccaneers
    ──                                                     │ …
    NFL Schedules: Games, Times…   NFL.com                 │
    Open the results page: nfl games tomorrow              │
  ```

  **3.44.0: the list and the pane.** The level is laid out as Repos'
  `/word` code search: the list on the left, and on the right the
  highlighted row whole. First come Google's answers to the search, when
  its page has any (Ermine 3.11, `search-answers`): a sports schedule or
  a league table as aligned columns, the weather as `label: value` facts
  with the days ahead as a table, a conversion or a clock as text, a
  knowledge panel's description, facts and opening hours. Information
  only, never graphics. Then the AI Overview (its whole text and sources
  in the pane), then the results (title, site, the full snippet and the
  address). A table's columns fit the pane (the widest gives way first,
  a cut cell ends in `…`); prose wraps to it. A table Google's page
  shows more of than Ermine read says `+ more` and, under it, `Google's page has more: Enter opens it` (3.44.2) unless the
  rest comes with the overview. With an older Ermine the
  level simply has no answer rows. `Enter` on the overview shows it all
  with its sources, `Ctrl+c` copies it (on an answer's row, that answer,
  a table's cells tab-separated); `Enter` on an answer opens the page it
  quotes, else the results page, where Google shows it. A result, a
  source and `Open the results page` open with `Enter` (new tab),
  `Shift+Enter` (pane) and
  `Ctrl+Enter` (private). Typing in the level searches again after a
  short pause. **Ask:** start with `?` (`?why is the sky blue`): the row
  is `Ask Google: …` and the answer leads, all of it with all its
  sources, the results below. When Google shows a consent page, a
  CAPTCHA or a sign-in, when Ermine cannot read the page or it does not
  answer in time, or Ermine is older, the results page opens as before
  and Ermine's statusbar says why. **Ermine not running:** `Enter` still
  stays in the panel, says `searching Google…`, and starts Ermine
  hidden (`ermine --hidden`): no window, no Dock icon, the focus stays
  where it is. Pluck waits for it (8 seconds at most) and searches; the
  results show in the panel as with Ermine running. Opening a result
  shows Ermine, with your last session and the page in a new tab. Left
  alone, the hidden Ermine quits by itself 5 minutes after the search.
  An Ermine without the hidden start opens its window as before (on its
  start page), and the panel takes the focus back when Ermine answers
  and when the results come. Ermine not answering in time, or older
  than 3.9, opens the results page as above (never a second Ermine: if
  it is still starting, nothing opens and the log says why). `Esc`,
  leaving the level or hiding the panel stops the wait; Ermine goes on
  starting. Settings › Browser › **Searches show
  text results** (`browser_search`: `text`, or `page` for the page) turns
  it off.
- **Private.** With an Ermine that has private tabs (its `ermine-cli
  --json version` lists `private-tabs`), `Ctrl+Enter` opens the page in
  a private tab; its jump row says `private`. With an older Ermine,
  `Ctrl+Enter` on New tab opens Ermine's private window, and on a page
  the footer says `private tabs need a newer Ermine` and nothing opens.
  Pluck asks Ermine once per run (the first time Browser shows with
  Ermine running), not on every key.
- **Confluence.** Settings › Browser › **Confluence address**: type the
  address you open it at (`https://wiki.work.example`). A host ending in
  `atlassian.net` gets Cloud's search (`/wiki/search?text=`), any other
  the Server and Data Center one (`/dosearchsite.action?queryString=`);
  the line under the field says which, and you can edit the template in
  the engine list. Pluck never calls Confluence: Ermine opens the page
  and signs in as it does. Any other `https://` address with `{}` where
  the words go can be added as an engine (a Jira search, a docs site).
- **Jira** (3.26.0): "jira needs a little more help our tickets have
  format like PR....-21... the text and number with a - in the middle. i
  also want to pull up stories by userid." Type a Jira key, in any case
  (`proj-2134`): the first row is **Open PROJ-2134 in Jira**
  (`<jira>/browse/PROJ-2134`). Type `@userid` (or `@me`): **Jira:
  assigned to userid**, their issues newest first
  (`<jira>/issues/?jql=assignee = "userid" ORDER BY updated DESC`,
  encoded; `@me` is `assignee = currentUser()`). Both take `Enter`,
  `Shift+Enter` and `Ctrl+Enter` as any page, and the search rows follow.
  A key is letters, digits or `_` starting with a letter, a `-`, then
  digits, and nothing else typed (`PROJ-` or `2134-PROJ` is not one).
  The Jira address is Settings › Browser › **Jira address**; left empty,
  it is Issei's `jira-url` (`issei settings get jira-url`, Issei 3.1.0),
  read once per run in the background, never on a key. With neither,
  there are no Jira rows.
- **Bookmarks as you type** (3.27.0): "lastly for ermine. can we also get
  bookmarks to show". What you type in Browser also lists the bookmarks
  whose name, address or folder holds it (in any case, as Bookmarks'
  own search), after the Jira rows and `Open: …` and before the Search
  rows, each with its folder in grey at the right:

  ```
  Open: docs.example.com
  Docs 1 · docs.example.com                            Docs/API
  …                                                    (five at most)
  2 more in Bookmarks                                  (grey)
  Search Google: docs.example.com
  ```

  `Enter`, `Shift+Enter` and `Ctrl+Enter` open one as any bookmark.
  `Enter` on **2 more in Bookmarks** opens Bookmarks searched for the
  same text. In the main menu's search (two characters or more), up to
  three come after the Search rows, tagged `bookmark`. Pluck reads the
  bookmarks once each time the panel shows (`ermine-cli --json
  bookmarks`, when Browser opens or when the main menu opens with Ermine
  running), never on a key; Bookmarks lists that same read until the
  panel shows again (`Ctrl+r` there reads it now). With Ermine not
  running, or when the read fails, no bookmarks are listed as you type,
  and nothing says so there: Bookmarks itself says why.
- **Tabs and Bookmarks** are read once each time the panel shows
  (`ermine-cli --json tabs`, `--json bookmarks`), not on every key;
  typing filters what was read.
- **Ermine not running:** a search, an address or a pull request starts
  Ermine on it; the tab section, Bookmarks and New tab say `Ermine isn't
  running · Enter starts it`, and nothing typed starts it. `Ctrl+Enter`
  on a page says to start Ermine first: a page meant to be private is
  never opened as a normal one. Pull requests need no Ermine.
- **Ermine not installed:** searches, addresses and pull requests open
  in your default browser (`Enter`); the jump rows are replaced by a
  grey note, and `Ctrl+Enter` says private needs Ermine.
- Safety: every value goes to `ermine-cli` and `gh` as its own
  argument, never through a shell, and nothing you type becomes an
  Ermine `:command` (the only one Pluck sends is the fixed `:open -p`).
  The log has the verb, the exit code and the time, never an address, a
  repository or a token.

## Repos

3.29.0: "can you take a look and maybe see if can build a sort of
ghgrab in pluck", and "i do like the idea of not cloning the repo and
just seeing what i need quickly like it does without going through the
steps of opening a broswer typing url then fiding repo and then looking
for file. it has some super cool options that make life easy". **Code ›
Repos** browses a GitHub repository and saves the files or folders you
pick, with no clone, through `gh` (logged in once with `gh auth login
--hostname <host>` in a terminal; Pluck never runs `gh auth`). The host
is Settings › Browser's **GitHub host**, else Ermine's extras.toml,
else `github.com`, so a GitHub Enterprise login works as it is.

```
Repos                type owner/repo, a link, or words to search GitHub · /word searches inside the highlighted repository
  From clipboard: rust-lang/cargo/src/cargo/core
  tokio-rs/axum                                         recent
  dhishumb/pluck                                        clone
typed "axum"         tokio-rs/axum  HTTP routing and …  ★ 28k · 2d
                     (after you stop typing)

Search Repos › tokio-rs/axum @ main / · /word searches inside the files
  ▸ axum/                                               folder
  ▸ examples/                                           folder
  Cargo.toml                                            1.6 KB
  README.md  symlink (can't be grabbed)                 (grey)
typed "rout mod"     axum/src/routing/mod.rs
                     axum/src/routing/tests/mod.rs
typed "/route_layer" axum/src/routing/mod.rs  pub fn route_layer<L>(self, layer: L) -> Self
                     axum/src/docs/routing/route_layer.md  Use `Router::route_layer` to …
                     (after you stop typing; the preview pane shows each file's fragments)
```

- **The top:** `From clipboard: …` when the newest clip is a GitHub link
  on the host; the last 10 repositories you browsed (`recent`;
  `Ctrl+Backspace` forgets one); your clones (`clone`, the same scan as
  Pull requests' My repos). Typing filters them, and:
  - `owner/repo` or a link (`https://github.com/o/r`, `…/tree/<ref>/<path>`,
    `…/blob/<ref>/<path>`, `…/pull/N`) is a row of its own, first;
  - words (3 characters or more) search GitHub (`gh search repos`, 20 at
    most) once you stop typing for 400 ms. Typing on cancels the search
    running; only one `gh` runs at a time.
- **Other ways in:** a GitHub link typed in Browser or at the main menu
  offers `Browse owner/repo/path in Repos`; `Ctrl+g` on a pull request
  row opens its code at its head branch (a fork's pull request opens the
  fork).
- **Inside a repository:** folders first, sizes at the right. `Enter`
  goes into a folder, `Left` (or `Backspace` with nothing typed) back. A
  link opens at its folder, with its file highlighted. Submodules and
  symlinks are grey and can't be previewed, marked or saved. The
  repository and its file list are kept for 10 minutes (`Ctrl+r` reads
  them again).
  - 3.32.0: a big repository no longer makes you wait for its whole file
    list (rust-lang/rust's is 16.6 MB and took 2.7 s). It opens on its
    top folder (`gh api repos/o/r/git/trees/<ref>`, not recursive), and
    each folder is one call the first time it opens
    (`git/trees/<its sha>`), kept with the repository for 10 minutes:
    going back down asks nothing. A link into a folder lists each folder
    down to it.
- **Typing searches the whole repository**, not just the folder you are
  in: each word in order (`rout mod`), names that start with what you
  typed first, 200 rows at most. 3.32.0: every path is asked for the
  first time you type in that repository (`git/trees/<ref>?recursive=1`,
  on a thread). Until it is in, the search covers the folders opened so
  far and the footer says `indexing paths…`; then it covers the whole
  repository, as before. A path list GitHub cuts short keeps the old
  rule: folders open one at a time and the search says it covers only
  those. `Enter` on a folder found goes into it;
  `Left` comes back to the search.
- **`/word` searches inside the files** (3.40.0): "the search is mostly
  going to be on a single repo and a word search is fine. local search i
  can just use kludge search". Typed with `/` first (as Ermine's find on
  a page), the text goes to GitHub's code search for that repository
  (`gh api -X GET search/code -f q='<words> repo:<owner>/<repo>'`, on
  the same host and login): nothing is cloned or downloaded, and the
  path list is not fetched.
  - It runs once you stop typing for 400 ms, with 3 characters or more
    after the `/`; typing on cancels the search running, and only one
    `gh` runs at a time (the top's repository search included). A
    `repo:`, `org:` or `user:` you type is left out, so it stays in this
    repository; other qualifiers (`path:src`, `language:rust`) pass.
  - One row per file, 30 at most (`30 of N files shown · type more to
    narrow it` past that): its path, and the line that matched with the
    match in the accent. The preview pane (below the list, or beside it
    on a wide panel) shows every fragment GitHub sent for the highlighted
    file, the matches in the accent, a `⋯` between fragments; GitHub
    gives no line numbers, so none are shown.
  - `Enter` previews the file as from the tree, at the first line that
    matched; `Ctrl+c` copies its text, `Ctrl+p` its raw link,
    `Shift+Enter` opens it on GitHub at that line. Files found are not
    marked or saved from here (open their folder in the tree for that).
  - `Esc` (or clearing the field) gives the tree back as it was, its row
    highlighted. `Ctrl+r` asks GitHub again.
  - GitHub searches only a repository's default branch. Opened at
    another branch, tag or pull request, the rows say `@ <branch>`, a
    note at the end says so, and `Enter` opens the file from the default
    branch (Repos asks `repos/<owner>/<repo>` for it once when it does
    not know it yet).
  - GitHub allows about 10 code searches a minute. Past that the list is
    one grey row, `GitHub's code search limit (about 10 a minute) · wait
    a minute, then Ctrl+r`; nothing retries by itself and no other code
    search starts for a minute (what you typed meanwhile runs then).
    Without `gh`, without a login, for a repository GitHub will not
    search (HTTP 422), or with an answer Pluck cannot read, the list is
    one grey row saying so, and the tree is untouched.
- **Where `/word` looks** (unreleased). On your first real use GitHub's
  code search found nothing at all in your own repository: its API
  searches only GitHub's older index, which leaves many repositories
  (and most forks) out, and answers `total 0, incomplete` for them.
  Now `/word` looks where the files are, in this order:
  1. **Your clone.** When the repository has a clone under your clone
     roots (a `clone` row on the list), `git grep` runs in it at the
     open branch or tag (`<ref>`, else `origin/<ref>`, else its `HEAD`,
     which a grey row then says), never the working tree: instant,
     exact, offline, no rate limit. A grey row says `in your clone at
     ~/source/<repo> (<ref>)`. `Ctrl+r` looks for clones again.
  2. **A copy fetched once.** Without a clone, where GitHub has not
     indexed the code, the list says `GitHub hasn't indexed
     <owner>/<repo>'s code: its search can't look inside it` (not "no
     files") and offers `Fetch this repository to search it (26 MB,
     once)`. Only `Enter` fetches: the open ref is downloaded
     (`gh api repos/<o>/<r>/tarball/<ref>`), its names checked (none
     absolute, none with `..`), unpacked, symlinks taken out, and kept in
     `~/.klugutils/data/pluck/cache/repos/<host>/<owner>/<repo>/<sha>/`;
     then it is searched with `grep`. The row shows how far it is;
     `Enter` on it stops it and nothing is kept. Over 200 MB is not
     fetched; at most 5 copies and 500 MB are kept, the least recently
     searched going first; a branch that has moved since offers the
     fetch again. Nothing in a copy is ever run.
  3. **GitHub's code search**, as above, for a repository with neither.
  - From a clone or a copy, each file's row shows its line number
    (`line 42`), the preview pane numbers the lines, `Enter` opens the
    file (read from the clone or the copy) at exactly that line, and
    `Shift+Enter` opens it on GitHub there. The text you type is one
    phrase, matched literally in any case (`read timeout` finds those two
    words together); binary files are skipped; at most 5 lines a file
    and 30 files are shown.
- **`/word` on the list** (unreleased): with a repository highlighted,
  `/timeout` searches inside it. The list and its highlight stay as
  they are while you type (no repository search); once you stop typing,
  Repos goes into that repository with the search and lists what it
  found. `Esc` comes back to the list, the repository still
  highlighted. With nothing to highlight, one grey row says so. The
  field's hint on the list ends `/word searches inside the highlighted
  repository`.
- **`Enter` after `/word`** (unreleased): "it jumps to the first
  location" (the user). The `Enter` that ends your typing never opens a
  file: on the list it goes into the highlighted repository with the
  search at once; in a repository it starts the search at once if it
  has not run, and leaves the files as a list (the footer says `Enter
  again opens the highlighted one`). The next `Enter`, or any after
  `Down` or `Up`, opens the highlighted file at its line; `Esc` from it
  comes back to the same files, the same row highlighted.
- **Preview:** `Enter` on a file shows it in the code view (coloured,
  expanded; `Ctrl+f` find, `Ctrl+y` a line). Files over 1 MB, binary
  files and Git LFS pointers say what they are instead. `Esc` comes back
  with your search and the row as they were.
  - 3.31.1: "once i open the preview pane for git preview. it shows the
    file but the cursor goes beyond the screen and the view does not
    move". The view follows the cursor: `Up`, `Down`, `PageUp`,
    `PageDown`, `Home`, `End` and a find's match keep its line on
    screen, from the moment the preview opens. The mouse or trackpad
    still scrolls it freely; the next key that moves the cursor brings
    its line back into view. The JSON viewer and Search code's lines,
    the same view, had the same fault and follow their cursor too.
- **Copy:** `Ctrl+c` copies a file's text (up to 1 MB; it becomes a clip
  like any other), `Ctrl+p` its raw link (on a folder, its page), in the
  list or the preview. `Shift+Enter` opens the file's or folder's page
  in a pane of the browser.
- **Saving:** `Space` (with nothing typed) marks a file or a folder; the
  footer counts them. `Ctrl+s` saves what is marked, or the highlighted
  row. The search field becomes **Destination**, starting at the folder
  of the focused pane of your most recently used Ply session, else
  `~/Downloads`; `Left` and `Right` go through that folder,
  `~/Downloads/<repo>` and the last place you saved, or type another.
  `Enter` saves:
  - each file keeps its path below the folder you marked it in (mark
    `routing/` inside `axum/src` and you get `routing/mod.rs`, …); a
    single file goes straight into the destination;
  - files already there are never overwritten: they are skipped and
    listed, and `Ctrl+Enter` saves again overwriting them;
  - more than 500 files or 100 MB asks for a second `Enter`;
  - four files download at a time, the count in the form; `Esc` stops
    (what is written stays);
  - done, `Enter` opens the folder in a new tab of that Ply session (in
    Finder without one); `Esc` closes the form.
- **Safety:** nothing is written outside the destination (a path with
  `..`, an absolute path, or a symlink on the way is refused, and a
  symlink where a file would go is never followed), files are never made
  executable, and nothing runs from them. Every value goes to `gh` as
  its own argument, never through a shell. The log has the calls, exit
  codes, counts and times, never a file's contents or a path below
  `owner/repo`.
- Without `gh`, or not logged in, the top (or the repository) says what
  to run. A repository that is not there says `not found, or no access
  on <host>`; a branch or tag GitHub does not have says so and offers
  the default branch.

## Folders

Unreleased: "i usually have a list of terminal tabs open. some of them
are git repos some are just there as panes for extra work. this change
would have a list of those folders and allow me to git commit and create
pr and some git operations from pluck on those directories where it
applies … for some stashes and branch stuff i keep opening kl to do it
and sometimes it is cumbersome". **Code › Folders** (jump key `l`; the
main menu finds it by `git`, `commit`, `branch`, `stash`, `pr`, `tabs`)
lists the folders your Ply tabs are in, and does the everyday git in
them: stage, commit, push, pull, fetch, branches, stashes and the pull
request.

```
Search Folders
  klugutils   main · 2 staged · 1 changed · ↑1 · ~/source/rust        work 1, issei 2
  pluck-wt    feat/x · clean · ~/source/rust                           work 3
  scratch     … · ~/tmp                                                 work 4
  notes       not a git folder · ~                                      notes 1
Enter open   Ctrl+g its tab   Ctrl+Shift+e Kludge   Ctrl+c copy path   Ctrl+r read again
```

- **The list** is every folder a pane of your Ply sessions is in
  (`ply ls --json`; Pluck's own `pluck-*` sessions and the old `debug`
  one are left out). Panes in one repository are one row, at its top; a
  worktree is a row of its own. The repositories come first by name,
  then the folders outside git. The grey after the name is the branch,
  what is staged, changed and untracked, `↑`/`↓` against its upstream,
  the stashes, and the folder it is in; the right-hand column is where
  it is open (`work 1`: session `work`, tab 1).
- Each repository's state is read on its own (`git status`, at most 4 s
  each): a slow or broken one shows `…`, then its error, on its own row,
  and never holds the list. With Ply not running the list says so;
  `Ctrl+r` reads the tabs again (so does opening Folders).
- `Enter` on a repository opens it; on a folder outside git it goes to
  its tab. `Ctrl+g` goes to the folder's tab (the focused pane there),
  `Ctrl+Shift+e` opens Kludge on it in a new tab of that session,
  `Ctrl+c` copies its path.

### A repository

```
Search Folders › klugutils · main
  Commit 2 staged…              the message, then Enter (Ctrl+Enter)
  Push                          ↑1 to origin/main
  Pull                          fast-forward only, from origin/main
  Fetch                         from origin
  Branches                      main · switch, or a new one           4
  Stashes                       stash, apply, pop, drop               1
  Create pull request…          feat/x into main · pushes first
  Stage all                     1 changed, 1 untracked (Ctrl+a)
  Unstage all                   2 staged; the files stay as they are (Ctrl+u)
  src/app.rs                    modified · Enter unstages          staged
  src/ply.rs                    modified · Enter stages           changed
  notes.txt                     new · Enter stages              untracked
  Go to its tab                 work tab 1 (Ctrl+g)
  Open in Kludge                a new tab of its session (Ctrl+Shift+e)
```

- **Files:** staged first, then changed, then untracked. `Enter` on a
  file stages it (or unstages a staged one); `Ctrl+a` stages everything,
  `Ctrl+u` unstages everything. The file under the cursor shows its diff
  in the preview pane (an untracked file its first lines). Staging says
  so in the footer; it never opens the run view.
- **Commit** (`Enter` on its row, or `Ctrl+Enter`): the field asks for
  the message's first line, `Enter`, then the rest (optional), `Enter`.
  The rows under the field list what goes in. With nothing staged the
  row is **Stage everything and commit…**, which says so. No amend.
- **Push** pushes to the upstream; the first push of a branch sets it
  (`git push --set-upstream <remote> HEAD`). Never forced: a push the
  remote refuses says to pull first. **Pull** only fast-forwards: when
  both sides have moved on it says so and changes nothing (merge or
  rebase in a terminal). **Fetch** fetches.
- **Branches:** the local ones, the current first (`current`), then the
  most recent. `Enter` switches to one; git refuses when your changes
  would be lost, and the run view says so (nothing changes, nothing is
  forced). **New branch from here…** (`Ctrl+n`) asks a name, makes it
  from HEAD and switches to it; a name git would not take is refused
  before anything runs. Branches are never deleted from Pluck.
- **Stashes:** **Stash changes…** asks an optional message and stashes
  everything, untracked files too. On a stash `Enter` applies it (it
  stays), `Ctrl+Enter` pops it, `Ctrl+Backspace` twice drops it. Each
  checks the stash is still the one listed (a stash made in a terminal
  meanwhile renumbers them) and does nothing if not.
- **Pull request** (with `gh`, and the remote on the GitHub host of
  Settings › Browser): the branch's open pull request (`Pull request #7 ·
  title`, `Enter` opens it in the browser), or **Create pull request…**:
  the title is prefilled from the branch (one commit: its subject;
  several: the branch's name), the text you type goes above the list of
  its commits, the base is the repository's default branch. The branch
  is pushed first when it has no upstream (or has commits to push). The
  run view shows the new pull request's address; `Ctrl+Enter` there opens
  it. Without `gh`, or with the remote elsewhere, the row says why in one
  line.
- **Runs:** every operation but staging runs in the run view, as a make
  target does: its output as it comes, then `done`, or the exit and a
  line saying what it means and what to do. `Ctrl+k` stops it (one
  SIGTERM to git and what it started). The repository is read again when
  it ends; `Last run` (`Ctrl+o`) shows the last one again. `Esc` goes
  back one level, as everywhere.

**What Pluck's git never does.** No force push, no `reset`, no
discarding changes, no branch delete, no amend, no rebase, no
`--no-verify`. Nothing asks you anything while it runs: git's and ssh's
prompts are turned off, and a remote that wants a login Pluck cannot give
without asking fails at once with "run it once in a terminal". Pluck's
git uses your SSH keys (from the agent) and `gh`'s login for the GitHub
host, and no other credential helper: it never reads the Keychain, so it
never makes macOS ask for your password. A commit your config signs with
gpg is signed when gpg-agent has the key unlocked; otherwise it fails
and says to commit once in a terminal (gpg-agent then keeps it for a
while). A commit signed with X.509, or with an SSH signer of its own
(`gpg.ssh.program`, such as 1Password's, which asks in a window), is
not made from Pluck: it says to commit in a terminal. A message or a branch name that starts with `-` is text, never
an option. The log has each command's verb, exit code and time, never
its output; an address is shown without any `user:password@`.

## Processes

The Processes source lists **your own** running processes (`ps -x -U
<you>`; killing anyone else's needs root), busiest first: the name (an
app shows as the app, `Safari`, not its executable path), then in grey
the pid, `% cpu` and `% mem`. Type part of a name or a pid to filter.

| Key       | Action                                                              |
| --------- | ------------------------------------------------------------------- |
| `Enter`   | Send `SIGTERM` (ask it to quit)                                     |
| `Ctrl+Backspace`      | Send `SIGKILL` (force quit)                                         |
| `Left` `Esc` | Back to the root                                                 |

The panel stays open after a signal so you can stop several in a row;
the footer says `sent TERM to 1234 Safari` (or why it failed, e.g.
`Operation not permitted`) for two seconds. The list refreshes every
2 s while it is open, and the highlight stays on the same process. Pluck's
own daemon is listed but refuses to be signalled from here: use `pluck
daemon stop`.

## Notes

Short notes you write on purpose, kept next to the clipboard history but
apart from it: the history size, "Persist history", `pluck clear` and
deleting clips never touch them.

**Writing one.** `Ctrl+Shift+n` (Settings → Hotkeys → **New note**, or
`pluck note`) opens the panel as a small editor:

```
┌────────────────────────────────────────┐
│ Label  standup                         │
│ ────────────────────────────────────── │
│ ask about the cache bust               │
│ ping ops re: certs                     │
│                                        │
│ Ctrl+/ editing keys  Ctrl+f find  …   Ln 2, Col 18 │
└────────────────────────────────────────┘
```

| Key | Action |
| --- | --- |
| type | The cursor starts in **Label** (one line, optional) |
| `Enter` or `Tab` (in Label) | Go to the body. So a quick note is `Ctrl+Shift+n`, `Enter`, type |
| `Enter` (in the body) | A new line, with the line's indent |
| `Ctrl+l` (in the body) | Back to Label (`Shift+Tab` outdents since 3.19.0) |
| `Ctrl+Enter` | Save and close (`Cmd+Enter` works too on macOS) |
| `Esc` | Save and close; opened from the Notes list, save and go back to it |
| `Ctrl+Shift+n` again | Save and close (with the panel behind another app: bring it back) |
| `Ctrl+Shift+h` | Tuck the panel away; `Ctrl+Shift+h` again (from any app) or `Ctrl+Shift+v` brings the note back |

The note is also saved one second after you stop typing, so nothing is
lost if Pluck stops.

### Editing

The body is a small editor (3.19.0): enough to keep snippets, find in
them and tidy them, without being a full one. `Ctrl+/` shows these keys
in the editor itself; `Esc` or `Ctrl+/` closes the list. `Cmd` works in
place of `Ctrl` on macOS.

| Key | Action |
| --- | --- |
| `Ctrl+f` | Find in the note: every match is lit, and the bar says `3 of 7`. `Enter` or `Ctrl+g` goes to the next, `Shift+Enter` or `Ctrl+Shift+g` to the previous (both wrap). Case doesn't matter. `Esc` closes the bar and leaves the match selected |
| `Ctrl+h` | Find and replace: `Tab` moves between Find and Replace; in Replace, `Enter` replaces the match and goes to the next, `Alt+Enter` replaces them all (`replaced 3`) |
| `Ctrl+d` | Duplicate the line, or every line the selection touches |
| `Ctrl+Shift+k` | Delete the line (or the lines selected) |
| `Alt+Up` · `Alt+Down` | Move the line (or the lines selected) up or down |
| `Tab` · `Shift+Tab` | Indent or outdent the line, or every line selected, by two spaces. With nothing selected, `Tab` puts two spaces at the caret. `Tab` never leaves the body |
| `Enter` | A new line that starts with the current line's indent |
| `Ctrl+Shift+l` | A `- ` bullet at the start of the line (again: removes it) |
| `Ctrl+Shift+x` | A `- [ ] ` box at the start of the line; again ticks it (`- [x] `), and again unticks it |
| `Ctrl+Shift+f` | Format JSON: the selection, or the whole note when nothing is selected, re-indented by two spaces, keys in their order, numbers and strings as written. Not JSON: the footer says `not JSON` and nothing changes |
| `Ctrl+c` · `Ctrl+x` · `Ctrl+v` | Copy, cut, paste. With nothing selected, copy takes the whole line (cut too). The global `Ctrl+Shift+c` copies the same way |
| `Ctrl+z` · `Ctrl+Shift+z` · `Ctrl+a` | Undo, redo, select all |
| `Ctrl+Shift+m` | Monospace for this note (for code and JSON). Each note remembers it |
| `Ctrl+Shift+w` | Wrap long lines, or let them run on and scroll sideways. On by default; it is one setting for every note (`note_wrap` in the config) |
| `Ctrl+Shift+e` | **Open in Kludge**, or in your own editor (below) |

The footer shows where the caret is, `Ln 3, Col 7 · 12 lines`, and how
many characters are selected when there is a selection. egui's editor
already moves by word (`Alt+Left`/`Alt+Right` on macOS, `Ctrl` elsewhere)
and to the line's ends (`Cmd+Left`/`Cmd+Right`, `Home`/`End`), and selects
with `Shift`.

**Open in Kludge, or your editor.** `Ctrl+Shift+e` writes the note to a
file only you can read (`0600`, in a `0700` folder of its own in the
temp directory; nowhere else) and opens it:

- with Kludge installed, `kludge <file>` in a Ply pane, where Open Kludge
  went last (else a new pane of the Ply window that is open, or a new
  session);
- without Kludge, `$VISUAL`, else `$EDITOR`, through your login shell, in
  the same Ply pane;
- without Ply (2.7.0 or newer), TextEdit.

Each time you save there, the note in Pluck takes the new text and is
saved as usual (an editor's last newline is dropped when the note had
none). When the editor exits, the file is deleted; a file left by a
Pluck that stopped meanwhile is deleted at its next start. The panel
closes when Ply comes forward, as it does for any other app; the note
is saved first. The footer says where it went (`open in Kludge: Ply
work · tab 3; saves come back here`). A new note with an empty label and body is not
kept; an existing note you empty stays (delete it from the list). A
note without a label is listed by its first line.

**The Notes list.** In the launcher, open **Notes**: newest change
first, each as its label, then in grey the start of its body and its
age (`now`, `5 m`, `2 h`, `3 d`, `4 w`). Typing filters on label and
body.

| Key | Action |
| --- | --- |
| `Enter` | Open the note in the editor (`Esc` there comes back here) |
| `Ctrl+Enter` | Paste the note's body into the app you came from, as a clip pastes (with "Paste on select" off, it goes to the clipboard) |
| `Ctrl+n` | A new note |
| `Ctrl+Backspace` | Delete the note; the footer says `deleted standup` |
| `Left` `Esc` | Back to the root |

Notes are stored encrypted in `~/.pluck/notes.json`, like the history.
Their text never goes into the log (it says `note saved (id 7, 42
chars)`).

## Tatami

If you use [Tatami](https://github.com/dhishumb/tatami) (the tiling
window manager), the launcher has a **Tatami** source: the list its own
`Alt+o` overview shows, every workspace by name on every monitor, each
with its windows under it. With Tatami's named workspaces this is one of
the two ways to switch (the other is `Alt+o`; Tatami has no numbered
keys). It appears when Pluck finds the `tatami` command in your `PATH`,
`~/.local/bin`, `/opt/homebrew/bin` or `/usr/local/bin` (macOS only).

```
┌──────────────────────────────────────────────────────────────┐
│ Search Tatami                                                │
│   mail            workspace · Built-in   1 window   shown    │
│   Mail            Inbox   mail · Built-in                    │
│   notes           workspace · Built-in   empty               │
│   code            workspace · DELL U2720Q   1 window   shown │
│ ▸ Code            main.rs   code · DELL U2720Q   focused     │
│   web             workspace · DELL U2720Q   2 windows        │
│   Google Chrome   Pull requests   web · DELL U2720Q          │
│ Enter show or focus  Ctrl+m move to a workspace  Ctrl+n new workspace  Ctrl+Backspace close
└──────────────────────────────────────────────────────────────┘
```

On a workspace's row the footer is `Enter show  Ctrl+n new workspace
Ctrl+r rename  Ctrl+Backspace delete`.

A workspace's row is its name, then in grey `workspace · <monitor>`, its
window count (`empty` for none) and `shown` when its monitor shows it.
A window's row is the app, then the window title, `<workspace> ·
<monitor>`, and `focused` or `minimized`. Rows are in the overview's
order (monitor left to right, then workspace). Typing filters on a
workspace's name or monitor, and on a window's app, title, workspace or
monitor. The list refreshes every 2 s while it is open.

| Key | Action |
| --- | --- |
| `Enter` | On a workspace: show it (on its own monitor). On a window: focus it (switching its monitor to its workspace) |
| `Ctrl+m` | On a window: move it to a workspace picked by name. The list becomes the workspaces (`move Code here`, `the window is here`); type to narrow, `Enter` moves it there without following it, `Esc` goes back. When what you typed leaves no workspace in the list, the list says `Enter: a new workspace chat, Code moved there` and `Enter` makes `chat` and moves the window into it |
| `Ctrl+n` | A new workspace: type its name in the search field (the hint says `New workspace, on the monitor Tatami calls current (the pointer's)`), `Enter` makes it and Tatami shows it there; `Esc` cancels |
| `Ctrl+r` | On a workspace: rename it. The field starts with its name; `Enter` renames, `Esc` cancels |
| `Ctrl+Backspace` | On a window: close it. On a workspace: delete it, after a second press within 3 s (`Ctrl+Backspace again within 3 s to delete workspace notes`) |
| `Left` `Esc` | Back to the root |

**Making, renaming and deleting workspaces.** A name is one word, as in
Tatami: at most 32 characters, no spaces, no `;`, not starting with `-`,
and not `next` or `prev`. Pluck checks it before it runs anything and
says what is wrong in Tatami's words (`` `my web`: a workspace name has no
spaces``); the field stays for another try. These run `tatami
workspace-new <name>`, `tatami rename-workspace <old> <new>` and `tatami
delete-workspace <name>` with the panel left open, off the drawing
thread; the footer then shows Tatami's answer (`workspace chat on
DELL U2720Q`, `workspace web is now www`, `deleted workspace notes`) or
its refusal as Tatami words it (`tatami: web has 2 windows; move or close
them first`, `tatami: notes is the only workspace on DELL U2720Q`, a name
another workspace has), and the list is read again. A new workspace goes
on the monitor Tatami calls current, which is the one under the pointer,
as for `tatami workspace-new` from a shell; Tatami shows it there at once.

A window moved to a new name runs `tatami focus --window-id <id>`, then
`tatami move-node-to-workspace <name>`, which makes the workspace and
moves the window in one command (a refusal leaves nothing made), then
`tatami rename-workspace <name> <name>`, which keeps it, as Tatami's own
overview does with a name typed there (a workspace made by a move alone
goes once it is empty). If that last step fails, the window is in the
new workspace, which is not kept; Pluck's log says so.

Showing a workspace and the window actions (focus, move, close) close
the panel first. A workspace is shown with `tatami
workspace <name>`; a window action runs `tatami focus --window-id <id>`
and then, for a move or a close, `tatami move-node-to-workspace <name>`
or `tatami close`. If Tatami is not running, the list is empty and the
footer says `tatami is not running`. With a Tatami from before named
workspaces the list works the same, its workspaces called by number.

**A hotkey for it.** Settings → Hotkeys → **Show Tatami windows**
(`tatami_hotkey` in `config.json`) opens the panel straight into this
list. It is **off** (empty) by default, because Tatami's own overview
holds `Alt+o`. To let Pluck take `Alt+o`:

1. Take `Alt+o` away from Tatami. The binding `"alt+o" = "overview"`
   comes from its preset: unbind it under `[keys]` in
   `~/.config/tatami/config.toml`, or delete that line if you keep your
   own keymap file, then run `tatami reload-config`:

   ```toml
   [keys]
   preset = "tatami"
   "alt+o" = []                    # Pluck's Tatami source takes it
   ```

2. In Pluck Settings → Hotkeys, set **Show Tatami windows** to `Alt+o`
   and leave the field.

Clearing the field turns the hotkey off again. If the `tatami` command
is not found, the hotkey is not registered and the log says so.

## Containers

With [Podman](https://podman.io) or Docker installed, the launcher has a
**Containers** source: your running containers, and a shell inside one
in a terminal window, like ssh. Pluck looks for `podman` in your `PATH`,
`/opt/homebrew/bin`, `/usr/local/bin` and `/opt/podman/bin`, and for
`docker` in your `PATH`, `/usr/local/bin`,
`/Applications/Docker.app/Contents/Resources/bin` and `~/.docker/bin`,
once when the daemon starts (macOS only). With neither, the source is
not in the launcher.

```
┌────────────────────────────────────────────────────────────────┐
│ Search Containers                                               │
│ ▸ searxng          searxng/searxng:latest   Up 16 hours  podman │
│   podman machine   podman-machine-default   running             │
│ Enter shell  Ctrl+l logs  Ctrl+s stop  Ctrl+a show all  Left back  │
└────────────────────────────────────────────────────────────────┘
```

Each row is the container's name, then in grey its image (without the
registry and any `@sha256:` digest), its status and, when both Podman
and Docker are installed, which one runs it. The newest started comes
first. A running Podman machine is listed last as `podman machine`.
Typing filters on name, image or the start of the id. The list says
`loading…` until the first answer and then refreshes every 2 s while it
is open; the CLIs run in the background, so the panel never waits for
them. When nothing runs, a grey line says `no running containers`.

| Key | Action |
| --- | --- |
| `Enter` | Open a shell inside the container in a terminal window (`bash` if the image has it, else `sh`) |
| `Ctrl+l` | Follow the container's logs (the last 200 lines, then new ones) in a terminal window |
| `Ctrl+s` | Stop the container; the panel stays open and the footer says `stopped <name>` |
| `Ctrl+a` | Show stopped containers too; again: running ones only |
| `Enter` (on `podman machine`) | `podman machine ssh` into the Podman VM |
| `Left` `Esc` | Back to the root |

**Stopped containers.** `Ctrl+a` lists them after the running ones,
newest created first, as `Exited 18 h ago` (or just `Exited` when the
engine does not know when), and the search field says `Search
Containers (all)`. The choice is saved (`containers_show_all`, also a
checkbox in Settings), so it sticks across opens and restarts. On a
stopped container `Enter` or `Ctrl+s` starts it (`started <name>`);
`Enter` again once it runs opens the shell.

**The terminal.** A shell, the logs and the machine's ssh open in the
first installed of Plyterm, Ghostty, kitty and Terminal, or in the one
picked in Settings → Containers → **Terminal** (`terminal` in
`config.json`: `auto`, `plyterm`, `ghostty`, `kitty`, `terminal`). The
panel hides first and the terminal takes the focus. In Plyterm the
window is a session named `pluck-<name>`; the command is typed into its
shell once that shell is up (a few seconds with a heavy shell
configuration), and when the command ends (`exit` in the shell, or
`Ctrl+c` on the logs) the window closes and the session is deleted. A
`pluck-…` session whose window you closed while it still ran is deleted
the next time Pluck starts, opens Containers or opens a terminal;
sessions with other names are never touched.
`Ctrl+c` in the container's shell stops what runs in the container, as
over ssh, and leaves the shell open.

**Podman and Docker together.** Docker can have a context that points
at the Podman socket, which lists the same containers; a container
Podman already listed (same id) is not listed again from Docker. If
Podman's VM is down the footer says `podman is not running`; Docker not
running while Podman works stays out of the footer (the log notes it
once per open). Only the default connection of each is listed; images,
pods, volumes and removing containers are not part of it.

**A hotkey for it.** Settings → Hotkeys → **Show containers**
(`containers_hotkey`) opens the panel straight into this list. It is off
(empty) by default; for example `Ctrl+Shift+d`.

## Kludge

With Kludge installed (Pluck looks for `kludge` in
your `PATH`, `~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin`
once when the daemon starts; macOS only), the launcher has a **Kludge**
source: Kludge's command-line quick access as menus and submenus. It
complements the command line rather than replacing it: anything with
many flags stays there.

```
┌──────────────────────────────────────────────────────────────┐
│ Search Kludge (local)                                          │
│ ▸ Profile: local      Kludge's active profile                  │
│   HTTP moved to the main menu                                  │
│ ▸ Notes                                                     3  │
│ ▸ Code index (kg)                                              │
│ ▸ Cloud                                                        │
│ ▸ DB                                                           │
│   Help                kludge --help                            │
│ ▸ Open Kludge         in one of your Ply sessions              │
│ Enter open   Ctrl+r reload   Left back   Esc                   │
└──────────────────────────────────────────────────────────────┘
```

The dim `HTTP moved to the main menu` row stands where Kludge's HTTP
used to be: `Enter` on it opens [HTTP](#http). It goes away in a later
release.

**Levels.** `Enter` or `Right` on a row with `▸` opens it; `Left` (with
an empty search field) or `Esc` goes back up one level, with the row
you were on highlighted again; from the top, back to the launcher (or
closed, when a hotkey opened it). The search field shows the way down,
`Search Kludge (local) › Code index (kg) › Search`, cut from the left
with `…` when it is long. A grey number at the right counts what is
listed below a group. A level loads the first time you open it (a grey
`loading…` row meanwhile; the panel never waits for Kludge) and is kept
while the source stays open; `Ctrl+r` loads it again. When Kludge
fails, the row shows the first line of its message, and `Enter` on it
shows all of it.

**Searching.** Typing searches everything loaded below the level you are
on and lists the matches with their path in grey on the right; clearing
the search brings back the level with the same row highlighted. Typing
at the launcher's root also finds Kludge's note titles (prefixed
`Kludge`); HTTP requests are found under [HTTP](#http) now (prefixed
`HTTP`).

**Asking Kludge.** Ask questions about your notes, code and HTTP history
("what does the ping endpoint answer"). **Ask Kludge…** (a row at
Kludge's top), typing at Kludge's top, and **Ask Kludge** in the root's
search all lead to the same list. As you type, the code search and the
note searches answer below (grouped Code, then Notes). The first row is
**Ask: *your question***. Only `Enter` on it asks Kludge's agent
(`kludge ask`, Kludge 6.10.0 or newer). That is one model call per
question you ask, never one per key you type.

With Kludge 6.12.0 the Ask row's hint names the agent that would
answer: `Enter: ask aalpaca from your notes, code and HTTP history`.
Pluck learns it from `kludge ask --dry-run --json` the first time you
type a question, then at most once a minute. The dry run retrieves
nothing and calls no model. With no agent the hint says so before you
ask: `no agent configured: set [search] ask_agent (kludge config
edit)`, or ``no agent `x` in [[agents]] ([search] ask_agent)`` when
`ask_agent` names an agent that is not there.

The answer streams into a run view. Kludge's notes come first, in grey:
`vectors unavailable: …; text matches only` when the embedder is down,
`ask: nothing in the store matched; answering without context`. Then
the answer, then the sources in grey: `code  fakeproj:main.py:1-5
fibonacci  0.43`, `note  Ping endpoint`, `http  GET http://…/ping
#1793849043217181`. Only code shows a score (its cosine). A note's and
an HTTP row's scores do not compare with it, so they are left out.

- `Ctrl+k` stops the answer. `Esc` goes back and leaves it running: the
  row's grey tag says `running 3 s`, and the footer says when it is done
  (`Ask: answered by tiny · sources note 6, code 8, http 1 · 2.4 s`).
- `Ctrl+c` copies the answer, kept out of Pluck's history.
- `Ctrl+Enter` asks again.

Once the answer ends, its sources are rows under the **Ask:** row,
tagged `Source · code 0.43`, `Source · note` or `Source · http`.

- `Enter` on a code source shows its lines (`kg show`), and
  `Ctrl+Enter` opens Kludge's editor at that file and line in a Ply
  session you pick (a new tab, with Ply 2.7.0), as on a code search hit.
- `Enter` on a note shows the note.
- `Enter` on an HTTP source shows that history entry (`kludge http
  history show`), with secret headers and token fields hidden until
  `Ctrl+e`. Kludge 6.12.0 masks them itself: Authorization keeps its
  scheme (`Bearer ••••••••`), Cookie, Set-Cookie and secret-named
  headers and secret JSON fields are masked in place, and `masked by
  Kludge` is in grey below. `Ctrl+e` then fetches the entry again with
  `--reveal`; it is masked again when you leave it or the panel hides.
  `Ctrl+c` copies the revealed entry without recording it in the
  history. With an older Kludge, Pluck hides what looks secret itself.

`Enter` (or `Ctrl+o`) on an **Ask:** row you already asked shows its
answer again. With nothing typed, **Ask Kludge…** offers **Last
answer: …**.

When Kludge cannot answer, the view says why, in Kludge's words, with
what to do: `Kludge could not answer: no agent configured: set [search]
ask_agent or add an [[agents]] entry (kludge config edit)`. Kludge picks
the agent from `[search] ask_agent`, else the chat's default, and gives
it 180 s, as Pluck does.

Kludge masks what it retrieves before the model sees it and leaves out
files whose names look secret. The question goes to Kludge on stdin, so
it never shows in `ps`. Pluck's log has only the exit code, the time,
the number of sources of each kind and the agent's name, never the
question, the answer or a source. With an older Kludge the Ask row is a
grey `Ask: needs a newer Kludge (update Kludge)` line at the bottom, and
the searches work as before.

**Details.** `Enter` on most rows opens a detail view in the list area:
Kludge's output, scrollable with `Up`, `Down`, `PageUp` and `PageDown`;
`Ctrl+c` copies all of it; `Left` or `Esc` goes back. Output over 1 MiB
is cut, with a grey `… truncated` line.

**Runs, in the panel.** Nothing in Kludge (or HTTP) opens a terminal.
Login, Logout and an index here, and HTTP's sends, collection runs,
imports and token fetches, run in the background with no
terminal attached, and their output streams into a run view in the
list area: a spinner and the time while it runs, then `exit 0 · 1.2 s`;
what Kludge prints on stderr is grey, colours are stripped. `Esc` goes
back without stopping it: the row's grey tag says `running 12 s`, then
how it ended, the footer tells you when it is done, and `Ctrl+o` on the
row (or `Enter` on Login, Logout and Index) shows it again. `Ctrl+k`
stops a run; `Ctrl+Enter` in a finished one runs it again. Time limits:
2 minutes for a send, a token or an import, 90 s for Login, 10 minutes
for an index or a collection run.

**Costs money: press twice.** A collection whose name has `REAL AWS` in
it (`cfaas-aws (REAL AWS - costs money - …)`) is never run or sent on
one key. The first `Ctrl+Enter` on it, or on a request in it, says
`costs money: Ctrl+Enter again within 3 s to run`; only a second one
within 3 s starts it.

**Hidden until you reveal.** A token, the value of an `Authorization`,
`Cookie` or `Set-Cookie` header (or any header named with `token`,
`secret` or `key`), and a JSON field named with `token`, `secret` or
`password` in a response are shown as `••••••••` and their last four
characters (only dots when shorter than 12). `Ctrl+e` reveals them in
that view and hides them again; leaving the view or closing the panel
hides them. `Ctrl+c` copies the real values whether revealed or not,
and Pluck's history skips anything copied with a secret in it. A token
is dropped when its view closes; none is ever written to the log.

| Menu | What it does |
| --- | --- |
| **Profile: local** | The profile Kludge's Cloud uses (`--profile`; `kludge_profile`). `Enter` lists `kludge profile list`; picking one saves it as `kludge_profile`; **Kludge's active** follows Kludge's own `[profiles] active`. The search field then says `Search Kludge (dev)`. |
| **Profile › *name* env** | After the profiles, one level per profile with its keys (`kludge profile show`, Kludge 5.19.0 or newer), in two groups, **HTTP** (the HTTP tab's `{{KEY}}`s) and **Env** (the environment of what a Kludge session starts). Each row is `KEY  value`; a secret value, or one Kludge hides because its name looks secret, shows as `••••••••` until `Ctrl+e`, which fetches the real values for that profile and hides them again on a second press, when you leave the profile's levels or when the panel closes. `Ctrl+c` copies a key's real value, kept out of Pluck's history. `Enter` edits a value: the search field becomes the value (dots for a secret until `Ctrl+e`), filled with the real value; `Ctrl+s` turns secret on or off; `Enter` saves it (`kludge profile set`, the value on stdin, never on a command line), `Esc` cancels. `Ctrl+n` in **HTTP** or **Env** adds a key: type its name (letters, digits and `_`, not starting with a digit), `Enter`, then its value as above. `Ctrl+Backspace` deletes a key once you press it a second time within 3 s (`kludge profile unset`). With an older Kludge the level says `needs a newer Kludge (update Kludge)` and nothing else. |
| **Notes** | **Search text…** and **Related (vector)…** (type, and `kludge notes search` runs after a short pause), then the category tree (`a/b/c` → nested levels; pinned notes first, then newest), then **Help**. `Enter` on a note shows its markdown (`notes show --raw`); `Ctrl+c` copies it. |
| **Code index (kg)** | The verbs of `kludge kg --help`, in its order. **Search** and **Symbol**: type, and the hits come back (a newer search stops the older one), in colour: the symbol, its kind in grey brackets (`[fn]`, `[class]`), the path in grey with the file's name in the text colour, the lines as a number, the score faint; `Enter` shows the symbol's lines (`kg show`), coloured and browsable (see [Browsing code](#browsing-code)), `Ctrl+Enter` asks which Ply session to open Kludge's editor at the line in (see **Open Kludge**), `Ctrl+c` copies `path:line`. **Show**, **Why**, **Neighbourhood**, **Links**: type the argument, `Enter` runs it. **Hub**, **Deps**, **Roots**: lists (a hub's and a dependency's names in the accent, paths grey, as is a hub's report). **Help**: Pluck's keys for the code index, then `kludge kg --help`. **Index**: `Ctrl+Enter` indexes a root (or all) in a run view. |
| **Cloud** | **Login** runs `kludge cloud login` in a run view: it gets the profile's credentials (stored ones while they are valid, else the login command) and stores them, with no AWS call, then says `logged in: dev · stored · expires in 54m` (`static keys` for fixed keys) and the Cloud levels reload. A login command that asks for something (MFA) fails there with its message; use the command line for it. **Logout** removes the stored credentials; S3 and DynamoDB list only the buckets and tables the profile names (Kludge's `cloud s3 ls` and `cloud ddb ls`); **S3** (buckets, then one level per `/`; `Enter` on a key shows it when it is text under 1 MiB), **DynamoDB** (tables, then the first 50 items; `Enter` shows one as JSON), **Valkey** (keys; `Enter` shows a value), **Vault** (paths only; values are never read). All read-only. Without credentials each shows Kludge's message. 3.31.1: "can it have wildcard search within a folder?" At an S3 bucket or prefix, typing `*` or `?` searches that folder's names, its keys and its subfolders: `*` is any run of characters, `?` one, case ignored, the whole name matched (`*.json` ends in `.json`, `report-2026*` starts with it), and never across a `/` (the folders below are not searched). The first wildcard at a folder lists all of it (`kludge cloud s3 ls <bucket/prefix> --all --json`; `searching all keys…` meanwhile), since a plain listing is one page; that listing is then the folder's rows and later wildcards there reuse it. `Ctrl+r` goes back to one page. Text without `*` or `?` filters as before. The search field's hint there ends `* and ? match names in this folder`. 3.32.0: a folder still shows one page, and when S3 may have more keys its last row says `More keys may follow: Enter lists the whole folder` (Kludge says so when S3 has another page; a Kludge that says nothing gets the row when the page is S3's whole page of 1,000). `Enter` on it lists the folder whole (`cloud s3 ls <bucket/prefix> --all --json`, once, on a thread; the row reads `listing the whole folder…` meanwhile) and that listing becomes the folder's rows, as a wildcard's does. A wildcard that starts with text lists only the keys that start with it: `report-2026*` runs `cloud s3 ls <bucket>/<prefix>report-2026 --all --json`, not the whole folder, and the folder keeps its page; a longer start reads the same listing. S3 compares that start as typed, case and all, so when no key or subfolder starts with it (`report-2026*` where the keys are `Report-2026…`), Pluck lists the whole folder instead, once, and matches in any case as before: `report-2026*` still finds `Report-2026-11.JSON`, and the footer says `no keys start with "report-2026"; searched the whole folder`. A start with hits runs nothing more. A wildcard that starts with `*` or `?`, or has a `/` before its first `*` or `?`, lists the whole folder as before, and once a folder is listed whole every wildcard reads that. |
| **DB** | `kludge db list`: one level per table, its rows and size in grey (the full-text indexes are not tables); a vector table also shows the dimension and model that wrote it (`403 rows  1.3 MiB  (768-dim, nomic-embed-text)`, Kludge 6.8.0 or newer). `Enter` on a table lists its rows (`kludge db rows`, Kludge 6.2.0 or newer), 200 at a time: each row is its key, then its size and the start of its value (`812 B · {"env":…`), or `••••••••` when Kludge masked a secret in it. The search field shows the table's rows and size (`… › DB › env/profiles · 5 rows  4.2 KiB`). Typing lists the keys that start with what you typed (Kludge filters, after a short pause). A last **more…** row loads the next 200 with `Enter`. A key that is not text shows as Kludge gives it, `hex:` and its bytes; the 8-byte time keys of `http/history` also show their time in grey (`2026-11-04 04:20:19 UTC · 1.3 KiB · ••••••••`), and typing `hex:` and digits lists the keys that start with them. `Ctrl+c` on a row copies its key. `Enter` on a row shows its value (`kludge db get`), pretty JSON when it is JSON; a value Kludge masked (cloud credentials, OAuth tokens, a profile's secrets and cookies, HTTP headers and parameters, any field whose name looks secret) is hidden until `Ctrl+e`, which fetches it with the secrets (`--reveal`) and hides it again on a second press or when you leave the view or close the panel. `Ctrl+c` there copies the real value, fetched with the secrets when only the masked one is shown, and kept out of Pluck's history. A value over 1 MiB is cut in the view (`… truncated`); `Ctrl+c` copies all of it. Nothing that deletes, drops or compacts is offered. With an older Kludge a table's level says `needs a newer Kludge (update Kludge)` and nothing else. |
| **Help** | In every group: that group's `kludge <group> --help`. |
| **Open Kludge** | Where to open Kludge. With Ply 2.7.0 or later it opens in a **new tab**, never typed into a pane that is there (`ply run <session> --tab --cwd <dir> -- kludge [<file>:<line>]`): from a code hit, first the Ply sessions with a pane inside the hit's root (`demo · tab 1 · ~/src/demo · idle`: the pane, where it is, and `idle` when only its shell runs there), then your other live sessions, most recently used first, then the sessions on disk (Ply brings one back), then **New Ply session demo in ~/src/demo**, named after the root and made unique (`demo-2`); type a name to get a row for that session instead. The tab opens in the root (in your home for Open Kludge itself). The place you picked last for that root is highlighted, so `Enter` twice opens it there again. With Ply 3.3.0 the pane rows of the Issei picker (`new pane next to <session> · tab N …`, see [Issei](#issei)) come first here too. There is no "here in Pluck" choice for the editor. With an older Ply, the level lists your sessions (`ply ls`; Pluck's own `pluck-…` ones left out), each marked `window open` or `no window`, and says `Ply 2.7.0 or later runs this in a Ply tab`; `Enter` types `kludge` (or `kludge <file>:<line>`) into that session's focused pane with `ply send` and brings Plyterm forward, so pick a session at a shell prompt. With no session open (or no Plyterm) it says `no Ply session open: start one in Plyterm first`. |

**When a search is empty, partial or failed.** A search never shows a
blank list. Kludge's own line comes first, grey. When the embedder does
not answer, or its model is missing, Kludge 6.8.0's code search (and
Neighbourhood) still gives its full-text hits: a grey `kludge: vectors
unavailable: <why>; text matches only` row sits above them. The related
note search has no such fallback in 6.8.0, so it shows Kludge's error
instead (`notes search --related: embed: …`, `` `notes/items` holds
768-dim embeddings, the query has 2048 ``). Kludge 6.11.0 falls back to
text matches there too. The hits it falls back to show `text` in place
of a score (`Code · function text`, `Notes · text`), since they were
matched on words, not meaning. A second grey row may follow with what
Pluck asked Kludge about it:

- `re-embedding notes/items for nomic-embed-text: 19% (77/404)… results
  may be partial until it ends`: the Kludge server found the table
  written by another model and is re-embedding it by itself (`kludge
  server status`, read as `--json` from Kludge 6.11.0). While it runs,
  every vector search asks again, so the row follows the progress and
  goes away when it is done. For the code index, Kludge's own grey line
  says it (`index: re-embedding (1/2 repos, 59/307 chunks) - results may
  be partial until it ends`).
- `embeddings check: notes/items written by ollama nomic-embed-text at
  768-dim, the active model makes 2048; start or restart the server …`:
  with no server re-embedding, an empty or failed vector search runs
  `kludge embeddings check` (at most once a minute, since it embeds a
  probe) and shows what it found about that table, with Kludge's fix.

`Enter` on any of these rows (`Enter: check embeddings`) opens **Check
embeddings**, `kludge embeddings check --json` as readable rows: the
embedder and its probe (`embedder  ollama nomic-embed-text (768-dim),
probe ok in 35 ms`), one row per vector table starting with `ok`,
`empty`, `unknown`, `MISMATCH` (with Kludge's reason) or, from Kludge
6.11.0, `re-embed` with how far the server is (`re-embed
notes/items  403 rows  768-dim  nomic-embed-text: 37% (153/403)…`), the
verdict, what the server is re-embedding when it is, and Kludge's fix.
While the server re-embeds, 6.11.0's verdict is `re-embedding by the
server: …`. That is healthy and in progress, not a mismatch, so the fix
line says `none needed`. Exit 1 is
how Kludge reports a mismatch, so the view shows it as an answer, not an
error, and the footer sums it up (`kludge embeddings check: MISMATCH ·
ollama llama3.2:1b (2048-dim) · mismatched: notes/items`). A Kludge
whose check has no `--json` shows its text; one with no check at all
says `needs a newer Kludge (update Kludge)`.

**Check Kludge** (the last row of Kludge's top) and `pluck doctor
kludge` also run the check, `kludge server status` and `kludge ask
--dry-run --json`. Each adds one line: `embeddings: MISMATCH · ollama
llama3.2:1b (2048-dim) · mismatched: notes/items`; `server: running ·
embeddings ollama nomic-embed-text (768-dim), remote · re-embedding
notes/items …`; `ask: available (agent aalpaca, ollama, from chat
default)` (the agent, its kind, and where Kludge chose it: `--agent`,
`[search] ask_agent` or `chat default`), or Kludge's reason there is
none (`ask: no agent configured: …`). With Kludge 6.10.0 or 6.11.0 they
run `kludge ask --help` instead and say `ask: available (agent tiny)` or
`ask: needs a newer Kludge`; the agent is then `[search] ask_agent`,
read from the file `KLUDGE_CONFIG_PATH` names, or else from `kludge
config export config`. They never run a real ask, which would cost a
model call. They never show the probe's error, the
store's path or anything from a note.

Every call runs `kludge` directly (no shell) in the background with a
time limit; the log notes the verb, exit code and time
(`kludge: http ls exit 0 in 38 ms`), never what it printed. Only
`Ctrl+Enter`, Login, Logout, token fetches, Open Kludge, the imports and
a profile key's save or delete change anything.

**A hotkey for it.** Settings → Hotkeys → **Show Kludge**
(`kludge_hotkey`) opens the panel straight into Kludge. It is off
(empty) by default; for example `Ctrl+Shift+k`.

### Browsing code

Since 3.20.0 a code hit's lines (`Enter` on a **Search** or **Symbol**
hit, or on an answer's code source) are drawn like a small read-only
editor, with the same keys as [Browsing JSON](#browsing-json) where they
mean the same thing. Each line has its number in a grey gutter. The
hit's line (the symbol's declaration, or the line the hit names) is lit
in the accent and the view opens on it, in the middle. A hit with no
symbol shows its snippet the same way, numbered from its line.

The code is coloured by the file's extension, lightly: keywords, strings,
comments, numbers, and types and capitalised names. Pluck knows Rust,
Python, JavaScript and TypeScript, Go, Java, Kotlin and C#, shell, TOML,
YAML and JSON; anything else is plain. A comment or a string that runs
over several lines (a block comment, a Python docstring, a Rust raw
string) stays coloured on every line. The colours are worked out once
when the lines arrive, not on every frame, and code over 5,000 lines is
shown plain.

Blocks fold by indentation: a line with lines indented under it (a
function, an `if`, a class) gets a marker, and folding it hides them and
the `}` that closes them, reading `fn main() {…}  12 lines`. Notes that
link the symbol, and what Kludge said (`the file has changed since it
was indexed`), are below the code, without numbers.

| Key | Action |
| --- | --- |
| `Up` · `Down` · `PageUp` · `PageDown` · `Home` · `End` | Move the cursor line |
| `Shift` with any of those | Select lines, from where the cursor was |
| `Left` | Fold the block at the cursor, or go up to the block it is in. With nothing to fold or climb, back, as always |
| `Right` · `Enter` | Unfold, or go into the block · fold or unfold the one at the cursor |
| `Ctrl+-` · `Ctrl+=` (or `Ctrl+0`) · `Ctrl+1` .. `Ctrl+4` | Fold everything · unfold everything · show that many levels |
| `Ctrl+f` | Find: matches lit everywhere, `2 of 5`; `Enter` or `Ctrl+g` next, `Shift+Enter` or `Ctrl+Shift+g` previous, `Esc` closes the bar. A match inside a fold opens it |
| `Ctrl+y` | Copy the cursor's line, or the lines selected |
| `Ctrl+p` | Copy where it is: `repo/path:line` (`python/main.py:23`), the cursor's line |
| `Ctrl+c` | Copy all the code (not the notes below it) |
| `Ctrl+Shift+e` | Open Kludge at the cursor's line: `kludge <file>:<line>` in the Ply place you pick, as `Ctrl+Enter` does |
| `Ctrl+Enter` | Open Kludge at the hit's line (as before) |
| `Alt+Down` · `Alt+Up` | The next or previous code hit of the same list, shown in place; its row is selected when you go back |

The footer shows the main ones: `Ctrl+f find   Ctrl+y line   Ctrl+p
path   Ctrl+Shift+e Kludge here   Alt+Down next hit   Ctrl+c copy`.
**Code index (kg) › Help** lists them all before Kludge's own help.

### The hit preview

Since 3.21.0 a list of code hits (**Search**, **Symbol**, an answer's
code sources) shows the hit under the cursor without opening it. At the
usual width the preview sits below the list and the panel grows by six
rows; from 960 points wide it sits to the right of the list. Its first
line is the symbol in the accent, its kind in grey (`function`,
`method`, `class`), then where it is. Below that is its code, numbered
and coloured as in [Browsing code](#browsing-code), as many lines as
fit, then a grey `… 12 more lines`. When Kludge says which lines of a
chunk are the symbol you searched for (a method inside its class's
chunk), those lines are lit. A chunk that is in no symbol says `outside
any symbol`. `Enter` and the code view work as before.

Nothing runs as you move the cursor: a search's hit already holds its
code. A **Symbol** hit holds only its signature, so after the cursor has
rested on it for a moment Pluck asks Kludge for its lines once
(`kludge kg show`) and keeps them. Kludge's search does not give the
signature of the function a chunk sits in, only its name and kind, so
the header shows those.

Hit rows read file first: `main.rs:20-28` in the text colour, then
`repo › src/sources/` in grey, the repo by its name, never its full
path. When the row is narrow, the middle directories go first
(`src/…/kludge/`, then `…/kludge/`), then the directories, then the end
of the repo's name. Hover a row for its whole `repo/path:line`, and
`Ctrl+p` on it copies that (`Ctrl+c` still copies the full path on
disk). The code view's header reads the same way.

## HTTP

With Kludge installed, the launcher has an **HTTP** entry beside Kludge
(3.18.0; before that it was a row inside Kludge). It is the same `kludge`
CLI, so it is present whenever `kludge` is found, and it has a hotkey of
its own: `http_hotkey`, set in Settings › Hotkeys › **Show HTTP**; empty
(the default) is off. It has its own profile, `http_profile` (Settings ›
HTTP › Profile); a config from before 3.18.0 starts with
`kludge_profile`. `http_import_collection` replaces
`kludge_import_collection`, which still loads. Levels, searching, details,
runs, hidden values and the press-twice rule for `REAL AWS` collections
work as described under [Kludge](#kludge).

```
┌──────────────────────────────────────────────────────────────┐
│ Search HTTP (local)                                            │
│ ▸ Profile: local      Kludge's active profile                  │
│ ▸ Collections                                              48  │
│ ▸ Token presets                                                │
│ ▸ History                                                      │
│ ▸ Providers                                                    │
│ ▸ Flows                                                        │
│   Import curl                                                  │
│ ▸ Import file…                                                 │
│ ▸ Import from a link… an OpenAPI or Swagger link               │
│ ▸ Export a collection… Postman, curl or Hurl, into ~/Downloads │
│   Help                kludge http --help                       │
│ Enter open   Ctrl+r reload   Left back   Esc                   │
└──────────────────────────────────────────────────────────────┘
```

| Menu | What it does |
| --- | --- |
| **Profile: local** | The profile HTTP uses (`--profile`). `Enter` lists `kludge profile list`; picking one saves it as `http_profile`; **Kludge's active** follows Kludge's own `[profiles] active`. |
| **Collections** | Your collections, folders and requests (`kludge http ls`). `Ctrl+Enter` on a collection or folder runs every request in it (`kludge http run`, with `--env <profile>` when you picked one under Profile) into a run view: a line per step (`PASS  GET  ping  200  0 ms`), then `run …: 1 passed, 1 failed`, which the footer repeats; `Ctrl+o` shows the last run; its grey tag says how it ended. On a request: `Enter` opens it ready to edit (3.30.0: **Edit and send**, below; Kludge 7.3.0), and `Ctrl+Enter` there sends it; `Ctrl+d` in the form shows it as it would be sent, `{{KEY}}` resolved and secrets masked (`http show`), which is what `Enter` shows with an older Kludge; `Ctrl+e` there shows it with the secrets (`http show --reveal`), and `Ctrl+c` copies it that way; `Ctrl+Enter` on the row sends it at once (`http send -i`) into a run view, the headers and body as received with auth headers and cookies hidden — never `Enter`, because some requests cost money; `Ctrl+o` shows the last send; `Ctrl+c` copies it as curl; `Ctrl+t` copies its bearer token. |
| **Token presets** | The profile's token presets (`kludge http presets`): each with its expiry, grant and host (`expires in 54m · client_credentials · login.example.com`, or `no token cached`). `Enter` fetches the token (`http token --preset`, Kludge caches it so later sends are fast) and shows it, hidden until `Ctrl+e`, with its source and expiry; `Ctrl+c` fetches it and copies it; **Fetch all** fetches each in turn (`3 fetched, 1 failed`). A copied token or curl command is kept out of Pluck's history. With a Kludge older than 5.18.0 the level says `needs a newer Kludge (update Kludge)`. |
| **History** | The last 50 sends (`kludge http history -n 50 --json`), newest first. `Enter` shows one, with its secrets hidden until `Ctrl+e`. |
| **Providers** | Kludge's runprovider bodies (below). |
| **Flows** | (3.37.0, Kludge 8.9.0) Every collection's flows, a section of their own like Providers (below, **Flows**). With an older Kludge the row says `Flows needs Kludge 8.9.0 (this is 8.1.0); a request's flows are under it in Collections`. |
| **Import curl** | Opens the **Import curl form** (below). Its grey text names the newest curl command on your clipboard by method and URL only (`from the clipboard: POST https://api.example.com/items?…`; headers and body can hold tokens, so they are never shown). A curl command is text that starts with `curl ` once trimmed (a `$ ` prompt in front is fine); clipboard Secrets are never offered. In the **Clipboard**, `Ctrl+i` on such an item opens the form on that one (the footer shows the key only on a curl command, and only with Kludge installed); `pluck import-curl` opens it from a terminal. |
| **Import file…** | Type a path (`~` works) for an **Import …** row, or pick one of the files offered below: what `kludge http import` takes in `~/Downloads` and `~/Desktop` (and one folder level below), changed in the last 30 days, newest first — `.json` exports from Postman or Insomnia, OpenAPI `.yaml`/`.yml`, `.har`, Bruno folders (with a `bruno.json`), and (3.37.0) a `.sh`, `.curl` or `.txt` holding a curl command. A `.json` or `.yaml` is offered only when its start looks like such an export, a `.sh`, `.curl` or `.txt` only when it starts with `curl`. With Kludge 8.9.0 a curl of an `executeFlow/<id>` or `previewWorkflow/<id>` URL becomes a flow (`imported flow <id> into cfaas (curl)`), never a request, and Flows lists it. Typing filters them. `Enter` imports into a run view (`imported Fake API (OpenAPI 3): 4 request(s), 1 folder(s)`), then HTTP loads again with the new collection; on a Bruno folder `Ctrl+Enter` imports it linked (`--link`: Kludge re-reads it later). The first time, macOS may ask whether Pluck may read Downloads and Desktop. |
| **Import from a link…** | (3.24.0, Kludge 7.7.0) Type or paste a link to an API's definition, such as `http://localhost:8000/docs`, then `Enter` on **Import …**: `kludge http import <link> --json`, the link passed as it is, never through a shell. Typing runs nothing. The row then reads `Imported Orders API: 12 added, 3 updated, 1 removed, 4 kept`, and `Enter` on it opens the collection. When the link answers 401 or 403, the level shows Kludge's line and offers your token presets (`kludge http presets`), each with `cached, 12m left` or `fetches a token`; a preset that does not resolve shows dim with Kludge's reason and cannot be picked; with none, the level says the profile has none. `Enter` on a preset imports again with `--preset <PREFIX>`. **Paste a token** turns the search field into a hidden field (`Ctrl+e` shows it); the token you copied last (a JWT, or a long string with no spaces) is already in it, still hidden, and the hint says so. Type over it to use another. `Enter` imports with `--token -`: the token goes on stdin, never on a command line, never in Pluck's log, and is never saved. A link must start with `http://` or `https://`. With an older Kludge the row says `needs Kludge 7.7.0`. |
| **Export a collection…** | (3.26.0, Kludge 8.1.0) "now that i have an import i need export :)". Pick a collection, then **Postman** (a Postman v2.1 `.postman_collection.json`) or **curl** (a `.sh` with one commented curl per request). Pluck runs `kludge http export <collection> --format postman\|curl --out <path> --json`, where `<path>` is a free name in `~/Downloads`: `flows.postman_collection.json`, then `flows-2.postman_collection.json`, `-3` and so on. It never overwrites (never `--force`); if another app takes the name meanwhile, the next one is tried once. The footer says `exported 2 requests (2 entries) to /Users/you/Downloads/…` and, when Kludge left secrets out (they are written as `{{NAME}}` with no value), `left out: API_KEY, OKTA_TOKEN (set them after importing)`. The path is copied to the clipboard. With an older Kludge the row says `Export needs Kludge 8.1.0 (this is 8.0.0)` and nothing runs. 3.27.0: **Hurl** (a `.hurl` file, Kludge 8.2.0) after curl: `--format hurl`, `flows.hurl`, then `flows-2.hurl` …, the same rules and the same footer; with Kludge 8.1.0 its row is grey and says `Hurl needs Kludge 8.2.0 (this is 8.1.0)`, and nothing runs. |
| **Profile › *name* env** | After the profiles, one level per profile with its keys (`kludge profile show`, Kludge 5.19.0 or newer), in two groups, **HTTP** (the HTTP tab's `{{KEY}}`s) and **Env** (the environment of what a Kludge session starts). Each row is `KEY  value`; a secret value, or one Kludge hides because its name looks secret, shows as `••••••••` until `Ctrl+e`, which fetches the real values for that profile and hides them again on a second press, when you leave the profile's levels or when the panel closes. `Ctrl+c` copies a key's real value, kept out of Pluck's history. `Enter` edits a value: the search field becomes the value (dots for a secret until `Ctrl+e`), filled with the real value; `Ctrl+s` turns secret on or off; `Enter` saves it (`kludge profile set`, the value on stdin, never on a command line), `Esc` cancels. `Ctrl+n` in **HTTP** or **Env** adds a key: type its name (letters, digits and `_`, not starting with a digit), `Enter`, then its value as above. `Ctrl+Backspace` deletes a key once you press it a second time within 3 s (`kludge profile unset`). With an older Kludge the level says `needs a newer Kludge (update Kludge)` and nothing else. |
| **Help** | `kludge http --help`. |

### Flows (3.26.0)

"i have a collection to run workflows. the endpoints are two
excuteFlow/{{flowid}} and previewFlowid{{flowid}}. i need a way to
persist something like name of flow/ flowid, requestbody and headers.
... selecting each of them would give me a list of flow names that i
have selected." With Kludge 8.1.0 a collection can keep **flows**
(Kludge's entries): a name, vars (`FLOW_ID=1234`), a body and extra
headers, kept beside the collection, never as a request.

- **Which requests.** When you open a collection, Pluck asks Kludge once
  which flows it has (`kludge http entries <collection> --json`; again
  only after HTTP lists again). With any, each of its requests opens a
  level (its grey tag reads `flows`) instead of its details. Kludge
  decides which flows apply to a request (those whose vars its URL
  uses), so `executeFlow/{{FLOW_ID}}` and `previewFlow{{FLOW_ID}}` list
  the same ones. A collection without flows is as before.
- **The level** (`kludge http entries <request> --json`, once when you
  open it): **As saved** first, then a row per flow, its vars in grey.

  | Key | On a flow | On **As saved** |
  | --- | --- | --- |
  | `Enter` | (3.30.0) open it ready to edit: Edit and send, filled from the flow (`http show <request> --entry <name> --json`), sent with `--entry <name> --edit -`; the Auth row as always; `Ctrl+d` there shows it as sent (`http show <request> --entry <name>`) | open the request ready to edit |
  | `Ctrl+Enter` | send it with the flow at once (`kludge http send <request> --entry <name>`), into a run view, as any send | send the request as saved |
  | `Shift+Enter` | the same as `Enter` (before 3.30.0 the only way) | the same as `Enter` |
  | `Ctrl+Backspace` twice | delete the flow (`kludge http entries delete <collection> <name>`) | — |

  The rule everywhere: `Enter` shows the request ready to edit, and
  `Ctrl+Enter` sends. On the request's own row `Enter` lists its flows,
  `Ctrl+Enter` still sends it as saved, and `Ctrl+Shift+Enter`, `Ctrl+c`
  and `Ctrl+Shift+e` work as before. A value
  Kludge masks (`********`) stays masked; Pluck never asks for
  `--reveal`.
- **Adding one** is importing a curl into the collection (see the Import
  curl form).

**3.37.0, Kludge 8.9.0: Flows is a section of its own.** "it should be
similar to providers in its own section. when i select excuteflow or
preview i should be asked which flow and shown a list" (the user).

- **HTTP › Flows** lists every collection's flows (`kludge http flows
  --json`): `name · collection · FLOWID` (`nightly-sync · flows · 1234`).
  A flow that fills one request is that request with the flow: `Enter`
  opens Edit and send filled from it, `Ctrl+Enter` sends with it. A flow
  that fills several (`executeFlow` and `previewWorkflow` both use
  `{{FLOWID}}`) reads `fills 2: Enter asks which`; `Enter` lists them
  (`kludge http flows targets <collection> <name> --json`, `POST
  {{BASE}}/executeFlow/{{FLOW_ID}}` in grey), and on one, `Enter` and
  `Ctrl+Enter` are as above. `Ctrl+Backspace` twice deletes the flow
  (`kludge http flows delete <collection> <name>`), from its row or a
  target's; Flows lists again.
- **Saving the body back to a flow** is not offered: Kludge has no verb
  that saves an entry's body (Providers' `Ctrl+s` saves through `http
  providers save`). Edit and send sends what you typed once and saves
  nothing.
- **Collections**: only the requests a flow fills open a level (from
  `http flows --json`'s targets); `listFlows` in the same collection is a
  plain request again. The level is as above (As saved, then the flows).
- **After Import curl** of a flow, the panel opens HTTP › Flows with the
  new flow highlighted (before, the request it was added to), and the
  footer says `added flow <name> to <request>`.
- With a Kludge older than 8.9.0 everything is as in 3.26.0.

### Sends, formatted

A send's view (`Ctrl+Enter` on a request) shows the status line, then
each response header on its own line, then the body. A body is shown as
pretty JSON when its content type says JSON or when it parses: two-space
indent, keys in the order they came, in muted colours (keys, strings,
numbers, `true`/`false`/`null`, and dimmer punctuation). A body over 2 MB,
or one that is not JSON, is shown as it came, with a note for the 2 MB
case. The view is cut at 1 MiB with `… truncated`. Kludge's own stderr
notes are dim below the body.

Secrets stay masked as before until `Ctrl+e`: secret headers and now
every secret-named JSON field. `Ctrl+c` copies the body as received and
`Ctrl+j` the pretty form (not `Ctrl+Shift+c`: that is the global copy
chord). Both are kept out of the clipboard history when something was
masked.

### Browsing JSON

Since 3.19.0 a JSON body in HTTP or Kludge (a send's view, a provider's
body, a history entry's response, a DB value) can be folded, walked and
searched. Each object and array has a marker; click it, or use the keys.
A cursor line shows where you are. A body over 2,000 lines opens with
its arrays of more than 50 items folded. A folded line reads
`"items": […],  40 items` or `"user": {…},  3 keys`. Colours and masks
are as above. A body over 2 MB is still shown as it came.

| Key | Action |
| --- | --- |
| `Up` · `Down` · `PageUp` · `PageDown` · `Home` · `End` | Move the cursor line |
| `Left` | Fold the object or array at the cursor, or go up to its parent. With nothing to fold or climb, back, as always |
| `Right` | Unfold, or go down to the first child |
| `Enter` | Fold or unfold the one at the cursor |
| `Ctrl+-` · `Ctrl+=` (or `Ctrl+0`) | Fold everything · unfold everything |
| `Ctrl+1` .. `Ctrl+4` | Show that many levels; deeper ones folded |
| `Ctrl+f` | Find: matches are lit everywhere, the bar says `2 of 5`; `Enter` or `Ctrl+g` next, `Shift+Enter` or `Ctrl+Shift+g` previous. A match inside a fold opens it. `Esc` closes the bar. Until `Ctrl+e`, what is masked is searched as it shows |
| `Ctrl+y` | Copy the value at the cursor: a string without its quotes, a number as written, an object or array pretty |
| `Ctrl+p` | Copy its path, jq style: `.data.items[3].id` |
| `Ctrl+c` · `Ctrl+j` | The whole body, as received · pretty (as before) |
| `Ctrl+Shift+e` | The JSON in Kludge, for its own folding and vim search |

A copied value or path is always masked where the view masks it, revealed
or not: copying never shows a secret. (`Ctrl+c` and `Ctrl+j` copy the
real body as before, kept out of the history.)

Since 3.21.0 the same view is everywhere JSON shows, not only in HTTP:
Kludge's **Cloud** (an S3 object, a Valkey value, a DynamoDB item), a
**DB** value, a Kludge note, any detail whose text is JSON, and the
read-only views below of a clipboard item and of a note. Each is pretty
and coloured as a send's body, with the same masks, and `Ctrl+j` copies
it pretty where the view offers it. A string inside the JSON that is JSON
itself (a DynamoDB attribute, a Valkey value holding a JSON document) is
shown formatted below the block, under a grey line naming it by its path:
`.payload: formatted from a JSON string`. A value that is one JSON string
holding JSON starts with `formatted from a JSON string`. Each is a block
of its own: it folds, and `Ctrl+y`, `Ctrl+p` and `Ctrl+Shift+e` work on
it. A string whose JSON holds a secret (a `password` or `token` field) is
masked on its own line too, and a string whose name says secret is never
expanded. A DB value you reveal with `Ctrl+e` is formatted with every
piece of it secret: shown, but masked in every copy the view makes.
Vault values are still never read. A secret that runs over several lines
(a clipboard secret, a DB value Kludge masked) is shown whole and masked
until `Ctrl+e`, and only then browsed. `Ctrl+Shift+e` from a view outside
Kludge opens Kludge's place picker the same way.

**A clipboard item or a note as JSON.** `Ctrl+o` on a text item in the
clipboard, or on a note, shows it read-only in this view (the footer says
`Ctrl+o view JSON` when it looks like JSON); text that is not JSON shows
as it is. It is for reading only: what is stored, what `Enter` pastes and
the note itself stay exactly as they were. `Ctrl+c` there copies the text
as it is stored.

`Ctrl+Shift+e` writes the JSON block at the cursor, pretty and masked, to
a private temp `.json` file (as for a note above) and offers the places
of Ply's picker; `Enter` opens `kludge <file>` there. Nothing comes back
from Kludge. The file is deleted 30 seconds after Kludge starts on it
(it has read it by then), or at Pluck's next start if no place was
picked. It never holds an unmasked secret.

### Open a request in Kludge

`Ctrl+Shift+e` on a request (or in its details) opens it in Kludge's
HTTP tab, in a Ply place you pick: with Kludge 7.4.0 or newer `kludge
--tab http --request <collection/folder/name> --profile <HTTP's
profile>` (the request itself; nothing is sent or saved; a path Kludge
does not find still opens the tab), and before 7.4.0 `kl http`, the tab
alone, with `Kludge 7.4.0 opens the request itself` in the footer.

### Edit and send

3.30.0: "when using http once i get to the point where i see the
request i am trying to run, i cant edit it at run time". `Enter` on a
request (or a flow, or **As saved**) opens a form to send it once with
changes; `Ctrl+Shift+Enter` on a request, or in its details, does the
same. It needs Kludge 7.3.0 or newer; with older, `Enter` shows the
request as sent (as before 3.30.0) and `Ctrl+Shift+Enter` says `Edit and
send needs Kludge 7.3.0 (this is 7.2.0)`. Left alone, the form sends
the request as saved, so `Enter` then `Ctrl+Enter` sends it as it is.
The fields, top to bottom:

| Field | What it is |
| --- | --- |
| **Auth** | (3.24.0, Kludge 7.7.0) How this one send authenticates. `Left` and `Right` cycle: **As saved** (`bearer (preset QA, from collection Orders API)`), each other token preset of the profile with its expiry, and **Paste a token**, which adds a hidden field holding the token you copied last (type over it to use another). A preset or pasted token goes to Kludge in the edit on stdin (`{"auth": {"preset": "QA"}}`, `{"auth": {"bearer": "…"}}`), for this send only; nothing is saved. When Auth is not As saved, the `Authorization` header row is dim, tagged `set by Auth`: Kludge's auth wins over it. A token field still holding `********` is refused before anything is sent. With an older Kludge there is no Auth row. |
| **Method** | The request's method. |
| **URL** | Its URL, `{{KEY}}`s kept. |
| **Headers** | One row per header of the request itself; a disabled one carries an `off` tag. |
| **Also sent** | Read-only: the headers the collection and folder add. |
| **Body** | The body, pretty when it is JSON. A form or multipart body is read-only. |

| Key | Does |
| --- | --- |
| `Tab` · `Shift+Tab` | Next field · previous field |
| `Left` · `Right` | On Auth: the previous or next choice |
| `Enter` | The next field, in a single-line field |
| `Ctrl+n` | Add a header |
| `Ctrl+Backspace` | Remove the header with focus |
| `Ctrl+Enter` | Send once (nothing changed: as saved) |
| `Ctrl+d` | The request as sent (3.30.0), below |
| `Esc` | Back, nothing sent |

**The request as sent** (`Ctrl+d`, titled `As sent: GET ping`) is what
`kludge http show` prints: `{{KEY}}` resolved, secrets masked; a flow's
with `--entry <name>`. `Ctrl+e` shows the secrets (`--reveal`) and hides
them again, `Ctrl+c` copies it with them (kept out of the clipboard
history). `Esc`, `Left` or `Ctrl+d` goes back to the form with what you
typed in it; `Ctrl+Enter` sends the form from there. The form's footer
starts `Ctrl+Enter send   Ctrl+d as sent   Esc back`.

The form says `Nothing here is saved to Kludge: it changes this one send
only.` Only what changed is sent: `kludge http send <path> -i --json
--edit -` with a JSON object on stdin, `{}` when nothing changed.

A value shown as `********` that you leave alone keeps Kludge's saved
one. If you change a field that still holds `********`, Pluck refuses it
under the field: `this field holds a secret; edit it in Kludge`. When
Kludge itself refuses the edit, its line (`kludge: http send --edit: …`)
shows under the form, which stays open. Otherwise the send's view opens
over the request, titled `kludge http send <request> (edited)`, or
`(as saved: nothing changed)`.

### Providers

**Providers** lists Kludge's "adapt" runprovider bodies, kept in Valkey
(it needs Kludge's Cloud addon). Type to filter the names. `Ctrl+Enter`
on a provider sends the runprovider request with `--provider <name>` at
once, into the same send view. The row says `saved entry` when the
provider has one.

3.31.0: "kludge has access to providers which i run through pluck. they
work sort of similarly as flows. the providers once saved are fetched
from sqlite. can it also get similar treatment where if i load a
provider and edit it. it can be saved if i choose to". `Enter` on a
provider opens [Edit and send](#edit-and-send) for the runprovider
request: its method, URL, headers and Auth as for any request (`http
show <runprovider> --json`), and its body the provider's (`kludge http
providers show <name> --json`). The title names the provider and where
the body came from: `Edit and send: provider-001 · body from the saved
entry`, or `the schema`. With a Kludge older than 7.3.0, `Enter` shows
the body formatted, with `provider X · body from the schema` dim above
it, as before.

| Key | Does |
| --- | --- |
| `Ctrl+Enter` | Send once: `kludge http send <runprovider> -i --json --provider <name> --edit -`, only what changed on stdin. Kludge fills the provider's body (and its entry's header) first, then applies the edit, so a changed body wins. Left alone, the edit is `{}`, which is `Ctrl+Enter` on the row. Sending never saves. |
| `Ctrl+s` | (Kludge 8.4.0) Save the body as the provider's entry: `kludge http providers save <name> - --json`, the body on stdin, never on the command line. Over a saved entry the first `Ctrl+s` asks under the form, `Ctrl+s again replaces the saved entry for provider-001 · Esc keeps it`, and only the second writes; `Esc` keeps the entry and the form. A body from the schema saves at once. |
| `Ctrl+d` | The body as Kludge fills it (`As filled: provider-001 · body from the schema`), the old `Enter` view; `Esc` goes back to the form with what you typed |
| `Esc` | Back, nothing sent or saved |

Only the body is saved. Changes to the method, URL, headers or Auth stay
for this send, and the line after a save says so: `saved the body;
header and URL changes are not saved`. Otherwise it says `saved the body
as the entry for provider-001 (96 bytes)` or `replaced the saved entry
for provider-001 (…)`. After a save the title reads `body from the saved
entry` and the Providers rows list again, with the saved marker. Kludge's
error (`http providers: provider x: not a provider`) shows under the
form, which stays open; an empty body is refused before Kludge (`an
empty body is not saved; type one first`). The form's footer starts
`Ctrl+Enter send   Ctrl+s save body   Ctrl+d as filled   Esc back`, and
the line at its bottom says nothing is saved unless you press `Ctrl+s`.
With a Kludge older than 8.4.0 the footer leaves `Ctrl+s` out, and
`Ctrl+s` says `saving a provider needs Kludge 8.4.0 (this is 8.3.1)`.

The runprovider request is the collection request whose URL's last
segment is `runprovider`. With one, it is used. With more, the first row,
**Pick the runprovider request**, lists them; the pick is kept per
profile (`http_runprovider`) and the row then reads `Runprovider request:
<path>`. With none, the row is Kludge's own line: `no runprovider request
open or in a collection - make one first (POST {{BASE}}/runprovider)`.
Without Valkey or the Cloud addon the level shows Kludge's stderr line,
for example `http providers: providers (needs the Cloud addon) (exit
1)`. A collection named `REAL AWS` still needs `Ctrl+Enter` twice.

### The Import curl form

HTTP › **Import curl** (see [HTTP](#http)), `Ctrl+i` on a curl command in the Clipboard, or
`pluck import-curl` opens the panel as a small form, the way
`Ctrl+Shift+n` opens it as the note editor. Top to bottom:

| Field | What it is |
| --- | --- |
| **Curl command** | The newest curl command you copied (or the item you pressed `Ctrl+i` on), or empty with `paste a curl command`. Edit it, or paste another one. |
| **Preview** | What Kludge will store, worked out by Kludge without writing anything (`kludge http import --curl - --dry-run --json`) a moment after you stop typing: method and URL, headers, query, the body's kind and start, the auth. Secret values show as dots. 3.28.0 (Kludge 8.3.1, which never imports a credential): a last line says what Kludge left out, `Left out: Authorization (your presets supply it)` when a credential (`Authorization`, `Proxy-Authorization`) is among them, else `Left out: Cookie, X-Tenant`; nothing left out, no line. 3.31.2 (Kludge 8.5.0): a curl that is not a flow but nearly matched a request starts with `Not a flow: nearest <request>: <why>` (`segment 3: runFlwo is not runFlow`, `host dev.test is not localhost:8002`); a saved URL starting with `{{VAR}}` matches a curl from any host. When Kludge cannot read the command, its message stands here instead. |
| **Collection** | Required, so nothing lands in a collection called `curl` by accident. Your collections are offered as you type; a name that is not there yet says `new collection`, and the import makes it. Case does not matter (`Shop` is your `shop`, as in Kludge). No `/` in it. The last collection you imported into is filled in. |
| **Folder** | Optional. That collection's folders are offered (`v1`, `v1/admin`); a new one is made. No empty part (`a//b`). |
| **Request name** | Kludge's name for it (from the preview) until you type your own. |

Keys (the footer spells out the ones for the field you are in):

| Key | Does |
| --- | --- |
| `Tab` · `Shift+Tab` | Next field · previous field (round the four) |
| `Up` `Down`, then `Tab` or `Enter` | Highlight one of the suggestions under Collection or Folder, then put it in the field and move on |
| `Enter` | A new line in the curl command; the next field anywhere else |
| `Ctrl+Enter` | Import |
| `Esc` | Drop a highlighted suggestion; otherwise cancel (back where you opened the form, or the panel closes) |

When the import goes through, the form closes and the panel opens at
HTTP › Collections › the collection › the folder with the new request
highlighted; the footer says `added <name> to <collection>`. When Kludge
refuses (a name already taken, say), the form stays and its message
sits under that field; for a taken name, `Ctrl+Enter again replaces it`
(`--replace`) until you change the name, collection or folder. The
command goes to Kludge on stdin, never on a command line or in the log,
and closing the panel drops it.

**A curl that matches a request** (3.26.0, Kludge 8.1.0): "uploading a
curl to this collection would just create entries for flowname and not
add anymore endpoints to collections". The preview names the collection
(`--collection <c> --dry-run`). When Kludge says the curl matches one of
its requests, the form becomes Curl command, Collection and **Flow
name**: the preview says what it matched, the vars it captured, the
headers the flow keeps and those it drops (Authorization, Cookie, Host,
Content-Length, and any the request has already; since 3.28.0 on its
`Left out:` line). The flow name starts
as Kludge's (the first value captured; empty, `required`, when it
captured none). `Ctrl+Enter` adds it (`--entry <name>`), and the footer
says `added flow 9012 to executeFlow`; the panel opens at that request.
A name the collection has already is said under the field, and
`Ctrl+Enter` again replaces it (`--replace`), or type another name. A
curl that matches no request imports as a request, as before.

Naming the collection and request, the preview and `--replace` need a
Kludge 6.4.0 or newer. With 6.3.1 or older the form has the
command and its method and URL only, says `needs a newer Kludge to name
the collection and request`, and `Ctrl+Enter` imports it into `curl`
under Kludge's own name, then shows it there.

## Issei

With Issei installed (Pluck looks for `issei` in your `PATH`,
`~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin` once when the
daemon starts; macOS only), the launcher has an **Issei** entry: your
projects, their env values, their launches and your stories, as menus
over Issei's command line. It needs Issei 1.4.0 or newer; with an older
one every level but Help and Open Issei says `needs a newer Issei (1.4.0
or later)`.

```
┌──────────────────────────────────────────────────────────────┐
│ Search Issei                                                   │
│ ▸ Projects                                                  2  │
│ ▸ Env                 each project's values per env         2  │
│ ▸ Run                 profiles and launches                    │
│ ▸ Stories                                                   1  │
│ ▸ Lint                Enter runs issei lint      6 errors · 9 … │
│   Doctor              issei doctor: model servers, ACP comma…  │
│   Help                issei --help                             │
│ ▸ Open Issei          in one of your Ply sessions              │
│ Enter open   Ctrl+r reload   Left back   Esc                   │
└──────────────────────────────────────────────────────────────┘
```

| Menu | What it does |
| --- | --- |
| **Projects** | `issei list`: each project with its app count and root (`1 app · ~/src/demo-shop`); `Ctrl+c` copies the root. Inside, each app as `id  kind · role · port` (the local port). `Enter` on an app shows its dir, `.env` target, sample, the port in each env, its run, test and debug commands and its required keys. With Issei 1.8.0 an app opens to two rows: **Details** (that) and **Env policy: replace (inherited)** (see **Env policy** below). |
| **Env** | Each project › **local**, **dev**, **qa**, **prod** › each app › its keys (`issei env show`), each row `KEY  value`. Exactly like a [Kludge profile's keys](#kludge): a secret shows as `••••••••` until `Ctrl+e`, which fetches the project's values with the secrets and hides them again on a second press, when you leave the project's levels or when the panel closes. `Ctrl+c` copies a key's real value (never the dots), kept out of Pluck's history. `Enter` edits a value in the search field (dots for a secret until `Ctrl+e`), filled with the real value; `Ctrl+s` turns secret on or off; `Enter` saves it (`issei env set`, the value on stdin, never on a command line); Issei's own line says what happened (`demo-shop/demo-api local API_TOKEN: set (secret)`). Secret on or off is passed only when you changed it, because Issei applies it to the key in every env of the app; a new key is otherwise marked secret by its name, as Issei does. `Ctrl+n` in an app's keys (or on an app in an env) adds a key: its name, `Enter`, then its value. `Ctrl+Backspace` pressed twice within 3 s deletes a key (`issei env unset`). |
| **Run** | (3.49.0) No list of launches: each row's tag says what its tab does (**Run in its tab**, below). One row per saved run profile (`(profile) · run · 3 apps`) and one per project (`2 apps`); the env each one launches in is its grey tag (`local`). Profiles that Issei 3.0 makes for each app on its own are left out (the app's project row already launches it). `Left` and `Right` change the env on the row, `local → dev → qa → prod` and round; Pluck remembers it per project and per profile (`run_envs` in config.json), and a profile starts on its own env. `Enter` runs it: `issei launch <project> --env <env> --mode run`, or for a profile `issei launch --profile <name>` (its own env and mode; `--env <env>` added when you changed the env). `Ctrl+t` tests it (`--mode test`). `Shift+Enter` debugs it in a Debug tab (**The Debug tab**, below). With Issei 1.8.0 the row's hint ends with the env policy its launch will use (`· env policy replace`). With Ply 2.7.0 `Enter` runs it in its own tab of the Ply session `issei` (**Run in its tab**, below; 3.49.0, no question first); without Ply it runs here in Pluck: a run view, `starting api:8000 web:3000`, each app's output as `web  \| <line>` (its stderr dim, `!`), `api  up`, `all up`, a failure as `fail api: …`, and at the end `torn down · 2 files restored`. A launch keeps going when you leave the view (`Esc`) or close the panel: it belongs to Pluck's daemon. Its row's tag adds how it is going (`local · running 3 m · 3 up`, `local · test: stopped`, `qa · local: failed` when the run is in another env than the one now on the row); `Enter` on a running one shows it, `Ctrl+o` shows the last one. `Ctrl+k` in the view stops it with one SIGTERM, never a kill: Issei stops every app and puts each `.env` back, and the view says `stopping…`, then `still stopping…` after 20 s (Pluck still sends nothing more; Issei's own grace kills what does not stop). On **prod** the first `Enter` (or `Ctrl+t`) says `Enter again runs on prod · Esc cancels`; the second within 3 s goes on, and `Esc` forgets it and stays on the row. A launch from Pluck always passes `--force` (3.49.0): a pre-flight warning (a `.env.local` next to the `.env`, say) is shown, never a stop. Only a pre-flight error stops it (a port in use, a program not found); with Issei 6.1.0 the app's own values are never one: a blank value or a secret with no value goes to the app as it is (blank is unset), and the app says what it misses. Of the apps' output the last 1 MiB is kept (the oldest lines go first); Issei's own lines are always kept. |
| **Run › Restore after a crash** | With Issei 1.6.0 or later, opening it lists what `issei restore --dry-run` finds open, one row per run: `run 2 · demo-web`, then when it started, its owner (`owner dead (pid 4569)`: the issei that ran it is gone; `owner alive`: a launch running now, in Issei's TUI, a terminal or Pluck; `owner unknown`: a run from before Issei 1.6.0), how many files and apps, and `restore` or `skip`. `Enter` on a run shows its `.env` files and their backups and its apps. The last row, **Restore 2 runs**, pressed twice within 3 s, restores exactly the runs listed as `restore` (`issei restore --run 1 --run 4` with Issei 1.6.1): it stops the apps they left and puts their `.env` files back. A running launch is always skipped. A run with `owner unknown` is restored too, and its hint says so: if it is in fact a launch running now, it is stopped. The view has a line per run, then Issei's summary (`restored 1 file(s), stopped 0 app(s), skipped 1 run(s) still running`) and each error on its own line; the log keeps the counts. With Issei 1.6.2, a restore that could not put a file back (its `.env.issei.bak` is gone, or its directory cannot be written) ends with its errors listed and a summary like `no file put back, stopped 0 app(s), 1 error`. Issei keeps that run open with just that file, and its row then starts with `1 file could not be put back: fix it by hand, then restore again` (`Enter` shows the error). Fix the file by hand, then restore again: that closes the run. With Issei 1.6.3 the list itself says so before any restore: a run whose `.env.issei.bak` is gone while its `.env` still holds what issei wrote starts with `1 file LOST (backup gone): fix it by hand, then restore again`, a run with files back already says `1 file (1 back already)`, and `Enter` shows each file's state (`backup`: its backup goes back over it; `delete`: there was no original, so issei's file is deleted; `resolved`: back already, nothing to do; `LOST`). The summaries count those files (`would restore 2 file(s), 1 back already, 1 LOST (backup gone), stop 0 app(s)`; after a restore `… 1 not put back …`), and a restore that put nothing back never says `restored`. A file in a directory Issei could not write is listed as `backup` again; its row keeps `1 file could not be put back` from the last restore. With Issei 1.7.0 Issei says itself why: the row starts with `last restore failed: Permission denied: fix it, then restore again` (also after Pluck's daemon restarts, or after a restore in Issei's TUI), `Enter` shows the whole message under the file, and a restore's summary counts each outcome on its own (`put back 1 file(s), deleted 1 (no original), 1 back already, 1 LOST (backup gone), 1 error, stopped 0 app(s)`): LOST is a lost backup, an error anything else, such as a directory it cannot write. If a run closed between the list and the restore, the list is simply read again. It is refused while one of Pluck's own launches runs. With Issei 1.4 or 1.5 it is one row: `issei restore` on a second `Enter`, which treats every launch that is not over as crashed (use it when none is running). |
| **Stories** | (3.33.0, Issei 3.1.0) Opening it lists your stories at once, then, when Jira answers, the issues assigned to you that are not done and not stored yet (`issei story find @me --json`, on a thread of its own; fetched again each time you enter Stories and when it lists again), in the order Issei gives them: `KEY  summary`, hint `Jira · In Progress · not added`; then Help. One you have already is listed once, as your story; the highlight stays on its row when they join. `Enter` on one adds it (`issei story add KEY`, footer `Enter add (issei story add)`); Stories lists again with the highlight on it, a story of yours now, so `Enter` shows it and `Ctrl+Enter` branches as below. With no Jira address or token, or the credentials refused (Issei's exit 3), one grey row at the end says `Jira: <Issei's line>`, and `Enter` on it opens Token › Settings (the Jira URL is there; Set Jira token is on the Token level); any other failure is one grey `Jira: <the error>` row; no open issues adds nothing; before Issei 3.1.0 nothing is asked. Typing filters your stories and the Jira rows together (the hint counts: `review` finds those In Review). (3.26.0) Type a Jira key in any case (`proj-2134`): **Add story PROJ-2134** comes first, and `Enter` runs `issei story add PROJ-2134` and lists your stories again; a key you have already is just its row. Type `@userid` (or `@me`): **Find @userid's open Jira issues**; `Enter` (never a key you type) lists them (`issei story find @userid --json`, Issei 3.1.0): `KEY  status  summary  assignee`, a grey `stored` on the ones you have. `Enter` adds one, or opens one you have, as below; **Include done** lists them with `--all`. When Issei has no Jira address or token (or Jira says 401 or 403), the level says to set them in Run › Projects › Token (Settings › Jira URL, then Set Jira token); an unknown user shows Issei's line; none says `no open issues for @userid`. Before Issei 3.1.0 the `@` row says it needs 3.1.0. `issei story list`: `KEY  summary`, its state and status in grey. `Enter` shows the story (`issei story show`): state, status, type, source, URL, its repos and their branches, the text, the notes. `Ctrl+Enter` (Issei 3.0.0) is **Branch in Kludge's Git tab**: Pluck reads the story's repos (`issei story show --json`), asks which one when there are several, then where to open it (the place picker), and runs `kludge --tab g` there; before Issei 3.0.0 it puts every repo on its feature branch (`issei story prep`) in a run view. `Ctrl+c` copies the story's URL. |
| **Lint** | Opening it runs `issei lint`: errors first (`error  demo-shop/demo-api/qa PORT: duplicate port (…)`), then warnings; its row says how many (`6 errors · 9 warnings`, `clean`); `no findings` when there are none. `Enter` shows a finding in full and where to edit it. `Ctrl+r` runs it again. |
| **Doctor** | `issei doctor`: the local model servers and their model counts, the ACP command, Kludge's store, the agent setting and the verdict. |
| **Token** | (Issei 2.2.0, Pluck 3.19.0.) The first row says where Issei's work token came from and when it expires (`token: cached, expires in 42m · auth.example.com`), or the line Issei said when it could not get one (`issei: no token endpoint set (Settings › token: url)`); `Enter` on it shows the details, `Ctrl+r` checks again. **Refresh** fetches a new one. **Test** runs `issei token test`: type a story KEY first to test with it (the row becomes **Test with KEY**), then `Enter`; the view shows a line per step (the token, the call and its status, what was found) and Issei's error when it failed. **Set Jira token** and **Set client secret** open the value field, typed hidden; the value goes to Issei on stdin only, never on a command line or into Pluck's log. **Clear…** lists the Jira token, the client secret and the cached token; `Enter` twice within 3 s clears one. **Settings** lists the work settings (Jira, the story API, the token endpoint) with their values, a secret one as `********`; `Enter` edits one in the value field (a secret one starts empty and goes on stdin), and what Issei refused (`issei: jira-auth: basic or bearer`) shows under the setting. Pluck never asks Issei for the token itself. With an Issei before 2.2.0 the level says `needs Issei 2.2.0`. |
| **Help** | `issei --help`; in each group, that group's (`issei env --help`, `issei launch --help`, …). |
| **Open Issei** | Where to open Issei's TUI, as in Open Kludge: with Ply 2.7.0 a new tab of the session you pick (from your home); with an older Ply, `Enter` types `issei` into that session's focused pane. |

**Run in its tab (3.49.0, Ply 2.7.0).** Your words: "maybe we just
follow what debug does". `Enter` on a Run row runs it in the one Ply
session `issei` (Ply makes it when it is missing), in a tab of its own
named `run - <name>` (`test - <name>` for `Ctrl+t`, `debug - <name>` for
`Shift+Enter`; a profile named like a project is `<name> (profile)`):

```
ply run issei --new --tab --cwd <root> --title "run - demo-shop" \
  --tab-title "run - demo-shop" --keep --json -- \
  issei launch demo-shop --env local --mode run --force
```

(`--tab-title` with Ply 3.23.0.) No question is asked: the env is the
one on the row (`Left` / `Right` change it; prod asks for a second
`Enter`). The pane stays when the run ends (`--keep`), its last lines on
screen.

**In the Ply window you were in** (3.54.0, Ply 3.29.0). Your words:
"the user expects a new tab in the Ply window they were working in".
Every tab Pluck opens (Run, Test, Sync, make's `Shift+Enter`, and the
Debug tab with Kludge's one tab or Kludge beside Issei) goes to the
session of the Ply window that had the keyboard last (`ply ls --json`'s
`focused_at`), as a new tab there, focused, and nothing else of yours
moves: `ply run work --new --tab …`. Pluck's own terminals (`pluck-…`)
and 3.48.0's `debug` session are never picked. With no Ply window open
it is the session `issei`, as before, and Ply opens a window for it.
When the tab closes (the run ends and you close it, `Ctrl+k`, Kludge
stops), Ply takes that window back to the tab you were on, not the one
beside it. Everything Pluck does with the tab later (going to it,
`Ctrl+k`, closing a pane, a second Debug that finds it running, the
Kludge pane kept for the next Debug) finds it by its pane, in whichever
session it is. With a Ply before 3.29.0 it stays the session `issei`,
and the footer says so once per launch: `run - demo-shop: starting in
Ply… (Ply 3.29.0 opens it in the Ply window you were in (this is
3.28.1); session issei until then)`. `Ctrl+o` on a Sync or make row
says `tab sync - <name> (the Ply window you were in, else session
issei)`. The commands below show `issei` as the session; with a window
open it is that window's.

`Enter` again:

- **Its tab runs it** (by Pluck or by hand): Pluck goes there
  (`ply focus-pane`) and starts nothing; the footer says `run -
  demo-shop: running already; went to its tab (Ply issei · tab 2) ·
  Ctrl+k stops it`.
- **Its run ended** (the kept pane): the new run opens in a new tab,
  full size, and the ended pane is closed once the new one is open, so
  dead panes never pile up (3.50.0; 3.49.0 split the new run into the
  old tab beside the ended pane until it closed). No run, sync or make
  ever splits a tab; a Debug splits only the debug tab it opens itself,
  to put Kludge beside Issei (3.52.0, **Where a Debug lands**).
- **No tab**: a new one, as above.

The row's tag says what its tab does (`local · run: running 3 m`,
`local · run: failed`); `Ctrl+k` on the row stops it (`ply close-pane`:
SIGHUP, so Issei stops the apps and puts each `.env` back), `Ctrl+g`
goes to it, `Ctrl+o` shows what Pluck knows of it. Debug on a target
whose Run tab runs it is refused by Issei (the same program twice), and
its pane says so.

**Sync dependencies (3.49.0, Issei 6.1.0).** Under Run, one row per
app Issei names a command for (`issei list --json`, each app's `sync`):
`mixed-mono/backend`, hint `uv sync · from backend/pyproject.toml`. An
app Issei finds no file for has no row; with an older Issei there is no
group. `Ctrl+o` shows the exact command, the folder it runs in and its
tab. `Enter` runs it in the session `issei`, tab `sync - <project>/<app>`,
its pane kept so you can read what it did:

```
ply run issei --new --tab --cwd <app folder> --title "sync - mixed-mono/backend" \
  --tab-title "sync - mixed-mono/backend" --keep --json -- uv sync
```

Issei runs and writes nothing for it. `Enter` while it runs goes to
it; `Ctrl+k` stops it. A project with a Makefile in its root has no
Sync rows (3.50.0): its make targets say how it installs.

**Make targets (3.50.0, Issei 7.1.0; 3.52.0 in the panel).** A project
with a `Makefile` (or `makefile`, `GNUmakefile`) in its root lists its
targets under it in **All projects**, after its apps: `make test`, its
hint the target's `## description` from the Makefile, else `from
Makefile`. Issei reads the file and runs nothing (`issei list --json`,
each project's `make`). `Ctrl+o` shows the command, the folder, whether
it is phony and its tab.

`Enter` runs `make <target>` here in Pluck's panel (3.52.0; 3.50.0 opened
a Ply tab for it): make itself, the target its one argument (no shell),
in the project's root, with the launch PATH and Pluck's own environment.
The panel opens its run view and stays: the first line says what runs
and where, then make's output as it comes (its stderr dim). No Ply is
needed. Its stdin is closed and it has no terminal, so a target that
asks for input reads end-of-file at once and goes on or fails; it never
waits. When make ends the view keeps the output and the end line
(`exit 0 · 4.1 s`, `exit 2 · 1.2 s`, `stopped · 3 s`) until you run the
target again; the footer says `make - demo-shop: test: done · exit 0 ·
4.1 s`, or for a failure the exit and make's own last line (`make: ***
[test] Error 2`), and the view of a failed one adds where it can have a
terminal. While it runs:

- `Enter` on its row shows its view again; nothing is started twice.
- `Ctrl+k` (on the row or in the view) stops it: one SIGTERM to make and
  every recipe it started (it leads a process group of its own), never
  a kill; the view says `stopping…`, then `still stopping…` after 20 s.
- `Esc` leaves the view; make goes on (it belongs to Pluck's daemon, and
  quitting the daemon stops it the same way).

Ended, `Ctrl+o` on the row shows the last run's view.

`Shift+Enter` runs it in a Ply tab instead (3.50.0's `Enter`), a real
terminal, for a target that asks for input: in the session `issei`, tab
`make - <project>: <target>`, its pane kept when make ends so you can
read the output:

```
ply run issei --new --tab --cwd <project root> --title "make - demo-shop: test" \
  --tab-title "make - demo-shop: test" --keep --json -- make test
```

There, as with Run: `Enter` (or `Shift+Enter`) while it runs goes to it,
`Shift+Enter` after it ended opens a new tab and closes the ended one,
`Ctrl+k` stops it, `Ctrl+g` goes to its tab, and the row's tag says
`running 2 m`, then `ended · its tab is held` while the output is there.
`Shift+Enter` on a target running in the panel shows its view instead.
Without Ply, `Shift+Enter` gives the command to type and `Enter` still
runs it in the panel. A target whose name is not a plain word (`-n`,
`a;b`, `$(X)`) has no row.

**Where should this run? (Branch, Open project runner).** The place
picker below is no longer used by Run (3.49.0); Branch in Kludge's Git
tab and Open project runner still open it:

```
┌──────────────────────────────────────────────────────────────┐
│ Issei › Run › demo-shop › Where should this run?               │
│   demo · tab 1 · ~/src/demo-shop/api · idle   in the project…  │
│   notes               a new tab · no window (Ply opens one) …  │
│   old                 on disk: Ply brings it back, then a ne…  │
│   New Ply session demo-shop in ~/src/demo-shop  or type a name │
│   Here in Pluck       the run view in the panel                │
│ Enter run it there   Left back   Esc                           │
└──────────────────────────────────────────────────────────────┘
```

In order: the Ply sessions with a pane inside the project's root (the
pane named by its tab, where it is, and `idle` when only its shell runs
there, else what runs there); your other live sessions, most recently
used first; the sessions on disk; a new session named after the project
(made unique: `demo-shop-2`), or, when you type, a session of the name
you typed; and **Here in Pluck**, the run view as before. The place you
picked last for the project (kept in `config.json` as `run_places`) is
highlighted, so `Enter` twice launches there again. A prod launch asks
for a second `Enter` on the place, within 3 s.

**With Ply 3.3.0** the picker first offers one row per pane of a live
Ply session inside the project: `new pane next to demo · tab N · <dir> ·
idle` (or the process that runs there), the sessions with a window open
first. `Enter` runs `ply run <session> --split right --at <pane>` (with
`--at-title` when Pluck named that pane), and the new pane lands beside
it, in whichever tab holds it. Then come each open window's `<session> ·
new pane here`, then `<session> · new tab`, then the rest as above. The
default highlight is the first such pane in an open window. A remembered
new pane is kept by session (`ply-at:<session>`), since pane ids change.
If Ply says the pane changed, Pluck lists again and tries once more. If
the pane is floating or gone, the run goes to a new tab of that session
and the footer says so (`(pane 7 is floating, so a new tab)`); any other
refusal is shown as Ply said it. Ply 3.3.0 does not mark floating panes
in `ls --json`, so one may be offered and then refused. Below Ply 3.3.0
the picker is as above.

A launch in Ply without a pane choice always gets a **new tab** in the project's root, titled
`demo-shop · local · run`, never typed into a pane that is there: `ply
run <session> --tab --cwd <root> --title … --keep -- issei launch
demo-shop --env local --mode run`, with the launch PATH below. Ply
focuses the tab and raises its window (or opens one). Issei's output is
its own, in the terminal, as on the command line. When it ends, the tab
stays with `[… exited 0 — press any key to close]` so you can read it.

**Running in Ply** (before 3.49.0; now the Run row itself says this,
and there is no list of past runs). Each launch Pluck started in Ply was a row at the
top of **Run**: `demo-shop · local · run`, `in Ply demo · tab 2 · pane
7`, and `running 3 m 5 s`, then `ended · ran 12 m` once its tab is gone
(Pluck reads `ply ls` every 2 s while the panel shows Issei) or `ended ·
its tab is held` while Ply keeps it for you to read. The launch's own
row says `in Ply · running …`. `Enter` shows where it is. `Ctrl+k`
stops it: Pluck asks Ply to close that pane (`ply close-pane`), Ply
sends it SIGHUP, and Issei stops the apps and puts each `.env` back, as
on `Ctrl+c`; on an ended one whose tab is held, `Ctrl+k` closes the
tab. Pluck only ever closes a pane it started, and only once `ply ls`
shows that pane with the title Pluck gave it. With Ply 2.8.0 or later,
Pluck also tells Ply which session and title the pane must have
(`ply close-pane 7 --session demo --title "demo-shop · local · run"`),
so Ply itself closes nothing if the pane has changed hands in between;
the footer then says `that tab is no longer Pluck's launch; nothing
closed`. A launch in Ply belongs to
Ply, not to Pluck: quitting Pluck leaves it running, and the restore at
daemon start leaves it alone (its issei, in the pane, is alive).

With an older Ply, or without one, a launch runs in the panel as
before, and its view starts with `Ply 2.7.0 or later runs this in a Ply
tab`.

**Env policy (Issei 1.8.0).** What a launch does with an app's own
`.env`: `replace` (Issei's values only; Issei's default), `issei-wins`
(the project's file kept line for line, Issei's keys written over it)
or `project-wins` (the project's non-blank keys kept, Issei fills in the
rest). Whichever it is, Issei backs the file up and puts it back when
the launch ends. Under **Projects › project › app**, **Env policy:
project-wins (set)** (or `replace (inherited)`, when the app follows
Issei's *env policy* setting) opens the four choices, the app's own
tagged `current`; `Enter` on one sets it (`issei app set <project>
<app> --env-policy <policy>`), and **inherit** goes back to the setting.
For one launch only, `Ctrl+p` on its row steps through `replace`,
`issei-wins`, `project-wins` and back to each app's own; the hint says
`env policy issei-wins (one-off)`, and the next launch passes
`--env-policy issei-wins` (here or in Ply), then it is forgotten. The
run view's `.env` line says what was done: `demo-api  .env written (the
original kept aside), project-wins, 3 keys kept`. With an older Issei
there are no policy rows and `Ctrl+p` says `env policies need Issei
1.8.0 or later`.

**The run view's size.** A run view (an Issei launch here, a story's
prep, Restore after a crash; a Kludge send, run or answer) keeps the
panel at the height it had when it opened, at least five rows and at
most your **Rows** setting, in a smaller monospace font than other
details (11 pt). It follows the output as it comes; scrolling up
(`Up`, `PageUp`, `Home`, the wheel) stops following, and `End` (or
scrolling back to the bottom) follows again. The `running · 12 s` line
stays above the output.

**A launch's PATH.** Pluck's daemon runs under launchd, whose PATH is
`/usr/bin:/bin:/usr/sbin:/sbin`, where `npm`, `uv` or `cargo` are not;
a launch with it fails pre-flight (`` `npm` not found ``). So a launch
gets the directories that exist of `~/.local/bin`, `~/.cargo/bin`,
nvm's default node (`~/.nvm/alias/default`, else the newest installed),
`~/.bun/bin`, `~/.deno/bin`, `~/go/bin`, `/opt/homebrew/bin`,
`/opt/homebrew/sbin` and `/usr/local/bin`, then the daemon's own. To use
another, set `issei_path` in `config.json` (`"issei_path":
"/Users/me/.local/bin:/opt/homebrew/bin:/usr/bin:/bin"`); Pluck never
asks your login shell, which would run your shell's startup files.
Issei 1.6.0 has its own setting for this, **launch PATH** on its
Settings tab (`launch_path`): when it is set, Issei starts every app
with it and pre-flight looks programs up on it, whoever started the
launch, so `issei_path` then does nothing.

**When Pluck stops.** Quitting Pluck (Settings → Daemon → Quit, `pluck
daemon stop`) or launchd stopping it (logging out, `pluck daemon
restart`, an upgrade) first sends each running launch its SIGTERM and
waits up to 4 s for it to tear down. With Issei 1.6.0 a launch also
tears down by itself when Pluck goes away (its parent exited, or nothing
reads its output), and its view says why (`stopping: the process that
started it exited`). If a launch's issei is killed anyway, its apps can
be left running with their `.env` replaced: with Issei 1.6.1, the next
time Pluck's daemon starts it restores the runs whose issei is gone,
by id, in the background (never one with no owner recorded, never while
a launch of Pluck's runs), and the log says what it did in counts
(`issei: at start: 1 run(s) whose issei was gone: restored 1 file(s),
stopped 0 app(s)`). With Issei 1.6.0 it does so only when every open
run it would touch has a dead owner. Anything else waits for **Run ›
Restore after a crash**. When a file could not be put back (Issei
1.6.2), the log counts the errors (`…; 1 error(s); Run › Restore after
a crash shows them`) but never their text, and that run's row in
Restore after a crash says what to fix. With Issei 1.6.3 every run
whose issei is gone is restored, whatever its files' states: one whose
files are all back already is simply closed, and a lost file is
counted (`…, 1 not put back, …; lost 1; Run › Restore after a crash
shows them`), never treated as a failure. With Issei 1.7.0 the line
counts each outcome (`…, 1 LOST (backup gone), 1 error, stopped 0
app(s); Run › Restore after a crash shows them`).

Every call runs `issei` directly (no shell) in the background with a
time limit (none for a launch); the log notes the verb, exit code and
time (`issei: env show exit 0 in 13 ms`, `issei: launch demo-shop
stopped (SIGTERM), exit 0 in 898 ms · 1 up · 1 file restored`), never a
value or what it printed. Only a launch, a story's prep, Restore after a
crash, Open Issei and a key's save or delete change anything.

**A hotkey for it.** Settings → Hotkeys → **Show Issei**
(`issei_hotkey`) opens the panel straight into Issei. It is off (empty)
by default; for example `Ctrl+Shift+i`.

### The Debug tab

(3.25.0; needs Issei 3.0.0, Kludge 8.0.0 and Ply 3.5.0, each read once)
`Shift+Enter` on a project or a profile in **Run** debugs it in a new
tab of the Ply window you were in (3.54.0, Ply 3.29.0; **In the Ply
window you were in**, above), else of the Ply session `issei` (3.49.0;
`debug` before; made when missing), with
Kludge, attached to each app's debugger, on the left of Issei, 65%, in
that tab (3.52.0; 3.50.0 to 3.51.0 gave Kludge a tab of its own). With an
older one the footer names what needs updating (`Debug needs Kludge
8.0.0 (this is 7.7.0)`) and nothing runs.

**Where a Debug lands with Kludge 8.19.1** (unreleased). With Kludge
8.19.1 or later and Issei 5.0.0 or later, a Debug on the Kludge route
opens one tab, `debug - <name>`, with Kludge alone in it. Kludge starts
the apps itself through Issei, attaches to them, and shows their output.
Pluck makes one call and reads no events:

```text
ply run issei --new --tab --cwd <root> --title "debug - <name>"
    --tab-title "debug - <name>" --json --
    kludge debug --project <slug> [--env e] [--apps a,b] [--debug-apps a,b] [--env-policy p]
```

A profile uses `--profile <name>` instead. Every option the launch would
get is passed to Kludge, and the Issei Pluck uses is first on the pane's
PATH. A `UV_PROJECT_ENVIRONMENT` Pluck sets goes in front (`env
UV_PROJECT_ENVIRONMENT=… kludge debug …`); Kludge passes it on to
Issei. No split, no `--keep`: the tab closes when Kludge exits.

- **A launch left running is stopped first.** If Kludge still runs the
  apps of that project or profile with no tab (you detached with
  `<leader> d l` and then closed the tab), Pluck runs `kludge debug
  --project <slug> [--env e] --stop` before it opens the new tab, so
  the two launches do not clash over ports. The footer says `debug -
  <name>: stopped the launch of it Kludge still ran (…)`. When nothing
  runs (the usual case) it says nothing; this costs about 2 s while
  Kludge makes sure.

- **Debug again** while it runs goes to that tab and starts nothing.
- **The row** says `in Kludge 3 m` while Kludge's pane runs, then
  `ended`.
- **`Ctrl+k`** stops the apps through Kludge: `kludge debug --project
  <slug> [--env e] --stop` (or `--profile <name>`), with the env the
  launch got (none for a profile at its saved env, which stops every env
  of it). Kludge gives Issei one SIGTERM and waits until every app is
  down and each `.env` is put back. It works from the moment the tab
  opens, before any debugger attaches. The footer says what happened:
  - `debug - <name>: debug project shop (env local): stopped - every app
    down, .env files restored; Kludge's tab closed`. Kludge's tab
    normally goes by itself. If it is still open 10 s later, Pluck
    closes it and says `…; Kludge's tab was still open, so Pluck closed
    it`.
  - `debug - <name>: Kludge has nothing running for it (its apps are not
    running); Kludge's tab closed`. In the launch's first 5 s Pluck asks
    again once, 3 s later, before saying this: Kludge starts Issei a
    moment after its tab opens.
  - `debug - <name>: not stopped: <Kludge's line>`: Kludge is still
    stopping after 30 s, Issei ended without saying every app was down
    (run `issei restore` for any `.env` it left), or the Kludge server
    is another version (`kludge server restart`). The tab is left
    open.

  A second `Ctrl+k` while it stops says `stopping…` and sends nothing
  more.
- **Closing the tab stops the apps too** (Kludge 8.19.1): only `<leader>
  d l` in Kludge detaches and leaves them running.
- **Layouts left by the two-pane Debug** of that name are closed once
  the tab is open: an ended Issei pane and the Kludge pane beside it, or
  a Kludge pane in a tab of its own.
- **The two-pane flow below** runs instead, and the footer says why,
  when:
  - Kludge or Issei is older (`Kludge 8.19.1 debugs in one tab (this is
    8.19.0); Kludge goes beside Issei`). 8.19.0 has `kludge debug
    --project` but no `--stop`, and closing its tab left the apps
    running;
  - the launch has an option `kludge debug` has no flag for;
  - `kludge debug` exits as soon as it starts (Issei missing from its
    PATH or too old, a usage error). In this case the footer also gives
    the command to run in a terminal to see why.
- **A profile named like a project** has its own tab (`debug - shop
  (profile)`) and, in Kludge 8.19.1, its own set (`profile-shop`).

**Python and Rust together** (3.56.0, unreleased; needs Kludge 8.21.0
and Issei 7.4.0). Some Python apps load a Rust extension built with
pyo3 / maturin. Issei finds it (in the app's venv, or because the app
folder is the crate) or you turn it on with `issei app set <project>
<app> --native-debug on`. A Debug from Pluck then debugs both sides:
debugpy for the Python and lldb-dap attached to the same Python
process for the Rust. Kludge does the attaching in its one tab; Pluck
only says what will happen:

- **The Run row** ends with `· debug python + rust` (for example `1 app
  · env policy replace · debug python + rust`) when one of its debugged
  apps is such an app.
- **The chooser** tags that app `debug python + rust` instead of
  `debug`. Set it to `run` with `Space` and the row loses the words.
- **One dim line under the row** (and at the end of the chooser) says
  what the Rust side still needs, in Kludge's words. Pluck asks `kludge
  debug --native-check --json` once per Pluck run, on a thread, 10 s at
  most. That call only reads; it installs nothing and attaches to
  nothing. Examples:
  - `rust debugging: lldb-dap will be installed on first debug (brew
    install lldb)`. The debug still works, and the first one installs
    lldb-dap.
  - ``rust debugging is off: run `sudo DevToolsSecurity -enable` once
    (macOS asks before a debugger may attach)``.

  When the Rust side is ready there is no line. When the check fails or
  Kludge is missing there is no line either, and nothing else changes.
  A line that is not "ready" is asked again when you open Projects (at
  most every 30 s), so after you install lldb-dap or enable developer
  mode it goes away by itself.
- **`Shift+Enter`'s footer** repeats the line after `starting in Ply…`.
- **An older Kludge or Issei** leaves the row as it was. The footer on
  `Shift+Enter` names the version needed: `debug - shop: starting in
  Ply… · Kludge 8.21.0 debugs the Rust side too (this is 8.20.1)`, or
  `… · the Rust side needs Issei 7.4.0 (this is 7.3.0)`. The Python
  side is debugged as before.
- **With `debug_editor` set to `editor`** (VS Code or another editor),
  the row and the chooser stay as they were. Issei's launch.json holds
  a compound configuration for such an app, and the attach details name
  it: `Python and Rust together: run "issei: api python + rust (local)"
  in VS Code`. When that editor is VS Code (or Cursor, VSCodium,
  Windsurf), the dim line is about CodeLLDB instead of lldb-dap: ``rust
  debugging in VS Code: install the CodeLLDB extension
  (vadimcn.vscode-lldb), then start `issei: <app> python + rust` in Run
  and Debug``, and none once the extension is installed. Another editor
  gets no line.
- **The two-pane route** (Kludge in a pane beside the app) attaches the
  Rust side as well with Kludge 8.21.0.
- **An app's detail** (Projects › the project › the app) has a `rust`
  line: `rust        crate shop_core (symbols yes, by venv)`.

**Where a Debug lands** (3.48.0). With Kludge or any terminal editor,
everything is in the one Ply session `issei` (3.49.0, beside the Run
tabs): one tab per thing you debug, named `debug - <project>` or
`debug - <profile>` (`debug - <name> (profile)` when a project has that
name), with Issei's output on the right and Kludge or the editor on
the left, 65% (3.52.0, two panes of one tab: "they should be panes").
Pluck splits only the tab it has just opened for the Debug, never one
you work in: Kludge goes `--at` the Issei pane that `ply run` answered,
and Ply checks its name (`--at-title`). The tab is laid out by hand
(`--tiling manual`), so the split stays as made whatever your `[layout]
tiling` says. If Ply refuses the split (the Issei pane floated or
changed meanwhile, or is gone), Kludge or the editor opens in a
tab of its own, `kludge - <name>` or `editor - <name>`, as in 3.50.0,
and the footer says so and why (`kludge: shop: attached, in a tab of its
own, not beside Issei (pane 7 is floating; split a tiled pane)`). Debug
again keeps the editor's pane and puts the new Issei beside it in the
same tab (**One Kludge per project**, below); the session is made the
first time. With VS Code or another windowed
editor, there is only Issei's tab, and the editor opens in its own
window. With no Ply window open (or a Ply before 3.29.0) the tab goes
to the session `issei`: if it is not there, the first `ply run --new`
makes it and Ply opens a window for it; if it is there with no window
open, Ply opens one. With a window open, the tab and the Kludge pane
beside it are in that window's session, and a Kludge pane kept for the
next Debug is reused in whichever session it is.

- **Which apps.** A profile, or a project with several apps, first shows
  a chooser: each app with `debug`, `run`, or `run (no debugger)` (its
  `debug_kind` is not debugpy or node). `Space` flips debug and run;
  `Enter` starts. The first time every app with a debugger is debugged;
  your choice is kept per project or profile (`debug_apps` in
  config.json). A project with one app starts at once.
- **The launch.** `ply run issei --new --tab --title
  "debug - <name>" -- issei launch <project | --profile name> [--env e]
  --mode debug` (every app debugged) or `--debug-apps api,web` (some),
  with `--events <file>`: Issei shows its usual text in the pane and
  writes its events to a 0600 file of Pluck's, removed when the launch
  ends (or at Pluck's next start). On prod, `Shift+Enter` asks twice.
- **Kludge beside Issei** (the two-pane flow: before Kludge 8.19.1, or
  when the one tab cannot be used, see above). Once every debugged app's
  debugger listens (or
  failed), `ply run issei --split left --size 65% --at <Issei pane>
  --at-title "debug - <name>" --title "kludge: <name>" -- kludge debug
  --set <name> --app <app>=<dir>:<port>:<adapter>…` (refused: `ply run
  issei --new --tab --title "kludge: <name>" --tab-title "kludge -
  <name>" -- …`, as above). The debug tab itself is `ply run issei --new
  --tab --tiling manual …`. An app
  whose debugger failed is named in the footer with Issei's reason, and
  Kludge opens with the others. An lldb app is said ("no debugger Kludge
  can attach") and runs.
- **While it waits** (3.47.0). The footer, the Run row's tag
  and the log say for which apps: `waiting for acme-worker (2 of 3
  ready)`. After two minutes with nothing new from Issei (output from an
  app still waited for counts), Pluck stops waiting: `stopped waiting:
  acme-worker never reported in 120 s`, and Kludge opens with the apps
  that are ready, or, none ready, `Kludge not opened: no debugger is
  listening (...)`.
- **When it cannot go on** (3.47.0). The footer, the row (`failed`, the
  reason as its hint) and the log say why: `the launch failed: <Issei's
  reason>`. With Issei 4.2.0 the app's last output lines come with it,
  masked by Issei: `Enter` on the row shows them. When several apps
  fail, each is named: `2 apps failed: acme-api: <reason>; api-vscode:
  <reason>` (long reasons cut), and `Enter` on the row shows each app's
  whole reason and its lines, app by app. A launch that ends, or
  whose tab goes, without saying anything reads `the launch ended without
  saying why; run it in a terminal: cd <root> && issei launch ...`.
- **Already running.** A `debug - <name>` tab (in any session but
  Pluck's own and `debug`, 3.54.0; `issei` before) is
  gone to (`ply focus-pane`; to its Kludge or editor pane when there is
  one, where the debugging is), never started twice (the ports would
  clash). Its Run row's tag says so (`Ctrl+g`, `Ctrl+k`, `Ctrl+o`).
  Debug of a target its `run - <name>` tab runs is refused by Issei
  (the same program, the same port), and its pane says why.
  A pane of that name with only a shell in it (Ply keeps the session's
  last pane when Issei ends) is not running: the new launch opens a new
  tab and that pane is closed once the launch is open, so there is one
  tab of its name (3.50.0; 3.48.0 to 3.49.0 split the new launch into
  its tab beside it). The shell Ply brings back under the old name of a
  saved session is closed the same way.
- **The tab's name** (3.48.0, Ply 3.23.0). The tab itself is named like
  its Issei pane (`ply run … --tab-title "debug - <name>"`), so the tab
  bar shows `debug - shop`, not `Tab 2`. A project and a profile are
  different tabs even when their names are the same: `debug - shop` and
  `debug - shop (profile)` (3.49.0; and different Kludge sets: `shop`,
  `shop--profile-`). An older Ply shows `Tab N`; everything else is the
  same.
- **The reason stays on screen** (3.48.0). Issei's pane is opened with
  Ply's `--keep`: when Issei ends (a refusal, an app that died at
  start) its pane stays with Issei's last lines, the reason last, under
  `[issei exited 1 — press any key to close]`. The next Debug of that
  project closes the kept pane and puts the new Issei beside the
  project's Kludge pane (3.52.0), or, with no Kludge to keep, opens a new
  tab; a Kludge pane that cannot be told the new run (an older Kludge)
  goes with the kept one.
- **Your project's own envs** (3.48.0, Issei 6.0.0). Left and Right on a
  Run row cycle the project's own environments in Issei's order (`local
  → dit → xq1 → prod` for a gitops project), and Run and Debug launch
  with that name (`issei launch <project> --env xq1`). A profile cycles
  the envs its projects share. An older Issei, which does not list them,
  keeps `local → dev → qa → prod`.
- **Kludge opens where you debug** (3.48.0, Kludge 8.15.0). When Issei
  says which file a debugged app starts in, Kludge is given it
  (`--entry <app>=<file>`) and opens it. When an app fails after Kludge
  opened, Kludge is told which app and why (`kludge debug --set <name>
  --ended <app> --reason -`, the reason on its stdin), and at the end of
  the launch every other app it attached to is told the launch ended
  (naming what failed), so its tabs stop waiting. An older Kludge gets
  the same arguments as before.
- **One Kludge per project** (3.48.0, Kludge 8.15.0; the two-pane flow.
  With Kludge 8.19.1's one tab, Kludge's own session holds the project:
  Debug again goes to it, and the next Debug after it ends opens a new
  tab. Before opening it, Pluck stops any launch of it Kludge still
  runs with `--stop`, such as one left by `<leader> d l`). Stop a debug
  launch (or let it end) and Debug the project again: the Kludge pane
  you had stays, in its tab, with its open files and breakpoints. The
  old Issei pane, if kept, is closed first; the new Issei pane opens
  right of Kludge, 35%, in the same tab (3.52.0: `ply run issei --split
  right --size 35% --at <Kludge pane> --at-title "kludge: <name>" …`; so
  the tab is Kludge left, Issei right, as a first Debug leaves it;
  3.50.0 opened Issei in a new tab), Kludge's pane is brought forward,
  and Kludge attaches to the new run (`kludge debug --set <name>
  --relaunch ...`). If Ply will not split Kludge's pane, Issei opens in
  a new tab, the old Kludge pane is closed and a new one opens beside
  Issei. A Kludge or editor pane in a tab of its own (left by Pluck
  3.50.0 or 3.51.0, or a refused split) is not reused: it is closed once
  the new tab is open, and a new one opens beside Issei, so every Debug
  ends in the same layout. Stopping a Debug (`Ctrl+k`) closes its Issei
  pane; Kludge stays for the next one. If Kludge no longer holds the
  project, that pane is replaced by a new one. With no Kludge pane open, a Kludge
  session left holding the project is ended before a new pane opens
  (`--close`). With an older Kludge, its old pane is closed and a new
  one opens. If Kludge's running server is from another version, the
  footer shows Kludge's line, such as `run: kludge server restart`, and
  no Kludge pane opens. If Kludge exits as soon as it opens, its pane
  closes, so the footer says so and gives the command that shows why
  (`cd <root> && kludge debug --set <name>`).
- **One program, debugged once** (3.48.0). Issei 6.0.0 keeps a
  launch.json configuration that debugs an app's own program as that
  app's debug setup. When a list still holds both (a store not yet
  folded), Debug of the project debugs the program once: the second app
  is left out of the launch (`--apps`) and the footer says which (`api-
  debug runs the same program as api; debugging it once, api-debug left
  out`). Two apps are the same program when they start the same file, or
  sit in one folder and run the same command or module or use the same
  port. A profile that holds both is not started: `take one out of the
  profile in Issei`.
- **Kludge or your editor** (3.47.0). A debugger takes one client: if
  Kludge attaches first, VS Code's attach fails ("already being
  debugged"). So before each launch Pluck asks Issei which editor is
  yours (`issei settings get editor-command --json`, Issei's Settings ›
  editor command) and takes one of two routes:
  - **Kludge** (as above): when no editor is set, when Issei cannot say
    (an older Issei, the call failing), or when the editor is Kludge
    (`kludge` or `kl`, at any path).
  - **Your editor**: any other editor (`code`, `cursor`, `nvim`, ...).
    The same launch, tab and messages, but no Kludge. Once the apps are
    ready Pluck asks Issei for the VS Code attach configurations (`issei
    debug attach-config <project> --json`, Issei 4.2.0; once per
    project) and says where to attach: the footer reads `debug: acme: 2
    debuggers listening; attach from VS Code (details: Enter on its row
    under Running in Ply)`, the row's tag `running, attach from your
    editor`, and `Enter` on the row lists each app (`api: debugpy on
    127.0.0.1:5678`) with either your own launch.json configuration that
    already matches (`run "Attach api" in VS Code`) or the configuration
    to paste into `.vscode/launch.json` `"configurations"`; there
    `Ctrl+c` copies just the configurations to paste. With Issei's
    *open editor on debug* on and a GUI editor, Pluck also opens the
    editor at each debugged project's root, once per project (Issei's
    *editor args*, with `--wait` left out), in its own window; the debug
    tab holds Issei alone. A terminal editor (Issei's *editor is a
    terminal app*, else anything but `code`, `cursor`, `windsurf`,
    `codium` and `zed`) goes where Kludge would (3.48.0; 3.52.0 left of
    Issei, 65%; 3.50.0 a tab of its own, `editor - <name>`, now only
    when Ply refuses the split), at the project's root (`ply run issei
    --split left --size 65% --at <Issei pane> --at-title "debug - <name>"
    --title "editor: <name>" -- nvim <root>`), whatever *open editor on
    debug* says; the footer reads `nvim opened left of Issei; attach
    from it: debuggers listening on api 127.0.0.1:5678 (...)`. It attaches to nothing itself: attach
    from it with Issei's configuration (`Enter` on the row). Debug again
    keeps that pane, as Kludge's is kept.
    With an Issei before 4.2.0 the ports come from its events, without
    configurations to paste. Apps that never became ready are named
    (`1 debugger listening, not ready: web`), and none ready reads
    `nothing to attach to: no debugger is listening (...)`.

  `debug_editor` in config.json makes the choice: `kludge` (the default:
  always Kludge, Issei is not asked), `auto` (Issei's editor decides, as
  above: set this when VS Code is your editor) or `editor` (never
  Kludge). The default is Kludge because Issei's own editor setting
  starts out as `code`.
- **Inside Kludge** (Kludge 8.0.0): one workspace per app, attached;
  `<leader> w 1..9` switches workspace; `<leader> d d` turns a debugger
  off or on; a stop switches to that workspace, and `<leader> d g` goes
  to a second stop; it reattaches by itself after an app restarts.

## Artifactory

The launcher's last entry (macOS) is **Artifactory**: what was deleted
into Artifactory's trash can under your alias, and putting one version
back. Set two things first, in Settings → Artifactory: the **URL**
(`artifactory_url`, the base, such as
`https://artifactory.example.com/artifactory`) and the **Alias**
(`artifactory_alias`, the package-name prefix, such as `xxx-xxxxxxx-`;
a comma-separated list for more than one). Until both are set the top
row says `Set the URL and alias in Settings`, and `Enter` on it opens
Settings.

```
┌──────────────────────────────────────────────────────────────┐
│ Search Artifactory                                             │
│ ▸ xxx-xxxxxxx-auth-client  1 deleted version · newest dele… 1  │
│ ▸ xxx-xxxxxxx-billing      4 deleted versions · newest del… 4  │
│   Update credentials       user •••••••• · Enter: the user…    │
│   Test connection          ping, the login, the trash can, AQL │
│   Refresh                  read the trash can again · listed…  │
│   Help                     what this does, the config keys     │
│ Enter open   Ctrl+r reload   Left back   Esc                   │
└──────────────────────────────────────────────────────────────┘
```

**Your login.** The first time, the top row is `Set credentials`.
`Enter` on it (or on **Update credentials** later) asks for your user ID
in the search field, then, after `Enter`, your password, shown as dots
(`Ctrl+e` shows what you type). An API key or an identity token works
as the password: Artifactory takes either with your user ID. When you
update them, an empty field keeps what is saved, so you can change only
the password. They are saved encrypted in `~/.pluck/artifactory.json`
(owner-only, the same encryption as your history), never written to the
log and never put on a command line: Pluck runs `/usr/bin/curl` with
its settings on its standard input, so `ps` never shows them. The user
ID is shown masked (`••••••••`, or the dots and its last four
characters when it is long); the password is never shown.

| Level | What it shows |
| --- | --- |
| **Artifactory** | One row per package under the alias, newest deletion first: its name (as Python normalises it, `xxx-xxxxxxx-billing`), how many versions of it are in the trash can and when the newest was deleted. Typing filters the packages. Then **Update credentials**, **Test connection**, **Refresh** and **Help**. A failed listing says why on a grey row (`Enter` shows all of it), never an empty list: `401: the user ID or password was refused (Update credentials)`, `403: this login may not do that`, `Could not resolve host: …`. |
| **› a package** | Its deleted versions, newest deletion first. Each row: the version, its files (`tar.gz · whl`, `tar.gz · 3 whl`, or `whl only (no tar.gz)` when one is missing), when and by whom it was deleted (UTC) and the repo it was deleted from. The same version deleted from two repos is two rows. |
| **› a version** | `Enter`: each file's name, its original path (`pypi-local/xxx-xxxxxxx-billing/2.4.1/…whl`), its size and when it was deleted, and how the last restore of it went. |

**Restoring a version.** `Ctrl+Enter` on a version's row (or in its
detail) says `Ctrl+Enter again within 3 s to restore xxx-xxxxxxx-billing
2.4.1 (tar.gz · whl) to pypi-local`; pressing it again within 3 s
restores that version only, all of its files (its `.tar.gz` and its
`.whl`), each back to the repo and path it was deleted from. A press on
another version, or after 3 s, starts over. The row says `restoring…`,
then the footer says how it went, file by file:

- `xxx-xxxxxxx-billing 2.4.1: restored tar.gz · whl to pypi-local`;
- `… 1 of 2 restored · <file>: pypi-local/… already exists: left as it
  is`: a file is never restored over one that is there (Pluck looks
  first; a 409 says the same);
- `… already gone from the trash can`: someone restored or emptied it
  meanwhile (404);
- `… not allowed (400: …): restoring needs Manage permission on
  pypi-local`: Artifactory lets an admin, or a user with Manage
  permission on the repo, restore.

The row keeps `restored`, `1 of 2 restored` or `not restored`, and the
trash can is read again after every restore.

**How Pluck lists the trash can.** It asks AQL for the files in
`auto-trashcan` whose name starts with the alias, with their `trash.*`
properties (when and by whom it was deleted, and from where). Many
corporate instances refuse AQL to non-admin users: then Pluck lists the
trash can's files (`api/storage/auto-trashcan?list&deep=1`) and asks
each matching file's properties, which is slower on a big trash can.
The Refresh row says which it used (`listed 12 s ago via AQL`, or `via
the file list (AQL refused: 403)`). Names are matched as Python
normalises them: `-`, `_` and `.` count as the same and case is
ignored, so `xxx_xxxxxxx_billing-2.4.1-py3-none-any.whl` and
`xxx-xxxxxxx-billing-2.4.1.tar.gz` are one version of one package, and
versions are compared as PEP 440 says (`1.0-1` is `1.0.post1`). Only
`.tar.gz` and `.whl` files are listed; the Refresh row counts any other
file under the alias it left out (a `.asc` signature, say).

**Test connection** asks, one line each: the server (`api/system/ping`,
no login), your login (`api/system/version`: `ok (200): Artifactory
7.104.5`, or `401`), the trash can (`readable`, or `404: no
auto-trashcan here: is the trash can turned on?`) and AQL (`allowed`,
or `refused (403): Pluck lists the trash can's files instead`).

Each call is logged as its verb, its HTTP status and its time, and a
listing as its counts (`artifactory: POST api/search/aql → 200 in 85 ms`,
`artifactory: restore of xxx-xxxxxxx-billing 2.4.1: 2 of 2 files
restored`), never your user ID or password. A listing is kept for a
minute across opens; `Ctrl+r` or Refresh reads it again.

**A hotkey for it.** Settings → Hotkeys → **Show Artifactory**
(`artifactory_hotkey`) opens the panel straight into Artifactory. It is
off (empty) by default; for example `Ctrl+Shift+a`.

## `pluck menu`

dmenu for the panel: pipe lines in, pick one, get it back on stdout.

```bash
host=$(grep '^Host ' ~/.ssh/config | cut -d' ' -f2 | pluck menu --prompt 'Pick a host') \
  && ssh "$host"
git branch --format='%(refname:short)' | pluck menu | xargs git switch
```

- The panel opens straight into the lines (no root, no `Left back`), with
  `--prompt TEXT` (or `-p`) as the search field's hint (default
  `Search`). Typing filters (case-insensitive substring).
- `Enter` prints the highlighted line plus a newline and exits **0**;
  `Esc` or `Ctrl+Shift+v` print nothing and exit **1** (clicking elsewhere
  leaves the menu open, 3.22.1; `Ctrl+Shift+h` tucks it away, still
  waiting); any
  error (no daemon, empty or non-UTF-8 input, too much input) exits
  **2**. Focus goes back to the terminal that ran it.
- Lines are split on newlines; the final newline is dropped, empty
  lines in between are kept. The lines are never stored, pasted or
  written to the log.
- A second `pluck menu` while one is open replaces it (the first exits
  1). `pluck menu` with a terminal on stdin opens the launcher's root
  instead.

## On Linux

Pluck 3.38.0 runs on Linux under X11 (built and tested with dwm). What
differs from macOS:

- **Global shortcuts are on Super.** An X11 grab takes a chord from every
  other program, and the others are taken: Alt is dwm's, Ctrl+Shift+c
  and v are the terminals' copy and paste, and Ply's Linux keymap uses
  Super with most letters (mirrored onto Ctrl+Shift). The defaults:

  | Chord | Does |
  | --- | --- |
  | `Super+v` | the clipboard (the panel) |
  | `Super+Space` | the main menu |
  | `Super+y` | Passwords |
  | `Super+a` | Browser |
  | `Super+c` | copy (Ctrl+c to the window; Ctrl+Shift+c in a terminal) |
  | `Super+Shift+n` | a new note |
  | `Super+Shift+k` | Processes |
  | `Super+Shift+1…9` | paste slot N |

  Change them in Settings › Hotkeys or `config.json`, as on macOS. A
  chord another program already holds is not taken; `pluck.log` names it
  ("FAILED to register global shortcut Alt+p: another program already
  holds this chord").

  **A hotkey does nothing?** Check that the daemon is up: `pluck status`
  (its `why:` line says why it is not), `systemctl --user status pluck`,
  and `pluck.log` in the data folder. "no display yet … waiting for the
  session's DISPLAY" means it started before X and is waiting: it comes
  up by itself within 5 s of the session importing `DISPLAY` (see **The
  daemon** below).
- **Pasting into a terminal.** After you pick a clip the panel hides,
  the window you were in gets the focus back, and Pluck types Ctrl+Shift+v
  when that window is a terminal (by its `WM_CLASS`: Ply, st, alacritty,
  kitty), Ctrl+v anywhere else.
- **The panel** opens centred on the monitor the pointer is on. It is
  an X11 dialog (class `pluck`, title "Pluck panel"), which dwm floats by
  itself; to be sure, add to dwm's `config.h` rules
  `{ "pluck", NULL, "Pluck panel", 0, 1, -1 },`. As on macOS it stays
  open when another window takes the focus: Esc or the hotkey closes it.
- **Apps** (main menu › System › Apps): every desktop entry in
  `~/.local/share/applications` and `/usr/share/applications` (the XDG
  data dirs), by name; type to filter, Enter starts one. Terminal (Ply:
  your `ply-main` when it is there, else `ply`) and Browser (Ermine) come
  first. An entry marked to run in a terminal opens in Ply.
- **The store key** is in the Secret Service (gnome-keyring, unlocked by
  PAM at login): `dev.dhishumb.pluck` / `db-key`, as the Keychain item is
  on macOS. With no Secret Service the store stays closed, nothing is
  written, and the panel and `pluck doctor` say "no Secret Service (start
  gnome-keyring); the store stays closed". Secrets (`Ctrl+s`) keep their
  values there too.
- **The daemon** is the systemd user unit `pluck.service`: `pluck daemon
  install|start|stop|restart|status`, Settings › Launch at login, or
  `systemctl --user status pluck`. It restarts 5 s after it fails. It
  needs `DISPLAY` in the user manager: display managers such as ly put
  it there; with `startx`, add `systemctl --user import-environment
  DISPLAY XAUTHORITY` to `~/.xinitrc`. Started at login before X is up,
  it logs "no display yet" once and waits, looking every few seconds (5 s
  at most) for the session's `DISPLAY`, then starts on it by itself,
  however long you stay at the console; `pluck status` says "not
  running" with that line as its `why:` meanwhile. A `pluck daemon` run
  by hand with no display says so and exits (status 75). Its log is
  `pluck.log` in the data folder (and `systemd.log`, the unit's own
  stderr).
- **Not on Linux:** Tatami (its windows source is macOS's), the
  Accessibility grant (XTest needs none), and Wayland (the hotkeys and the
  paste are X11's).

## Keybinds

**Tuck the panel away: `Ctrl+Shift+h`**, in every view (the launcher,
Repos, a run, the note editor, a form, the help): everything is kept,
and `Ctrl+Shift+h` again, from any app, brings it back as it was. The
footer's right corner says `Ctrl+Shift+h tuck away` (3.50.0; the
header's, when the view's keys fill the footer). There is no plain
`Ctrl+h`: in the note editor that is find and replace.

### Finding a key (3.51.0)

Three places, from the quickest to the widest. They all read one table
(`src/keys.rs`), so they agree, and a test checks that every key a view's
footer names is in it.

- **The footer** is one line in every view and never wraps: the view's
  most-used keys first, as many as fit, then `Ctrl+/ keys`. When the
  others do not fit it ends `... Ctrl+/ keys`, and `Ctrl+/` shows them
  all. A narrow panel shows fewer, never a cut one.
- **The help, `Ctrl+/`**, opens on **Here: <the view you are in>** (the
  Clipboard's keys over the Clipboard, the note editor's over a note).
  The topics are listed with how many keys each has: a column on the
  left, or one line (`‹ Here: Clipboard  8 ›   1/24`) when the panel is
  narrow. `Left` / `Right` (or `Tab` / `Shift+Tab`) go to the previous
  or next topic and wrap around; `Up` / `Down`, `PageUp` / `PageDown`,
  `Home` / `End` move in its keys. Type to search every topic at once
  (each word must match: `copy json`); each hit names its topic. `Esc`
  clears what you typed, then closes the help; `Ctrl+/` closes it too,
  and the view under it is as you left it. In the note editor `Ctrl+/`
  stays the editing keys sheet (its keys are in the help's **Note
  editor** topic). Settings › Help shows the same list.
- **Keys, every product** (System › **Keys**; jump key `y`; a hotkey of
  your own in Settings › Hotkeys › **Show Keys**, off until you set one).
  Type what you want to do (`split`, `fold`, `tuck`) and get the keys of
  every installed klugutils product that do it, one row each:
  `ply · Panes · Ctrl+b %` with what it does beside it. `Enter` copies the
  keys. With nothing typed it is a drill-down: the products, then a
  product's topics, then a topic's keys. Pluck's own keys are read
  in-process; each other product (Ply, Kludge, Issei, Tatami, Ermine
  through `ermine`, Yoink) is found where Pluck finds them (`$PATH`,
  `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`) and asked
  `<product> --version` first: only a version with the shared list
  (ply 3.25.0, kludge 8.16.0, issei 7.2.0, tatami 3.1.0, ermine 3.15.0,
  yoink 2.4.0 or later) is then asked `<product> keys --json`. An older
  one is never given `keys` (it could take it for something else, such
  as a page to open) and says `ermine: no key list (update it — needs
  3.15.0)`. The answer is kept until that binary changes (or, for a
  launcher script such as `~/.local/bin/ermine`, the program it runs): a
  new build is asked again the next time Keys opens; `Ctrl+r` asks them
  all again. Each call has 2 seconds and never holds the others back. One
  that is not installed says `<product>: no key list (not installed)`;
  one new enough whose `keys` fails or hangs says `<product>: no key list
  (update it)`.
- **`pluck keys [--json|--tsv] [words]`** prints the panel's keys in a
  terminal: the help's picture, or the shared JSON (`{"schema":1,
  "product":"pluck","keys":[{"keys","what","topic","section"}]}`, what
  Keys reads from every product), or tab-separated. Words narrow it, as
  typing does in the help; nothing matching exits 1.


### Global (work anywhere on the system)

| Key             | Action                                                                  |
| --------------- | ----------------------------------------------------------------------- |
| `Ctrl+Shift+c`   | Copy in the current app (sends Cmd+c / Ctrl+c for you), so the whole flow stays on Control |
| `Ctrl+Shift+v`   | Toggle the panel, on the Clipboard (rebindable in Settings); open behind another app, bring it back; tucked away, bring it back as it was |
| `Ctrl+Shift+h`   | Only while something is tucked away (3.25.3): bring it back as it was; the rest of the time other apps keep it |
| `Ctrl+Shift+Space` | Open the launcher's root: Clipboard, Notes, Processes, Tatami, Containers (rebindable) |
| `Ctrl+Shift+p`   | Open the panel straight into Processes (rebindable)                    |
| `Ctrl+Shift+n`   | Open the note editor on a new note (rebindable)                        |
| (off)            | Open the panel straight into Tatami's windows: set **Show Tatami windows**, e.g. `Alt+o` |
| (off)            | Open the panel straight into Containers: set **Show containers**, e.g. `Ctrl+Shift+d` |
| (off)            | Open Keys, every product's keys: set **Show Keys** (3.51.0)              |
| `Ctrl+Shift+1..9`| Copy slot N to the clipboard, no UI (bound item, else positional)      |

### Every key, by topic

The help's topics, in its order, as `Ctrl+/` shows them with the default
hotkeys (this table is generated from the help and checked by a test).
`Ctrl` is `Cmd` too on macOS for the panel's chords.

<!-- keys:begin (generated from src/keys.rs; PLUCK_WRITE_DOCS=1 cargo test keys_doc) -->
#### Type

| Keys | What |
| --- | --- |
| (search field) | at the main menu: search every source; in a source: narrow its list |
| `Space` `Shift+Space` | on an empty main-menu search: jump keys, one letter per entry |
| `/` | in Repos, then words: search the code (Enter searches now, Esc leaves) |
| (this help) | type to filter every topic (each hit names its topic); Esc clears, then closes |
| (Keys) | System › Keys, then a word: every installed product's keys that hold it |

#### Shared

| Keys | What |
| --- | --- |
| `Ctrl+/` `Ctrl+Shift+/` | this help (type to filter) |
| `Ctrl+Shift+h` | in every view: tuck the panel away, everything kept (a run keeps going); again, from any app: back |
| `Up/Down` | move the highlight (a reading view: scroll) |
| `Enter` | open, paste or run the highlighted row |
| `Right` | open the highlighted source or group |
| `Left` | back up a level (with nothing typed) |
| `Esc` | back; at the top, close the panel |
| `Tab` `Shift+Tab` | next / previous section |
| `Ctrl+,` | Settings (its own window) |
| `Ctrl+Shift+m` | a reading view: more room, or compact again |

#### Main menu

| Keys | What |
| --- | --- |
| `a-z` | jump mode: open the entry of that letter |
| `Esc` | jump mode: leave it |

#### Clipboard

| Keys | What |
| --- | --- |
| `Enter` | paste the item (copy, with paste on select off) |
| `Ctrl+p` | pin or unpin |
| `Ctrl+s` | save a text item as a Secret (name it, then Enter) |
| `Ctrl+n` | name the item (a secret: rename) |
| `Ctrl+1-9` | bind the item to slot 1-9 (pinned first) |
| `Ctrl+o` | view a secret (masked) or a text item read-only, JSON formatted |
| `Ctrl+i` | a curl command: the Import curl form, on it |
| `Ctrl+Backspace/Delete` | delete the item |

#### Notes

| Keys | What |
| --- | --- |
| `Enter` | open the note |
| `Ctrl+Enter` | paste the note's text |
| `Ctrl+n` | a new note |
| `Ctrl+o` | view it read-only, JSON formatted |
| `Ctrl+Backspace/Delete` | delete the note |

#### Note editor

| Keys | What |
| --- | --- |
| `Enter/Tab` | the label: on to the body |
| `Ctrl+l` | back to the label |
| `Ctrl+Enter` `Ctrl+Shift+n` | save and close |
| `Esc` | save and back (the keys sheet, the find bar close first) |
| `Ctrl+/` | the editing keys sheet (in the editor, in place of this help) |
| `Ctrl+f` | find |
| `Ctrl+h` | replace |
| `Enter` `Shift+Enter` | the find bar: next / previous match |
| `Enter` `Alt+Enter` | the replace bar: replace this one / replace all |
| `Tab` `Shift+Tab` | the find bar: find ↔ replace |
| `Ctrl+g` `Ctrl+Shift+g` | next / previous match |
| `Ctrl+d` | duplicate the line (or the lines selected) |
| `Ctrl+Shift+k` | delete the line |
| `Alt+Up/Down` | move the line up / down |
| `Ctrl+Shift+l/x` | a - bullet / a - [ ] box (again: ticks it) |
| `Ctrl+Shift+f` | format JSON (the selection, or the whole note) |
| `Ctrl+Shift+m/w` | monospace (this note) / wrap long lines |
| `Ctrl+Shift+e` | open in Kludge, or in $VISUAL / $EDITOR |

#### Passwords (Yoink)

| Keys | What |
| --- | --- |
| `Ctrl+u` | a login: copy the username |
| `Ctrl+o` | a login: open the site, then copy the password |
| `Ctrl+e` | a field of an open login: show or hide it |

#### Browser (Ermine)

| Keys | What |
| --- | --- |
| `Shift+Enter` | open in a pane, not a tab |
| `Ctrl+Enter` | open private |
| `Ctrl+g` | a pull request: its code, in Repos |
| `Ctrl+c` | text results: copy the answer (or the block highlighted) |

#### Repos

| Keys | What |
| --- | --- |
| `Space` | nothing typed: mark a file or folder |
| `Ctrl+s` | save what is marked (or the row) |
| `Ctrl+c` | copy the file's contents |
| `Ctrl+p` | copy the raw link |
| `Shift+Enter` | the row's page, in a pane of the browser |
| `Backspace` | nothing typed, in a repository: up a level |
| `Ctrl+Backspace/Delete` | the list: forget a repository |
| `Left/Right` | the save form: its choices |
| `Ctrl+Enter` | the save form: overwrite |

#### Folders (git)

| Keys | What |
| --- | --- |
| `Enter` | a repository: its view; a folder outside git: go to its tab |
| `Ctrl+g` | go to the folder's tab in Ply |
| `Ctrl+Shift+e` | open the folder in Kludge (a new tab of its session) |
| `Ctrl+c` | copy the folder's path (a file's, on a file) |
| `Ctrl+r` | read the tabs (the list) or the repository again |
| `Ctrl+Enter` | a repository: commit what is staged (the message, then Enter); a stash: pop it |
| `Ctrl+a` | a repository: stage everything |
| `Ctrl+u` | a repository: unstage everything (the files stay as they are) |
| `Ctrl+o` | a repository: the last run's output |
| `Ctrl+n` | Branches: a new branch from HEAD, switched to |
| `Ctrl+Backspace/Delete` | a stash: drop it (press twice) |
| `Ctrl+k` | a run (push, pull, commit…): stop it |
| `Esc` | typing a message or a name: cancel |

#### Code, data and HTTP (Kludge)

| Keys | What |
| --- | --- |
| `Ctrl+Enter` | send or run at once, in the panel (a collection or folder: run it) |
| `Ctrl+o` | the row's last run |
| `Ctrl+c/t` | copy (a request: as curl) / copy its token |
| `Ctrl+p` | a code hit: copy repo/path:line |
| `Ctrl+Shift+Enter` | a request: Edit and send |
| `Shift+Enter` | a flow: Edit and send, filled from it |
| `Ctrl+Shift+e` | a request: open it in Kludge |

#### Projects (Issei)

| Keys | What |
| --- | --- |
| `Ctrl+Enter` | launch (--force after pre-flight warnings); a story: its branch |
| `Ctrl+o` | the row's last run |
| `Ctrl+c` | copy (a project's root, a story's URL, a value) |
| `Ctrl+g/k` | Running in Ply: go to its pane / stop it |
| `Ctrl+t` | a Run row: test it |
| `Ctrl+p` | a Run row: a one-off env policy for the next launch |
| `Shift+Enter` | a Run row: debug it (python + rust for an app with a Rust extension) |
| `Shift+Enter` | a make row: run it in a Ply tab (a terminal, for input) instead of the panel |
| `Left/Right` | a Run row, nothing typed: its env |
| `Space` | the debug chooser: debug or run the app |

#### Containers

| Keys | What |
| --- | --- |
| `Enter` | a shell in the container (stopped: start it; the machine: ssh) |
| `Ctrl+l` | follow its logs |
| `Ctrl+s` | stop it |
| `Ctrl+a` | show stopped containers too, or running only |

#### Artifacts (Artifactory)

| Keys | What |
| --- | --- |
| `Ctrl+Enter` | a deleted version: restore it (press twice) |

#### Windows (Tatami)

| Keys | What |
| --- | --- |
| `Enter` | show the workspace, or focus the window |
| `Ctrl+m` | a window: move it to a workspace picked by name (a new name makes one) |
| `Ctrl+n` | a new workspace, named here (on the monitor Tatami calls current) |
| `Ctrl+r` | a workspace: rename it |
| `Ctrl+Backspace/Delete` | a window: close it; a workspace: delete it (press twice; only an empty one) |

#### Processes

| Keys | What |
| --- | --- |
| `Enter` | SIGTERM the process |
| `Ctrl+Backspace/Delete` | SIGKILL the process |

#### Apps

| Keys | What |
| --- | --- |
| `Enter` | start the app |

#### Keys (every product)

| Keys | What |
| --- | --- |
| `Enter` | copy the keys (a product or a topic: open it) |
| `Right` | a product or a topic: open it |
| `Ctrl+r` | ask every product again (a new build is asked on its own) |

#### pluck menu

| Keys | What |
| --- | --- |
| `Enter` | pick the line (`pluck menu` prints it) |

#### A source's levels

| Keys | What |
| --- | --- |
| `Ctrl+r` | load the level again |
| `Ctrl+e` | a level of keys (Kludge profiles, Issei env): reveal or hide the values |
| `Ctrl+n` | a level of keys: a new key (name, Enter, then its value) |
| `Ctrl+Backspace/Delete` | a key: delete it (press twice) |
| `Ctrl+s/e` | typing a key's value: secret on / off, show / hide it |

#### Reading a detail

| Keys | What |
| --- | --- |
| `Up/Down/PageUp/PageDown/Home/End` | scroll (End in a run: follow its output) |
| `Left/Esc` | back |
| `Ctrl+c` | copy the text (the real values) |
| `Ctrl+e` | reveal or hide its secrets |
| `Ctrl+j` | copy a JSON body pretty-printed |
| `Ctrl+k` | stop a running run |
| `Ctrl+Enter` | what Ctrl+Enter does on its row (run, launch, restore) |

#### JSON and code

| Keys | What |
| --- | --- |
| `Left/Right` | fold or go up / unfold or go in |
| `Enter` | fold or unfold |
| `Ctrl+-` `Ctrl+=` `Ctrl++` `Ctrl+0` | fold all (-) / unfold all (=, + or 0) |
| `Ctrl+1-4` | fold to depth 1-4 |
| `Ctrl+f` | find |
| `Ctrl+g` `Ctrl+Shift+g` | next / previous match |
| `Ctrl+y/p` | copy the value (code: the lines) / its path |
| `Ctrl+Shift+e` | open it in Kludge (code: at the line) |
| `Shift+Up/Down/PageUp/PageDown/Home/End` | code: select lines |
| `Alt+Down/Up` | code: the next / previous hit |

#### Import curl form

| Keys | What |
| --- | --- |
| `Tab` `Shift+Tab` | next / previous field |
| `Up/Down` | a suggestion (Tab picks it) |
| `Ctrl+Enter` | import |
| `Esc` | cancel |

#### Edit and send

| Keys | What |
| --- | --- |
| `Ctrl+Enter` | send once (nothing saved) |
| `Ctrl+d` | the request as sent (again, Esc or Left: the form) |
| `Ctrl+s` | a provider's form: save the body as its entry |
| `Ctrl+n` | add a header |
| `Ctrl+Backspace/Delete` | remove the header |
| `Left/Right` | the Auth row: its choice |
| `Esc` | back |

#### This help

| Keys | What |
| --- | --- |
| `Left` `Right` `Tab` `Shift+Tab` | the previous / next topic (wraps; the filter goes) |
| `Up/Down/PageUp/PageDown/Home/End` | move in the topic's keys |
| `Esc` | clear the filter; with none, close |
| `Ctrl+/` | close |

#### Anywhere (Settings › Hotkeys)

| Keys | What |
| --- | --- |
| `Ctrl+Shift+v` | the panel, on Clipboard (toggle) |
| `Ctrl+Shift+Space` | the main menu (again: jump keys) |
| `Ctrl+Shift+n` | a new note |
| `Ctrl+Shift+p` | Processes |
| `Ctrl+Shift+a` | Browser |
| `Ctrl+Shift+y` | Passwords |
| `Ctrl+Shift+c` | copy in the app you are in |
| `Ctrl+Shift+1-9` | paste slot 1-9, no panel |
<!-- keys:end -->

### Naming (after `Ctrl+n`)

| Key       | Action                                                   |
| --------- | -------------------------------------------------------- |
| Type text | The new name (shown before the preview, searchable)      |
| `Enter`   | Save. An empty name removes the name from a clip         |
| `Esc`     | Cancel                                                   |

### Slot hotkeys

`Ctrl+Shift+1`–`Ctrl+Shift+9` select a slot without opening the panel
(paste it; with "Paste on select" off, copy it). By default
slot 1 is the first pinned item (in the order the Pinned tab shows them,
newest copy first), then recent clips, then secrets. To make
a slot always mean one specific item, highlight it in the Pinned or
Secrets tab and press `Ctrl+N`: the row gets a `Ctrl+Shift+N` badge and that key is
taken away from whatever had it. Press `Ctrl+N` again on the same item to
unbind. On an unpinned item (Text or Media tab) `Ctrl+N` pins it first.

### Save-Secret mode (after `Ctrl+s`)

| Key       | Action                                |
| --------- | ------------------------------------- |
| Type text | The label for the new secret          |
| `Enter`   | Commit — move into keychain & persist |
| `Esc`     | Cancel — back to search mode          |

### No tray icon

Pluck has no menu-bar or tray icon and no Dock icon. Open the panel with
`Ctrl+Shift+v`, `pluck show` or a bare `pluck` in a terminal. Open
Settings from Spotlight (Pluck), with `pluck settings`, or with
`Ctrl+,` in the panel. Stop the daemon with Settings → Daemon → Quit
daemon or `pluck daemon stop`.

## Command line

The `pluck` binary is also a client for the running Pluck. It talks
to it over `~/.pluck/pluck.sock` (owner-only); it never reads the
store files itself. If the daemon is not running every command says
`daemon not running; start it with pluck daemon` and exits 1
(`pluck daemon start` starts it in the background).

| Command | What it does |
| --- | --- |
| `pluck copy` | Store stdin as text and put it on the clipboard (like `pbcopy`). |
| `pluck copy --image` | Store stdin (PNG bytes) as an image. |
| `pluck copy FILE...` | Store the files (as absolute paths) — pasting into Finder copies them. |
| `pluck copy --image FILE.png` | Store the image in `FILE.png`. |
| `echo hi \| pluck` | No subcommand with something piped in: same as `pluck copy`. |
| `pluck paste [-n N]` | Print item N (0 = newest): text as-is, an image as PNG bytes, files one path per line. |
| `pluck paste --image > out.png` | The newest image (with `-n N`: fail unless item N is an image). |
| `pluck paste -n N --clipboard` | Put item N on the clipboard instead of printing it (it moves to the top). |
| `pluck ls [-n N]` | One line per item: `index  kind  age  preview`, newest first. |
| `pluck rm N` | Remove item N (and its image file). |
| `pluck pin N` | Pin or unpin item N. |
| `pluck clear` | Remove every unpinned item. Pinned items and secrets stay. |
| `pluck show` | Open the panel (on the Clipboard; if a menu or the launcher is up, switch to the Clipboard). |
| `pluck note` | Open the panel as the note editor on a new note (what `Ctrl+Shift+n` does). See [Notes](#notes). |
| `pluck import-curl` | Open the panel on the Import curl form, with the newest curl command you copied in it. See [The Import curl form](#the-import-curl-form). |
| `… \| pluck menu [--prompt TEXT]` | Show stdin's lines in the panel; print the picked one (exit 0), nothing on `Esc` (exit 1); errors exit 2. See [`pluck menu`](#pluck-menu). |
| `pluck menu` | In a terminal (nothing piped in): open the launcher's root. |
| `pluck keys [--json\|--tsv] [WORDS]` | The panel's keys, as `Ctrl+/` shows them; words narrow them (nothing matching: exit 1). `--json` is the shared list every klugutils product prints (`{"schema":1,…}`), `--tsv` tab-separated. Needs no daemon (3.51.0). See [Finding a key](#finding-a-key-3510). |
| `pluck status` | `running`, pid, uptime, item / pinned / secret counts, hotkeys, on macOS `accessibility granted` or `accessibility NOT granted (System Settings → Privacy & Security → Accessibility)` (3.38.1; a daemon from before it says nothing there), version, then `agent: installed, loaded, pid …` (the LaunchAgent) and `restarts since <time>: N` (daemon starts in the current `pluck.log`, which keeps the last hour). Without a daemon it prints `not running` and the agent lines, and exits 1. |
| `pluck settings` | Open the Settings window (what opening Pluck.app does). |
| `pluck daemon` | Run the daemon in this terminal (what the LaunchAgent runs). |
| `pluck daemon install` | Write `~/Library/LaunchAgents/com.dhishumb.pluck.plist` and load it: the daemon starts now, at every login, and within 5 s of any exit. Same as Settings → Launch at login. |
| `pluck daemon uninstall` | Unload the agent (stopping the daemon it runs) and remove the plist. |
| `pluck daemon start` | Start the daemon: through the agent when it is installed, otherwise in the background without supervision. |
| `pluck daemon stop` | Unload the agent (so launchd does not restart it), then ask a daemon that still answers to quit. The agent loads again at the next login. |
| `pluck daemon restart` | `launchctl kickstart -k` the agent; without one, quit and start again. |
| `pluck daemon status` | The agent's state (installed, loaded, pid, runs, last exit), its plist path, and whether a daemon answers. |

Item numbers are positions in the list `pluck ls` prints, which holds
pinned and unpinned items newest first. Secrets are never reachable from
the command line. Kinds: `¶` text, `▣` image, `▤` files. A wrong option
prints the usage and exits 2; any other failure exits 1.

`pluck` with no arguments picks what to do: launched by Finder,
Spotlight or the Dock it opens Settings; with something piped in it
copies it; in a terminal it opens the panel, or, when no daemon is
running yet, runs the daemon (so a bare `pluck` works on a fresh
machine). A `pluck copy` is recorded even while capture is paused (you
asked for it explicitly), and is not recorded a second time when it
lands on the clipboard. The command line is macOS-only for now.

## Sections explained

### Recent (FIFO history)

Every clipboard copy is captured here, newest at top. When a copy
carries several kinds, copied files (`▤`, kept as their paths) win over
text (`¶`), which wins over an image (`▣`, kept as PNG): copying a file
in Finder records the file, not its icon or name, and copying cells in
Excel, a slide in Keynote or a selection in a browser records the text,
not the picture those apps put next to it. An image is recorded only
when the copy has no text. Image rows show a small thumbnail; file rows show the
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

Items are persisted to `~/.pluck/items.json`, image bytes to
`~/.pluck/blobs/<id>.png` (all encrypted with XChaCha20-Poly1305).
With **Persist history across restarts** off, only pinned items are
written to `items.json`.

### Pinned

Highlight any item and press `Ctrl+p` (or run `pluck pin N`) to pin
it: it gets a dot on its Text or Media tab and appears on the Pinned tab. Pinned
items are flagged in `items.json` and never get evicted by FIFO.
`Ctrl+p` on a pinned row un-pins it; it stays at its place in the
newest-first order.

### Secrets

Highlight a clip and press `Ctrl+s` to convert it into a Secret. The search
field becomes a name field (`Name this secret, then Enter`); type a label and
press `Enter`. The secret then shows up on the Secrets tab. The value is removed from the encrypted JSON files and stored in
the **macOS Keychain** under service `Pluck`, keyed by the entry id.
Only metadata (id + label + timestamp) lives in `secrets.json`.

Pasting a Secret (press `Enter` or use the slot hotkey) fetches the value
from the keychain on demand and synthesizes `Cmd+v` into the previously
focused app.

`Ctrl+o` on a Secret shows it: the value as `••••••••` and its last four
characters until `Ctrl+e`; `Ctrl+c` copies it without it entering the
history; leaving the view drops the value again.

`Ctrl+Backspace` (or `Cmd+` + forward delete) on a highlighted Secret removes
both the keychain entry and the metadata.

## Settings

Settings is its own window, **Pluck Settings**: open Pluck from
Spotlight or Finder, run `pluck settings`, or press `Ctrl+,` in the
panel. While it is open Pluck has a Dock icon (the daemon itself never
does), and a tiling window manager tiles the window like any other.
Only one opens at a time; opening it again brings the open one forward.

Every change is saved to `~/.pluck/config.json` at once and the
running daemon re-reads it (a `Reload` request on its socket; the log
says `config reloaded (<fields>)`). Theme, panel size, capture settings
and hotkeys all apply without a restart. With no daemon running the
window still edits `config.json`; the daemon reads it when it starts.

### General

- **Launch at login** — installs `~/Library/LaunchAgents/com.dhishumb.pluck.plist`
  (label `com.dhishumb.pluck`) and loads it with `launchctl`, like `pluck daemon
  install`: the daemon starts now, at every login, and launchd restarts
  it within 5 s if it ever exits. Turning it off removes the plist; a
  daemon launchd is running keeps running until you quit it or log out.
  macOS only; on macOS Sequoia+ you'll see a background-item notice the
  first time.
- **Paste on select** — on by default. Selecting an item also sends the
  paste keystroke to the app you came from. Needs Accessibility on macOS;
  without it Pluck copies only and the footer says so. Off: the item
  goes to the clipboard and you press `Cmd+v` yourself.
- **Trim surrounding line breaks** — on by default. Newlines at the very
  start or end of a copied item are dropped (a whole-line selection in a
  terminal otherwise pastes with an extra Enter). Lines inside the item
  are kept. Applied when capturing and again when you select an item, so
  clips recorded before this setting existed are cleaned too.

### Capture

- **History size** — 1 to 1000 unpinned items. Lowering it evicts the
  oldest unpinned items at once.
- **Text cap (KB)** — 1 KB to 64 MB, default 1024 KB. Larger text copies
  are not recorded (the clipboard itself is untouched). Together with
  History size this bounds how much memory Pluck can hold. Lowering it
  also drops oversized items from the persisted history on the next
  start.
- **Image cap (MB)** — 1 to 256, default 20. Images whose PNG is larger
  are not recorded.
- **Skip password-manager copies** — on by default. Pluck reads the
  pasteboard's UTI list and drops any payload tagged
  `org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`,
  `org.nspasteboard.AutoGeneratedType`,
  `com.agilebits.onepassword.concealed`, or `com.apple.is-sensitive`.
- **Pause capture** — when on, the clipboard watcher discards everything.
  Existing history is preserved. A dim `paused` shows next to the tabs.
- **Keep history across restarts** — on by default. Turning it off
  rewrites `items.json` with the pinned items only and keeps future
  captures in memory.

### Hotkeys

- **Show panel** — the global hotkey, default `Ctrl+Shift+v`. Format is
  `global-hotkey`'s accelerator syntax: modifiers joined by `+`, ending
  with the key — e.g. `CmdOrCtrl+Shift+v`, `Ctrl+Space`, `Super+P`.
  `CmdOrCtrl` resolves to Cmd on macOS and Ctrl elsewhere.
- **Show launcher** — default `Ctrl+Shift+Space`: the panel's root,
  listing the sources (see [The launcher](#the-launcher)). Same syntax.
- **Show processes** — default `Ctrl+Shift+p`: straight into
  [Processes](#processes).
- **New note** — default `Ctrl+Shift+n`: the [note editor](#notes) on
  a new note.
- **Tuck away** — `Ctrl+Shift+h`, listed read-only (3.50.0): in any
  view of the panel it tucks the panel away, everything kept; again,
  from any app, it brings it back as it was. It is fixed, not set here.
- **Show Windows** — off (empty) by default: straight into
  [Tatami](#tatami)'s window list (System › Windows; `tatami_hotkey`). Set it to `Alt+o` once Tatami's own
  overview no longer uses that key; clear the field to turn it off.
- **Show containers** — off (empty) by default: straight into
  [Containers](#containers). Registered only when Podman or Docker was
  found.
- **Show Code** — off (empty) by default: the Code group (Search code,
  Ask, Knowledge notes, Open editor; `kludge_hotkey`; before 3.22.0
  Kludge's own top level). Registered only when `kludge` was found.
- **Show HTTP** — off (empty) by default: straight into
  [HTTP](#http) (`http_hotkey`). Registered only when `kludge` was found.
- **Show Projects** — off (empty) by default: straight into
  [Issei](#issei) (Run › Projects; `issei_hotkey`). Registered only when
  `issei` was found.
- **Show Artifacts** — off (empty) by default: straight into
  [Artifactory](#artifactory) (Run › Artifacts; `artifactory_hotkey`).
  Registered only when `/usr/bin/curl` is there (macOS).
- **Show Keys** — off (empty) by default (3.51.0): straight into Keys,
  every installed product's keys (System › Keys; `keys_hotkey`). See
  [Finding a key](#finding-a-key-3510).
- **Show Browser** — default `Ctrl+Shift+a` (3.35.0; off before):
  straight into [Browser](#browser), ready to type a search
  (`browser_hotkey`).
- **Show Passwords** — default `Ctrl+Shift+y` (3.35.0): straight into
  [Passwords](#passwords) (`passwords_hotkey`). Registered only when
  `yoink` was found.
- **Jump keys** — the letters of the main menu's [jump
  keys](#jump-keys-3350) that you changed, as `name=letter, …`
  (`jump_keys`); the note under it lists every name and the letters in
  effect.
- **Why not `Ctrl+Shift+b`, `k` and `h`** (3.35.0): Ply gives every
  `Cmd` chord a `Ctrl+Shift` twin by default (`ctrl_shift_alias`:
  `Ctrl+Shift+b` is its borders, `k` focus up, `h` focus left), and
  `Ctrl+Shift+h` is the panel's tuck key. Of the `Ctrl+Shift` letters
  only `a` and `y` are free in Ply, Ermine and Tatami, so Browser and
  Passwords have those and Show HTTP stays off until you set it.
  Upgrading from 3.34 or earlier fills these in once, only where the
  field was empty and no other shortcut of yours has the chord; a field
  you clear afterwards stays clear.
- **Copy chord** — default `Ctrl+Shift+c`. Pluck sends the OS copy
  keystroke to the app you're in; plain `Ctrl+c` is deliberately not
  used because it is the interrupt key in terminals. Each press logs
  one line (3.47.0): `copy key: Cmd+c sent to the app in front`,
  `copy key: not permitted, Cmd+c not sent: Pluck has no Accessibility
  grant (…)`, or `copy key: Cmd+c failed: <reason>`; never what was
  copied. A sent keystroke with nothing selected copies nothing, and
  nothing new appears in the Clipboard.
- **Slot modifier** — the modifier(s) in front of `1`–`9` for the slot
  hotkeys, default `Ctrl+Shift` (so `Ctrl+Shift+1` … `Ctrl+Shift+9`).
  `CmdOrCtrl+Shift` works too.

A hotkey is applied when you leave its field or press Enter (a
half-typed chord is never registered): the daemon unregisters every
global hotkey and registers them again from the new values. There is no
quit hotkey (2.8.0).

### Containers

- **Show stopped containers too** — off by default: the Containers
  source lists running containers only. `Ctrl+a` in the panel flips the
  same setting.
- **Terminal** — where a container's shell, its logs and the Podman
  machine's ssh open: **Automatic** (the first installed of Plyterm,
  Ghostty, kitty, Terminal; the menu says which), or one of them.

### Kludge

- **Profile** — the Kludge profile the Cloud menu passes as
  `--profile` (`kludge_profile`). Empty (the default) follows Kludge's
  own `[profiles] active`. Kludge › Profile in the panel sets it too.

### HTTP

- **Profile** — the Kludge profile the HTTP entry passes as `--profile`
  (`http_profile`). Empty follows Kludge's own `[profiles] active`; a
  config from before 3.18.0 starts with its `kludge_profile`. HTTP ›
  Profile in the panel sets it too.

### Artifactory

- **URL** — Artifactory's base URL (`artifactory_url`), such as
  `https://artifactory.example.com/artifactory`; a trailing `/` is
  dropped.
- **Alias** — the package-name prefix the trash can is listed under
  (`artifactory_alias`), such as `xxx-xxxxxxx-`; a comma-separated list
  for more than one. `-`, `_` and `.` count as the same, case is
  ignored.

Each is saved when you leave its field or press Enter. The user ID and
password are not here: set them in the panel (Artifactory › Update
credentials). See [Artifactory](#artifactory).

### Browser

- **Confluence address** — the address you open your Confluence at
  (`https://wiki.work.example`, or `https://work.atlassian.net`). Saving
  it adds (or updates) a **Confluence** engine; the line under the field
  says which search path it took (Cloud's `/wiki/search` for
  `atlassian.net`, Server and Data Center's `/dosearchsite.action`
  otherwise). `http://` is refused.
- **Jira address** (3.26.0, `browser_jira`) — where a typed key
  (`PROJ-2134`) or `@userid` opens (`https://jira.work.example`). Saving
  it empty means Issei's `jira-url`, read once per run; the line under
  the field says which.
- **GitHub host** (3.28.0, `browser_github_host`) — the host Pull
  requests (and, 3.29.0, Repos; Unreleased, Folders' pull requests) asks (`github.work.example` for GitHub
  Enterprise); every `gh` call runs with `GH_HOST` set to it. Empty means Ermine's
  `~/.ermine/extras.toml` `[github] host`, else `github.com`.
- **Clone roots** (3.28.0, `browser_repo_roots`) — where My repos (and
  Repos' clone rows) look for local clones, comma-separated (`~/source,
  ~/work`). Empty means
  extras.toml's `[repos] roots`, else `~/source`.
- **Pull request orgs** (3.28.0, `browser_pr_orgs`) — the orgs Pull
  requests › Orgs lists (`acme, octo`). Empty: that row says to set
  them.
- **The engines** — one field each (`browser_engines`): an `https://`
  address with `{}` once, where the words go. Edit one in place, remove
  it, or add another (a name and its address). Google is there by
  default.
- The Browser's hotkey is in Hotkeys (**Show Browser**). See
  [Browser](#browser).

### Help

Where the main menu's entries went in 3.22.0 (the table in [Where things
went](#where-things-went-3220)).

### Appearance

- **Follow system theme** — on by default. The panel tracks the OS
  Light/Dark mode in real time, with a slightly translucent background
  (about 85 % opaque).
- **Background** / **Text colour** — used when "Follow system theme" is
  off. Accept `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)`, `rgba(...)` or
  a basic color name (`white`, `black`, `transparent`).
- **Panel width (pt)** — 360 to 1200, default 640. Drag the number or
  click it to type.
- **Panel rows** — the most rows the panel shows before the list
  scrolls, 3 to 20, default 8. With fewer matches the panel is shorter.

(`popup_width`, `popup_height`, `margin_top`, `margin_right` and
`quit_hotkey` from Hoarder's config are dropped when it is migrated.)

### Daemon

Whether the daemon answers (pid, uptime, version, item counts, whether
its hotkeys registered), the LaunchAgent's state (`agent: installed,
loaded, pid …`) and `restarts since <first log line>: N`, refreshed every
2 s. **Restart daemon** (`launchctl kickstart -k` when the agent is
loaded), **Quit daemon** (unloads the agent first, like `pluck daemon
stop`), **Open log** (`~/.pluck/pluck.log`). When it is not running:
**Start daemon** (through the agent if installed, else a background
`pluck daemon`).

### About

Version, data directory, socket, config and log paths, and the
LaunchAgent's label and plist path.

## Privacy & security

- **History on disk is encrypted.** XChaCha20-Poly1305 with a fresh
  24-byte random nonce per file write. The key is 32 random bytes in
  your login keychain (service `dev.dhishumb.pluck`, account `db-key`);
  no key file is kept (3.17.0 moves an old `~/.pluck/.key` there on its
  first start, checks it, then deletes the file). `~/.pluck` is `0700`
  and every file in it `0600`.
- **Notes are encrypted the same way** (`~/.pluck/notes.json`), and
  their text is never written to the log.
- **What you type into a Kludge search goes to Kludge on its standard
  input**, never on a command line where other programs could see it
  (Kludge 7.1.0 or later: notes search, code search, symbol search and
  `kg show`; an older Kludge still gets it as an argument).
- **Your Artifactory login is encrypted the same way**
  (`~/.pluck/artifactory.json`, mode `0600`). It goes to `curl` on its
  standard input, never on a command line, and neither the user ID nor
  the password is ever logged; the user ID is shown masked, the
  password never.
- **Secret values never touch disk in plaintext.** They live in the OS
  keychain, fetched on demand.
- **Secrets don't stay on the system clipboard.** Saving one clears the
  clipboard if it still holds the value. Selecting one puts it on the
  clipboard for your `Cmd+v`, then restores whatever was there before (or
  clears it) after 30 s or as soon as you copy something else; with
  "Paste on select" that happens half a second after the paste. Pluck
  does not record the secret while it passes through.
- **Hidden values stay hidden until you ask.** Kludge tokens, auth
  headers and cookies, and a Secret you view (`Ctrl+o`) are masked until
  `Ctrl+e`, never logged, and dropped when their view closes. `Ctrl+c`
  on one puts the real value on the clipboard without recording it; it
  stays there until you copy something else.
- **Sensitive clipboard payloads are skipped at the source.** Password
  managers tag their clipboard items with community UTIs; Pluck
  respects them before the text ever enters memory.
- **Manually-typed passwords**, however, look like regular text to the
  clipboard. Either pause capture before copying them, or use `Ctrl+s` to
  immediately move the item from history into the keychain.

Without the Keychain (an SSH session, a locked login keychain) Pluck
says so in its log and in `pluck doctor` and leaves the encrypted files
closed: it reads, moves and writes nothing until the Keychain is back.
If the Keychain item is lost, or does not open the files, Pluck never
makes a new key over them; it says to run `pluck store recover` or
`pluck store import`.

**After an upgrade, macOS asks once (3.17.1).** Every new build is a new
program to the Keychain, so the first read of the store key by a new
build needs your OK. `./scripts/install.sh --upgrade` asks for it in the
terminal, before it changes anything: it prints that macOS will ask
once, runs `pluck store unlock`, and you choose *Always Allow* (macOS
asks for your login password). If you choose *Deny*, or anything fails,
the install stops and the running Pluck and the installed app stay as
they were. Then the installer copies your data files, encrypted, to
`~/.pluck/backup/pre-<version>/` (the newest two are kept), keeps the
installed app as `/Applications/Pluck.app.prev`, swaps in the new one,
restarts the daemon and checks with `pluck doctor --json` that the store
is open and the counts are the same as before. If not, it puts
`Pluck.app.prev` back and says why.

The daemon, `pluck doctor` and every other command read the key with
Keychain dialogs off and give up after about 5 seconds, so they never
put a dialog up or hang. A build that has not been allowed yet keeps the
store closed and says, in the panel, in `pluck doctor` and in the log:

    Pluck's data is locked: run `pluck store unlock` in a terminal

Run `pluck store unlock` in a terminal, choose *Always Allow*, then
`pluck daemon restart`. `store unlock` only reads the key and checks it
against your files. It never makes a new key. If you chose *Allow*
instead of *Always Allow*, it says so (the daemon would still be locked).

### Recovery key, moving to a new Mac

- **Recovery key.** `pluck recovery create` (or Settings › Security ›
  Create recovery key) makes a key pair and shows the secret half,
  `AGE-SECRET-KEY-1…`, once. Write it down or keep it in a password
  manager, offline; Pluck keeps it nowhere. In Settings it is masked:
  `Ctrl+e` reveals it, `Ctrl+c` copies it without it entering your
  clipboard history, closing the view clears it. The public half goes to
  `~/.config/dhishumb/recovery.pub`, and Pluck seals its data key to it
  (`~/.pluck/db-key.age`) at every start. `pluck recovery rotate` (press
  Rotate twice in Settings) makes a new pair; copies sealed before still
  open with the old secret. `pluck recovery status` (and Settings ›
  Security) lists each installed product with its version: sealed to the
  current key, to an old one, or unknown. Ply 3.0.0+ is read from `ply
  store status --json` (with "Ply's saved state is locked: run `ply store
  unlock`" when it is), Kludge 7.1.0+ from `kludge db seal --check
  --json`, Issei 2.0.0+ from `issei doctor --json` (never `--apply`),
  Ermine 2.0.0+ from `ermine store status --json`, and Yoink 2.0.0+
  (3.35.0) from `yoink store status --json` (a vault this Mac cannot
  open adds Yoink's line, naming `yoink store unlock`; `yoink store seal`
  seals it now, and Yoink also seals at its start). An older version
  says what it needs (`needs Issei 2.0.0`). These are read-only calls.
- **The Keychain item is gone** (a password reset, a new Mac with
  `~/.pluck` copied over): `pluck daemon stop`, then `pluck store
  recover` and type the recovery key (it is not echoed; or pipe it as
  one line). Pluck checks that the key opens your files before it puts
  it into the Keychain, and never replaces an item that already does.
- **A new Mac.** `pluck store export ~/pluck.export` writes your
  history, images, notes, Secrets (with their values) and Artifactory
  login into one file, encrypted with a passphrase you type twice (12
  characters or more; never on the command line). On the new Mac:
  `pluck daemon stop`, `pluck store import ~/pluck.export`, the
  passphrase, `pluck daemon start`. An import refuses a Pluck that
  already has data unless you add `--replace`, which keeps the current
  files in `~/.pluck/before-import-<time>/`, still encrypted. A wrong
  passphrase changes nothing.

## Troubleshooting

**Pasting goes into the terminal that launched Pluck, not where my cursor
is.** Pluck snapshots the frontmost app before stealing focus and
re-activates it before synthesizing `Cmd+v`. If you still see this, it's
usually that the source app is no longer the frontmost — Pluck uses
macOS's `NSWorkspace.frontmostApplication` at the moment you press the
hotkey.

**The panel opens but arrow keys / Enter do nothing.** The search input
needs to be focused. Pluck puts the focus there on every show and
whenever nothing else in the panel has it — click once on the field if
it ever gets lost.

**My toggle hotkey doesn't work after changing it.** Check the log
(`~/.pluck/pluck.log`): each change logs `registered global shortcut
…` or `FAILED to parse hotkey …` / `FAILED to register …` (another app
already owns that chord). An unparseable toggle falls back to
`Ctrl+Shift+v`.

**The synthesized `Cmd+v` doesn't paste** (the item lands on the clipboard,
but you have to press `Cmd+v` yourself). Pluck lacks Accessibility
permission. The panel's footer says `Cmd+v to paste · click to enable
Accessibility` while that is the case; click it (or go to System Settings
→ Privacy & Security → Accessibility) and enable Pluck. The footer
goes back to the key hints the next time the panel opens. If Pluck is
already toggled on there and pastes still don't land, the entry is stale
(an earlier build signed differently, e.g. `PLUCK_SKIP_CODESIGN=1`):

```bash
tccutil reset Accessibility com.dhishumb.pluck
```

then enable it again when the dialog appears. `~/.pluck/pluck.log`
(written by the daemon whenever its stderr is not a terminal; each
line timestamped, kept across launches for one hour, ERROR and panic
lines for a day) says `accessibility: trusted` or `NOT trusted` at startup, and
records each paste attempt.

**`pluck` exits immediately with "another instance is already running".**
That's the single-instance lock (`~/.pluck/pluck.lock`). Use the one
that's running (Ctrl+Shift+v), or stop it first (`pluck daemon stop`).

**The panel says "Pluck's data is locked".** This build of Pluck has
not been allowed to read its store key yet. That happens after an
upgrade when the installer's prompt was skipped, or after a hand-made
build. Run `pluck store unlock` in a terminal, choose *Always Allow*,
then run `pluck daemon restart`.

**A Kludge, Issei or Ply row says to unlock something.** Each tool reads
its own key without a dialog when Pluck calls it. When it can't, the row
shows the tool's own line or what to run: "Open a terminal and run
`kludge db unlock`", Issei's `issei store unlock` line, or "Ply's saved
state is locked: run `ply store unlock`" next to every Ply session.
Pluck never runs these itself. "issei: the store is in use by …" means
another Issei is upgrading its store, so try again in a moment.

**A Keychain prompt appears when pasting a Secret.** Either the secret
came from Hoarder and is being moved to the `Pluck` keychain service (once
per secret; the log says `secret #N: moved from keychain service
"Hoarder" to "Pluck"`), or it was saved by a build with a different code
identity. Click *Always Allow*; builds installed via
`scripts/install.sh` share one identity from then on. If you deny it,
the secret keeps being read from the old entry and Pluck asks again next
time.

## Coming from Hoarder

Pluck is Hoarder renamed (3.0.0). `scripts/install.sh` stops Hoarder and
removes its LaunchAgent, login item and `hoarder` command; the first
start of the Pluck daemon copies `~/.hoarder` into `~/.pluck` — the
encryption key, history and pins, image blobs, secret labels and
settings — and writes `~/.hoarder/MIGRATED-TO-PLUCK`. The installer
then removes what is left of Hoarder (3.2.0+): the app, `~/.hoarder`,
the Keychain entries, the `hoarder-codesign` certificate. What changes
for you:

- the command is `pluck`, the data directory `~/.pluck`, the log
  `~/.pluck/pluck.log`, the app `Pluck.app`;
- macOS asks for Accessibility again (new bundle id,
  `com.dhishumb.pluck`); until you allow it, picks go to the clipboard;
- each Secret's value moves from the `Hoarder` to the `Pluck` keychain
  service when the installer runs `pluck migrate` (there may be one
  Keychain prompt per secret; click *Always Allow*). A secret whose
  prompt you dismiss stays under the old service, is still readable, and
  moves the first time you paste it or run `pluck migrate` again;
- nothing of Hoarder is deleted until its data has been carried over:
  `~/.hoarder` stays while the marker is missing or names a skipped
  file, the old Keychain entries while a secret still points at them.
  The installer says what it kept; `./scripts/install.sh --upgrade`
  later finishes the removal. `PLUCK_KEEP_HOARDER=1` keeps all of it.
