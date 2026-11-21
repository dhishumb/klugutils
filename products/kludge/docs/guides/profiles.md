# Profiles

A profile is a named set of `KEY=value` pairs - base URLs, connection
strings, tokens, `RUST_LOG`, `AWS_PROFILE` - in two parts. `[http]`
feeds `{{KEY}}` in the HTTP tab. `[env]` is the environment of what the
terminal's session starts, and the `{{KEY}}` fallback after `[http]`.
Profiles live in kludge's database and are shared by the Settings tab
and the HTTP tab. Keys are in [keys.md](keys.md#settings) (the profile
grid).

"Profile" means only this. The config documents merged on top of
`config` are **overlays**, shown as `overlay:<name>` (see
[config.md](config.md)).

## Which profiles exist

kludge ships `local`, `dev`, `qa`, `prod` and `sandbox`, and you can add
more. Names are case-insensitive and stored lowercase, so `QA` is `qa`.
Each starts with the cloud keys in `[env]`, empty: `AWS_REGION`,
`CLOUD_LOGIN_URL`, `CLOUD_USER`, `CLOUD_PASSWORD` (secret),
`CLOUD_ROLE`, `CLOUD_ACCOUNT`, `CLOUD_LOGIN_CMD` (see
[cloud.md](cloud.md)). Fill them or delete the ones you do not use.

## Create a profile

Open the Settings tab (`<leader> <leader> s`), put the cursor on a
profile in the tree and press `n`, type a lowercase name, press `Enter`.
`C` makes a copy of the open profile instead, and `D` deletes it after a
`y`. `w` saves. In the HTTP tab the sidebar's Profiles view has the same
grid.

## Which profile is active

Each terminal has its own active profile, shown on the status row as
`profile:<name>`; switching in one never moves another. From any tab
press `<leader> p`, move to a profile, press `Enter`; `Esc` cancels. In
the Settings tab press `s` on an open profile. The palette (`F4`) has
"Set app profile...". A new terminal starts on `[profiles] active` from
the `config` document (`"local"` by default).

## Switch the profile for the HTTP tab only

In the HTTP tab press `E` to open the sidebar's Profiles view. `Enter`
on a profile makes it this terminal's profile, `s` pins it for the HTTP
tab alone (shown `*`), and `=` follows the terminal's profile again. The
palette's "Set HTTP profile..." does the same pin.

## Add a variable

Open the profile in the grid. Put the cursor in the `[http]` or `[env]`
section, press `a`, type the key, press `Tab`, type the value, press
`Enter`. `w` saves. `Enter` on a var edits its value, `d` deletes it
after a `y`. `zc`, `zo` and `za` fold a section, and `Enter` on a
section header folds it too.

## A new key reaches every profile

A key you create in one profile (in the grid, a paste, raw mode,
`kludge profile set` or an import) is also added, empty, to the same
part of every other profile except `shared`, with the same secret flag.
The status line says where: `saved profile dev | new keys also added,
empty, to local, qa, prod`. Each profile then shows the key it still has
to fill; `shared` never gets copies.

## What a placeholder is

Such an empty copy is a **placeholder**, drawn `(unset)` and dimmed. It
is no `{{KEY}}` value, does not hide `shared` or collection values, and
does not unset an inherited variable. Any edit that fills it, even
leaving it empty, makes it an ordinary var. Exports write a placeholder
as `# KEY=`, and `kludge profile show --json` adds `"placeholder":
true`.

## Hide a value in a profile

Put the cursor on the var and press `S` to mark it secret. A secret is
drawn as `********` in the grid, the raw buffer and diffs. Press `v` to
reveal or hide it in that view only, and `y` to copy the real value.
Editing a hidden secret with `Enter` starts from an empty field: type
the new value, or `Esc` to keep the old one.

## What is secret automatically

A var is secret when it arrives without a flag - imported, pasted,
added - and its key matches this pattern:

```
(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)
```

Secrets are plain rows in the database, with no encryption of their
own; the file is encrypted as a whole and owner-only. Status lines name
keys, never values.

## Load a dotenv file into a profile

Open the profile in the Settings tab and press `I`. In the form type the
file's path (`~/` works) and the part, `env` or `http`, then press
`Enter`. The counts of added and changed keys show before you confirm.
Or from a shell:

```sh
kludge profile import qa dev.env           # load a dotenv file into a profile
kludge profile import qa dev.env --http    # into its http part
cat .env | kludge profile import local -   # from stdin
```

## Import a .env file

The part defaults to `env`, and moves to `http` when the file name
contains `http` until you edit it. A file with `# [http]` and `# [env]`
markers splits by them whatever you typed. A file with a bad line is
refused with its line number and nothing is saved. From a pipe:
`cat .env | kludge profile import local -`.

## Export a profile to a .env file

Press `E`, give the path (prefilled `<name>.env`) and the part: `http`,
`env` or `all` (both, with markers). Real values are written, so keep
the file private. From a shell:

