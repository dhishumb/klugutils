# Profiles

A profile is a named set of `KEY=value` pairs - base URLs, connection
strings, tokens, `RUST_LOG`, `AWS_PROFILE` - in **two parts**:

| Part | What it is for |
| --- | --- |
| `[http]` | `{{KEY}}` in the HTTP tab (resolved first) |
| `[env]` | the environment of what the terminal's session spawns - and the `{{KEY}}` fallback after `[http]` |

kludge ships five profiles - `local`, `dev`, `qa`, `prod`, `sandbox` -
and you can add as many as you like. **Names are case-insensitive**:
they are stored and shown lowercase, so `QA` (typed, imported from a
Bruno environment, given to `kludge profile`, or in `[profiles] active`)
is `qa`. Every profile starts with the cloud keys in its `[env]` part,
empty: `AWS_REGION`, `CLOUD_LOGIN_URL`, `CLOUD_USER`, `CLOUD_PASSWORD` (secret),
`CLOUD_ROLE`, `CLOUD_ACCOUNT`, `CLOUD_LOGIN_CMD` (see
[cloud.md](cloud.md)) - fill them, or delete the ones you don't use.
Valkey is not among them: its connections are added in the Cloud tab's
Valkey view (`n`). The empty `VALKEY_URL` 3.18 seeded goes once at
startup; one you set stays. They live in kludge's
database (the `env/profiles` table), not in files, and are shared by the
Settings tab and the HTTP tab.

"Profile" means only this. The config documents merged on top of
`config` (the `[profile] active` selector, stored as `profile:<name>`)
are called **overlays**; the Settings tab lists them as
`overlay:<name>`. See [config.md](config.md).

## A new key reaches every profile

Create a key in one profile - `a` in the grid then `w`, a pasted or
imported line, raw mode, `kludge profile set` or `import` - and it is
added to the same part (`[http]` or `[env]`) of every other profile that
lacks it, **empty**, with the same secret flag, so each profile shows
the key it still has to fill. The `shared` profile is left out both
ways: a key created there is not copied, and it never receives copies.
The grid's status line says where they went (`saved profile dev | new
keys also added, empty, to local, qa, prod`); `kludge profile set` prints
`also added API_TOKEN (empty) to local, qa, prod` on stderr.

Such a copy is a **placeholder**, drawn `(unset)` and dimmed in the grid.
It changes nothing until it is filled: it is no `{{KEY}}` value (`shared`
and the collection vars still answer, and a key nobody sets stays
`{{KEY}}`), it does not unset an inherited variable for what the session
spawns, and the cloud credentials ignore it. Any edit of its value -
`Enter` in the grid, `kludge profile set`, a script update, an import,
even one that leaves it empty - makes it an ordinary var, with an empty
value meaning what it always did (below). Deleting or renaming a key
stays in its profile. Keys that existed before this release are not
copied anywhere.

`kludge profile show --json` adds `"placeholder": true` to a
placeholder's row (and nothing to the others); its value shows empty.
`kludge profile export` / the grid's `E` / `Y` write a placeholder as a
commented line, `# KEY=`, which an import reads as no key at all - the
same meaning; raw mode (`R`) shows it as `KEY=` and keeps it a
placeholder while the line stays empty. A config bundle keeps the flag
(`placeholder = true`), and a bundle's placeholder never replaces a
value you have.

## Which profile is active

Every terminal (session) has its **own** active profile, shown in the
tab bar as `profile:<name>`. Switching in one terminal never moves
another, so one window can talk to `dev` while the next talks to `prod`.

- A new session starts on `[profiles] active` from the `config`
  document (`"local"` by default; see [config.md](config.md)). `[env]`
  is the old name of that table: still read, with a load warning.
- **`<leader> p`** from any tab (also inside an editor buffer) opens the
  profile picker: `@` marks this session's profile, `Enter` makes the
  one under the cursor this session's, `Esc` cancels. The palette (`F4`)
  has it as "Set app profile..."; in the HTTP tab it also has "Set HTTP
  profile...", the same as `s` in its Profiles view.
- `s` in the Settings tab (Profiles branch) makes the open profile this
  session's.
- In the HTTP tab, `E` (from anywhere) opens the sidebar's Profiles
  view; `Enter` on a profile makes it this session's (app) profile,
  `s` pins it for the HTTP tab only, `=` follows the app profile again.

## `{{KEY}}` in the HTTP tab

`{{KEY}}` anywhere in a request (URL, params, headers, body, auth,
GraphQL query and variables, cookies) resolves at send time from, in
order of precedence:

