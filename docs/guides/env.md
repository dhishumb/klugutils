# Environment profiles

An environment profile is a named set of `KEY=value` pairs: base URLs,
connection strings, tokens. kludge ships five empty ones - `local`,
`dev`, `qa`, `prod`, `sandbox` - and you can add as many as you like.
They live in kludge's database (the `env/profiles` table), not in
files, and are shared by the HTTP tab and the Settings tab.

## Which profile is active

Every terminal (session) has its **own** active profile, shown in the
tab bar as `env:<name>`. Switching in one terminal never moves another,
so one window can talk to `dev` while the next talks to `prod`.

- A new session starts on `[env] active` from the `config` document
  (`"local"` by default; see [config.md](config.md)).
- `s` in the Settings tab (Environments branch) makes the open profile
  this session's.
- `E` in the HTTP tab opens a picker of every profile; `Enter` uses one.

## `{{KEY}}` in the HTTP tab

`{{KEY}}` anywhere in a request (URL, params, headers, body, auth,
GraphQL query and variables, cookies) resolves at send time from, in
order of precedence:

1. the session's active profile,
2. the `shared` profile, when one exists (make it with `n` in the
   Settings tab) - the place for values every environment has in
   common,
3. the request's collection vars.

The HTTP tab's Vars sub-tab edits the active profile in place (`a`
add, `dd` delete, `e` edit); pre/post-script `mut:env:` updates and the
cookie jar are saved to it too.

## Secrets

A var is **secret** when you mark it (`S` in the Settings tab), or when
it arrives without a flag - imported, pasted, added, migrated - with a
key matching

```
(?i)(secret|password|passwd|token|api[_-]?key|conn(ection)?[_-]?str|dsn)
```

A secret is drawn as `********` everywhere kludge draws it: the
Settings grid, the raw `.env` buffer, the history diff, the HTTP tab's
Vars view and its `{{KEY}}` hover hint. Status lines name keys, never
values, and the tab bar shows only the profile name.

- `v` reveals (or hides again) the var under the cursor, or a `V`
  range, in that Settings view only.
- `y` copies the **real** value.
- Editing a hidden secret (`Enter`) starts from an empty field: type
  the new value, or `Esc` to keep the old one. A secret's value typed
  into the `a` prompt is shown as `*`s.

Secrets are stored as plain rows in LanceDB, like the HTTP tab's auth
fields - there is no encryption at rest (a separate item). Anyone who
can read `~/.kludge/lance/` can read them.

## Editing in the Settings tab

Open a profile from the tree's Environments branch. The grid shows one
row per var: `KEY  value  [secret]`. Grid edits change a working copy
(`[+]` in the title); `w` saves it, keeping the last 20 versions.

| Key | Action |
| --- | --- |
| `j` / `k`, `g` / `G` | Move |
| `a` | Add a var: the key, then the value |
| `Enter` | Edit the value |
| `d` | Delete the var, or the `V` range (confirm) |
| `y` | Yank the real value; on a `V` range, `KEY=value` lines |
| `p` | Paste: one line replaces the value; `.env` lines add every pair (`added N, replaced M`) |
| `V` | Start / end a range; `j` / `k` extend it, `Esc` clears it |
| `S` | Toggle secret on the var or the range |
| `v` | Reveal / hide the var or the range |
| `c` | Copy the var or the range to another profile (picker; saved at once) |
| `C` | Clone the profile (name prompt) |
| `n` | New empty profile |
| `D` | Delete the profile (confirm; its history keeps it) |
| `s` | Use this profile in this session |
| `I` | Import a `.env` file (path prompt; counts shown before you confirm) |
| `E` | Export the profile to a `.env` file (real values) |
| `R` | Raw `.env` mode |
| `u` | History; `Enter` restores a version |
| `w` | Save |

Relative `I` / `E` paths resolve in the directory the terminal was
launched from; `~/` is your home.

### Raw `.env` mode (`R`)

The whole profile as `.env` text in the vim buffer - paste anything,
reorder, delete lines. Secrets are written as `********` unless you
revealed them with `v` before pressing `R`. On `:w` every line is
parsed; a bad one (say `NOEQUALS` on line 3) is reported as
`not saved: line 3: expected KEY=value, got ...` and nothing is saved.
Otherwise the profile becomes exactly the text - lines you deleted are
removed - and the status says `added a, changed c, unchanged u,
removed r`. A secret still reading exactly `********` keeps its stored
value; type over it to change it. `:wq` saves and goes back; `q` /
`Esc` / `:q` go back when clean, `:q!` discards.

## `.env` format

What import, paste and raw mode read:

```sh
# comments and blank lines are skipped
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
kludge env list                        # profiles, var / secret counts, last saved
kludge env export dev > dev.env        # real values
kludge env import qa dev.env           # merge a file (existing keys overwritten)
cat .env | kludge env import local -   # from stdin
```

With a server running, `import` goes through it (`ClientMsg::EnvPut`),
and every session's HTTP tab re-reads the profile. A file with a bad
line is refused - with the line number - and nothing is saved.

## Upgrading from the HTTP tab's environments

Earlier versions of the HTTP tab kept their own environments (`http/envs`). On
the first start after upgrading they are moved into profiles, once: an
env named like an existing profile (`dev`) is merged into it - the HTTP
value wins a conflict, and the server log says so - and any other env
becomes a new profile. Disabled HTTP vars are not moved (the log lists
them). The old rows are left where they were; `env/meta` records that
the move ran. Which env the HTTP tab had active is not carried over:
the active profile is per session now.