```sh
kludge profile export dev > dev.env          # the env part
kludge profile export dev --http             # the http part
kludge profile export dev --all > dev.all    # both, with markers
```

## Copy a variable to another profile

Put the cursor on the var and press `c`; to copy several press `V`, move
with `j` and `k`, then `c`. Pick the target profile and press `Enter`:
the vars go into the same part. `Esc` or `q` copies nothing.

## Select and copy several vars

`V` starts a range, `j` and `k` extend it, `Esc` clears it. With a range
`y` yanks `KEY=value` lines (marked `# [http]` / `# [env]` when it spans
both), `d` deletes, `S` toggles secret and `v` reveals.

## Paste KEY=value lines

Your terminal's own paste works on the focused grid: `KEY=value` lines,
one or many, merge into the cursor's section and the status says
`added N, replaced M | w to save`. Text that is not `KEY=value` is refused
rather than written over a value. `p` pastes the clipboard the same way;
`P` replaces the whole profile from clipboard `.env` text after a
confirm, and `Y` yanks the whole profile with real values.

## Edit a profile as raw .env text

Press `R`: the profile as `.env` text in a vim buffer, both parts under
`# [http]` and `# [env]` markers. Reorder, move lines, paste anything.
`:w` parses every line; a bad one gives
`not saved: line 4: expected KEY=value` and nothing is saved. A secret still reading `********` keeps
its stored value. `:wq` saves, `q`, `Esc` or `:q` return when clean,
`:q!` discards.

## The .env format

```sh
# comments and blank lines are skipped
# [http]            <- a part marker
BASE_URL=https://api.dev.example
# [env]
export API_TOKEN="abc \"quoted\" \n"   # \n \t \r \" \\ \$
SINGLE='taken literally, $NO_EXPANSION'
PLAIN=value with spaces   # a comment after whitespace
HASH=a#b                  # a # not after whitespace is part of the value
EMPTY=
```

Keys start with a letter or `_`, then letters, digits, `_`, `.`, `-`. A
key given twice keeps its last value. Export writes one line per var,
double-quoted only when needed, so export then import round-trips.

## Where {{KEY}} gets its value in the HTTP tab

`{{KEY}}` in a request (URL, params, headers, body, auth, GraphQL,
cookies) resolves at send time from, in order: the request's own
`vars:pre-request`; the active profile's `[http]` part; its `[env]`
part; the `shared` profile (make it with `n`; the place for values
every profile has); then the folder's and collection's vars. An empty
placeholder or seeded cloud key counts as unset and stays `{{KEY}}`
until something sets it.

## Script updates

`bru.setVar`, `bru.setEnvVar`, a `set_vars` line and `vars:post-response`
values are saved to the active profile, in the part the key lives in; a
new key goes to `[http]`. The cookie jar is kept with the profile.

## What the [env] part reaches

The active profile's `[env]` part is exported, over kludge's own
environment, to what this session starts. A value overrides the
inherited variable; an empty value unsets it (`HTTPS_PROXY=` removes a
proxy for that terminal's children), except placeholders and the
seeded cloud keys, where empty means not set here.

| Spawned by | Gets it |
| --- | --- |
| The inline terminal (`<leader> s`) and `!` suspend | yes |
| Chat `!sh` and `!apply` run steps | yes |
| The coder loop's test command (`!agent`, `!ship`) | yes, as the run starts |
| Debug launches: the adapter, `pre_launch`, the launch `env` | yes |
| The Git tab's `git` / `gh` commands and `[git] commands` | yes |
| The Editor's git signs / stage / blame and `trash` | yes |
| The HTTP tab's pre/post scripts | yes |
| The markdown viewer and Files `o` | yes |
| Language servers | no: one per project, shared by every terminal |
| Chat agents (claude / aider / copilot) | no: shared by every terminal |
| kludge's own helpers (`rg`, the fzf lister, update check) | no |

Switching profile applies to what starts afterwards; a shell already
running in the inline terminal keeps its environment, so open a new one.

## Profiles from the command line

```sh
kludge profile list                          # counts, secrets, last saved
kludge profile show dev [--http] [--reveal]  # part  KEY  value, secrets ********
kludge profile show dev --json               # [{part, key, value, secret, masked}]
kludge profile export dev --all > dev.all    # both parts, with markers
kludge profile import qa dev.env [--http]    # merge; existing keys overwritten
cat .env | kludge profile import local -     # from stdin
printf %s "$TOKEN" | kludge profile set dev API_TOKEN --env
kludge profile unset dev OLD_KEY OTHER_KEY   # all or nothing
```

`set` reads the value from stdin only - never argv - and drops one
trailing newline; a terminal on stdin is refused. With no `--http` or
`--env` the part is the one holding the key; a new key needs one.
`--secret` or `--plain` sets the flag, otherwise a new key follows the
secret-key rule. Neither `set` nor `unset` creates a profile or prints a
value. `show`, `set` and `unset` take `--json` and exit 0, 1 or 2. With
a server running the writes go through it and every session re-reads
the profile.