1. the request's own `vars:pre-request` (the HTTP tab's Vars sub-tab),
2. the active profile's `[http]` part,
3. the active profile's `[env]` part,
4. the `shared` profile, when one exists (make it with `n`) - `[http]`
   then `[env]`: the place for values every profile has in common,
5. the folder's and the collection's vars (the collection's are edited
   in the HTTP sidebar).

An **empty** value: one of the seeded cloud keys left empty, or a
placeholder (above), is unset - it neither substitutes as `""` nor hides
the `shared` profile's or a collection's value, so `{{AWS_REGION}}` stays
visible as `{{AWS_REGION}}` until something sets it. Any other key you
set to an empty value still substitutes as `""`, as before.

Script updates (`bru.setVar` / `bru.setEnvVar`, a `set_vars` line) and
`vars:post-response` values are saved to the active profile (in
the part the key already lives in; a new key goes to `[http]`), and the
cookie jar is kept with it.

## What gets the `[env]` part

The active profile's `[env]` part is exported, on top of kludge's own
environment, to what **this session** starts:

| Spawned by | Gets it |
| --- | --- |
| The inline terminal (`<leader> s`) - its `$SHELL` | yes |
| `!` (suspend to `$SHELL`) and installer runs (`SuspendAndRun`) | yes |
| Chat `!sh` and `!apply` run steps | yes |
| The coder loop's test command (`!agent`, `!ship`, `<leader> t s`) | yes (snapshot when the run starts) |
| Debug launches: the adapter, `pre_launch`, and the launch request's `env` | yes |
| The Git tab's `git` / `gh` commands | yes |
| The Editor's git signs / stage / reset / blame (`<leader> g`) and the file tree's `trash` (`d`) | yes |
| The Git tab's `git` / `gh` commands and its `[git] commands` (`sh -c`) | yes |
| The HTTP tab's pre/post scripts | yes |
| The markdown viewer (`[ui] markdown_viewer`, or the OS opener when it is empty or not on `PATH`): Files / Notes `O`, Editor `:preview!` | yes (its `PATH` also decides where the viewer is looked up) |
| Language servers | **no** - one server per project root, shared by every terminal |
| Chat agents (ACP: claude / aider / copilot) | **no** - shared by every terminal |
| kludge's own helpers (`rg` for search and `!grep`, the fzf file lister, the `git` queries behind `!ship`'s file list, debug-adapter discovery probes, image previews, the Files tab's `trash` command, the server's daily `git ls-remote` update check) | no |
| Files `o` (open in the default app) | yes (its `PATH` decides which opener runs; the app it starts is launched by the OS) |

A value overrides the inherited variable; an **empty value unsets it**
(`HTTPS_PROXY=` in a profile removes a proxy for that terminal's
children) - except the seeded cloud keys and placeholders (a key created
in another profile, not filled here), where empty means "not set here"
and the variable is inherited as it was. Secrets are just values here - masked on screen only.

Switching profile applies to what starts afterwards; a shell already
running in the inline terminal keeps the environment it started with
(open a new one). The env is re-read when the profile store changes
(another terminal, the other tab, `kludge profile import`), so edits
reach new children without switching.

## Secrets

A var is **secret** when you mark it (`S`), or when it arrives without a
flag - imported, pasted, added, migrated - with a key matching

```
(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)
```

A secret is drawn as `********` everywhere kludge draws it: the profile
grid (Settings and the HTTP sidebar), the raw `.env` buffer, the history
diff and the HTTP tab's `{{KEY}}` hover hint. Status lines name keys,
never values, and the tab bar shows only the profile name.

- `v` reveals (or hides again) the var under the cursor, or a `V`
  range, in that view only.
- `y` copies the **real** value.
- Editing a hidden secret (`Enter`) starts from an empty field: type
  the new value, or `Esc` to keep the old one. A secret-looking key's
  value is typed as `*`s in the add form.

Secrets are stored as plain rows in the store, like the HTTP tab's auth
fields - there is no encryption at rest. Anyone who can read
`~/.kludge/kludge.db` (owner-only, `0600`) can read them; a deleted one
is overwritten in the file, not left behind.

## The profile grid

The same grid edits a profile in the Settings tab (tree: **Profiles**)
and in the HTTP tab's sidebar (**Profiles** view). A profile shows as
two foldable sections:

```
+ profile: dev [+] | active here ------------------------+
| - [http]  2 vars                                        |
|   BASE_URL   https://dev.example                        |
|   API_TOKEN  ********                          [secret] |
| - [env]  1 var                                          |
|   RUST_LOG   debug                                      |
+---------------------------------------------------------+
```

Edits change a working copy (`[+]` in the title); `w` saves it, keeping
the last 20 versions.

| Key | Action |
| --- | --- |
| `j` / `k`, `g` / `G` | Move (section headers included) |
| `zc` / `zo` / `za` | Close / open / toggle the cursor's section; `Enter` on a header toggles it too |
| `a` | Add a var under the cursor's section: a two-field form (`key`, `value`; `Tab` between them) that says which section |
| `Enter` | Edit the value (one-field form, prefilled) |
| `d` | Delete the var, or the `V` range (confirm) |
| `y` | Yank the real value; on a `V` range, `KEY=value` lines (marked `# [http]` / `# [env]` when the range spans both) |
| `p` | Paste: one line replaces the value; `.env` lines add every pair to the cursor's section (markers split them) |
| `V` | Start / end a range; `j` / `k` extend it, `Esc` clears it |
| `S` | Toggle secret on the var or the range |
| `v` | Reveal / hide the var or the range |
| `I` | Import a `.env` file: a form with `path` and `part` (`env` by default; the part follows the path to `http` when the file name contains `http`, until you edit it; `# [http]` / `# [env]` markers in the file win). Counts are shown before you confirm |
| `E` | Export: `path` (prefilled `<name>.env`) and `part` - `http`, `env` or `all` (both, with markers). Real values |
| `C` / `n` / `D` | Clone / new / delete a profile (name form; delete asks; history keeps it) |
| `R` | Raw `.env` mode (below) |
| `w` | Save |

The forms are small popups (4-5 rows): typing inserts, `Left` / `Right`
/ `Home` / `End` move, `Backspace` erases, `Tab` / `S-Tab` change field,
`Enter` submits, `Esc` cancels and changes nothing.

Only in the **Settings tab**: `s` use this profile here, `c` copy the
var or range to another profile (into the same section), `u` history
(`Enter` restores a version).

Only in the **HTTP sidebar**: the list of profiles above the grid (`@`
marks this terminal's app profile, `*` an HTTP-only pin; `Enter` sets
the app profile, `s` pins the HTTP one, `=` un-pins; a footer line
lists them; `l` / `Right` enters the grid, `h` / `Left` / `Esc` goes
back, `Esc` in the list returns to Collections; moving the list is refused while the
grid has unsaved edits - `w` saves them, `r` reverts), `H` / `L` switch
the sidebar between Collections and Profiles.

Relative `I` / `E` paths resolve in the directory the terminal was
launched from; `~/` is your home.

### Pasting from the terminal

Your terminal's own paste (`Cmd+V`, middle click, a paste shortcut)
works in every text input - kludge receives it as one paste, not as
typed keys, so a pasted `q` or `i` is text, never a binding:

- **A form field** (a value, a key, a name, a secret) takes the paste's
  first line; a secret field stays masked as `*`s.
- **On the grid itself** (focused, nothing being edited - `l` enters it
  from the HTTP sidebar's list), `KEY=value` lines -
  one or many - merge like `p` into the cursor's section (`[http]` or
  `[env]`): `added N, replaced M | w to save`. Plain text that is not
  `KEY=value` is refused rather than written over a value: `Enter`
  edits a value, then paste.
- **Raw `.env` mode** (`R`) inserts the whole text at the cursor, lines
  intact, as one undo step.

`p` (the clipboard) works as before; a terminal paste never touches the
clipboard.

### Raw `.env` mode (`R`)

The whole profile as `.env` text in the vim buffer, both sections under
`# [http]` / `# [env]` markers - paste anything, reorder, move lines
between sections, delete lines. Secrets are written as `********` unless
you revealed them with `v` before pressing `R`. On `:w` every line is
parsed; a bad one (say `NOEQUALS` on line 4) is reported as `not saved:
line 4: expected KEY=value, got ...` and nothing is saved. Otherwise the
profile becomes exactly the text - lines you deleted are removed, a line
before any marker goes to `[env]` - and the status says `added a,
changed c, unchanged u, removed r`. A secret still reading exactly
`********` keeps its stored value; type over it to change it. `:wq`
saves and goes back; `q` / `Esc` / `:q` go back when clean, `:q!`
discards.

## `.env` format

What import, paste and raw mode read:

```sh
# comments and blank lines are skipped
# [http]            <- a section marker (raw mode, --all exports, imports)
BASE_URL=https://api.dev.example
# [env]
DB_URL=postgres://user@db.dev/app
export API_TOKEN="abc \"quoted\" \n with escapes"   # \n \t \r \" \\ \$
SINGLE='taken literally, $NO_EXPANSION'
PLAIN=value with spaces   # a comment after whitespace
HASH=a#b                  # a `#` not after whitespace is part of the value
EMPTY=
```

Keys are a letter or `_`, then letters, digits, `_`, `.`, `-`. A key
given twice keeps its last value. Export writes one `KEY=value` line
per var, double-quoted (with escapes) only when the value needs it, so
`E` then `I` round-trips exactly.

## Command line

```sh
kludge profile list                          # profiles: http / env counts, secrets, last saved
kludge profile export dev > dev.env          # the env part (default), real values
kludge profile export dev --http             # the http part
kludge profile export dev --all > dev.all    # both, with # [http] / # [env] markers
kludge profile import qa dev.env             # merge into qa's env part (existing keys overwritten)
kludge profile import qa api.env --http      # into the http part
cat .env | kludge profile import local -     # from stdin
kludge profile show dev                      # every var: part  KEY  value, secrets ********
kludge profile show dev --http --reveal      # the http part, real values
kludge profile show dev --json               # [{part, key, value, secret, masked}]
printf %s "$TOKEN" | kludge profile set dev API_TOKEN --env   # one key, value on stdin
printf %s x | kludge profile set dev BASE_URL                 # the part that has it
printf %s v | kludge profile set dev NEW_KEY --http           # new: also added, empty, to the others
kludge profile set dev NOTE --http --plain < note.txt         # --secret / --plain set the flag
kludge profile unset dev OLD_KEY OTHER_KEY   # all or nothing
```

`show`, `set` and `unset` take `--json` and exit 0 / 1 (failed) / 2
(usage). `set` reads the value from stdin only - never from argv - and
drops one trailing newline; a terminal on stdin is refused rather than
prompted. With no `--http` / `--env` the part is the one that has the
key (in both, or a new key: name it). A new key's secret flag follows
the secret-key rule, an existing key keeps its flag. Neither `set` nor
`unset` creates a profile, and neither prints the value; `unset` with
one missing key (or a key in both parts and no flag) removes nothing.
With a server running both go through it (`ClientMsg::EnvEdit`).

An imported file with markers splits by them regardless of the flag.
With a server running, `import` goes through it (`ClientMsg::EnvPut`)
and every session re-reads the profile (its HTTP tab, grid and child
env). A file with a bad line is refused - with the line number - and
nothing is saved.

`kludge env ...` is the old name of this command: it still works (with
a note) for one release.

## Upgrading

- **To v3.18.** At the first start the server merges profiles whose
  names differ only by case into the lowercase one - `QA` into `qa`:
  keys from the other copy fill gaps and never overwrite, cookies are
  merged, its history moves under the lowercase name, its row is
  removed, and the server log says `profiles: merged \`QA\` into \`qa\`
  (N key(s) filled in)` for each. Then every profile gets the empty
  cloud keys it lacks, once (values are never touched; a key you delete
  later stays deleted), logged as `profiles: added the empty cloud keys
  to N profile(s)`. An empty seeded key is not exported to what a
  terminal spawns (it used to mean "unset this variable"; for those
  seven keys it now means "not set here"), so your shell's own
  `AWS_REGION` is still inherited.
- **From v3.10.** Profiles gain the `[env]` part; what you had is the
  `[http]` part (stored under the same `vars` field, so there is no data
  migration and older rows load with an empty `[env]`). `env:<name>` in
  the tab bar is now `profile:<name>`, `[env] active` is `[profiles]
  active` (the old table still loads, with a warning), `kludge env` is
  `kludge profile`, the Settings tree's Environments branch is
  Profiles, and the config overlays are shown as `overlay:<name>`. The
  HTTP tab's `E` picker and the Vars sub-tab's profile view are gone:
  profiles live in the sidebar's Profiles view now.
- **From the HTTP tab's own environments (before v3.10).** On the first
  start they are moved into profiles' `[http]` part, once: an env named
  like an existing profile (`dev`) is merged into it - the HTTP value
  wins a conflict, and the server log says so - and any other env
  becomes a new profile. Disabled HTTP vars are not moved (the log lists
  them). The old `http/envs` rows are then deleted (`removed N legacy
  http env rows` in the log); the profiles and their history hold the
  data. A server that already migrated on v3.10 deletes the leftover
  rows on its next start.
