# ermine-extras

An RPC script that adds three commands to a running Ermine:

- `:prs` picks one of your open pull requests (through `gh`) and opens it beside the page;
- `:term` opens a terminal in the local clone of the GitHub repository on the page;
- `:jump` is one fuzzy picker over every tab and pane of every window, and the bookmarks.

It is an ordinary client of `docs/RPC.md`, built like `examples/rust`: the commands
exist while it is connected and go when it exits.

## Using it

Nothing to install: `ermine-extras` ships inside the Ermine bundle (next to `ermine-cli`:
`/Applications/Ermine.app/Contents/MacOS/ermine-extras` on macOS,
`~/.local/lib/ermine/ermine-extras` on Linux). The commands and keys are there as soon as
Ermine is; the process starts at the first use of one of them (that first one waits a
moment for it) and exits after 10 minutes without one, to start again the next time. The
bundle carries the list of commands and keys (`ermine-extras.json` with the resources,
written by `ermine-extras --manifest` when the bundle is built). Then:

| Key | Command | What |
|---|---|---|
| `<Space>o` | `:jump` | pick a tab, pane or bookmark |
| `<Space>p` | `:prs` | pick one of your open pull requests |
| `<Space>T` | `:term` | a terminal in the clone of the repository on the page |

The keys are bound only where nothing binds them already: a default binding, one in
`config.toml` or from `:bind` wins, and binding a key to `nop` keeps it unused. F1 (`:keys`)
lists them with the rest, and `:` completion shows each command with what it does.

`:prs` needs the GitHub CLI: `brew install gh` (Linux: your package manager's `gh`,
`github-cli` on Arch), then `gh auth login` in a terminal. At work, on GitHub Enterprise,
set `github.host` in `~/.ermine/extras.toml` (below) and run
`gh auth login --hostname <that host>`. Without either, `:prs` says what to run.

`extras.enabled = false` in `~/.ermine/config.toml` turns the bundled copy off (from the
next start).

## Development

Build and run your own copy instead of the bundled one:

```sh
cargo install --path extras        # ~/.cargo/bin/ermine-extras
```

```toml
# ~/.ermine/config.toml
startup = ["~/.cargo/bin/ermine-extras"]
```

A `startup` entry that runs an `ermine-extras` replaces the bundled copy, so the commands
are not registered twice; it runs as long as Ermine (no `--idle-exit`). A `startup` entry is split like a shell line and started
directly, with no shell:

- `~` and `~/...` are expanded, in the program and in its arguments. `~user` and `$VARS`
  are not.
- A bare name (`startup = ["ermine-extras"]`) is looked up on Ermine's own `$PATH`. That
  works when Ermine starts from a terminal whose `$PATH` has `~/.cargo/bin`, but not from
  the Dock, Spotlight or `open`: those give Ermine launchd's `$PATH`
  (`/usr/bin:/bin:/usr/sbin:/sbin`). Use the full `~/.cargo/bin/ermine-extras` path, which
  works however Ermine started.
- The script gets `ERMINE_RPC_SOCKET` and `ERMINE_DIR`. Lines it prints become statusbar
  messages: errors from stderr, information from stdout.

By hand, against a running Ermine: `ermine-extras` (`ERMINE_DIR` selects the browser, as
for `ermine-cli`). It takes over the commands while the bundled copy is not running; while
it is (from a first use until it went idle), the second registration is refused, so turn
the bundled one off with `extras.enabled = false` for that.
`ermine-extras --help` lists the environment it reads.

## Configuration

`~/.ermine/extras.toml` (`$ERMINE_DIR/extras.toml`). Every key has a default and the file
may be missing; Ermine writes one when it is, every key below commented out at its default
with what it does. An unknown key or a wrong type is reported when the script starts, and
the script then runs with the defaults.

```toml
[github]
host = "github.com"            # GitHub Enterprise: your host, e.g. "github.example.com"

[repos]
roots = ["~/source"]           # where :term looks for local clones
clone_root = "~/source"        # where :term clones a missing repository (default: the first root)

[terminal]
command = "open -na Ghostty.app --args --working-directory={dir}"   # default: plyterm
```

For GitHub Enterprise, set `github.host` and log `gh` in to that host
(`gh auth login --hostname github.example.com`). Every `gh` call runs with `GH_HOST` set to
it, `:term` recognises pages on that host only, and clones by `host/owner/repo`.

`terminal.command` is split like a shell line, with `{dir}` replaced in every word by the
clone's directory. No shell runs it, so a directory with spaces needs no quoting. Empty or
absent means plyterm (below).

The script finds `gh`, `ply` and terminal programs on its `$PATH` plus
`/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, `~/.cargo/bin`, `/usr/bin` and
`/bin`, so they are found under a Dock launch too.

## Commands

### `:prs [-r|--review] [-a|--author] [--all-hosts] [-t|--tab]`

Your open pull requests from `gh search prs --state=open` (at most 100): those assigned to
you, or with `--review` those waiting for your review, or with `--author` those you opened.
They are listed newest first as `owner/repo#123 title` in a choice prompt; typing the
digits of one picks it, as in any choice prompt. The pick opens
as a pane in the stack of the current tab (`pane.open`, position `stack`), or with `-t` in
a new tab.

`--all-hosts` asks every host `gh auth status` reports a login for, and puts the host in
front of each row when there is more than one. Without it the host is `github.host`.

If `gh` is missing, or not logged in to the host, the statusbar says what to run: how
to install it (`brew install gh`), `gh auth login`, and for GitHub Enterprise the
`github.host` setting and `gh auth login --hostname HOST`.

### `:term`

Opens a terminal in your clone of the repository on the current page:
`https://<github.host>/<owner>/<repo>[/...]`, any page of it (tree, blob, issues, pull).

1. The clone is looked for under `repos.roots`, up to four directories deep. Hidden
   directories and `node_modules`, `target`, `vendor`, `build`, `dist` and `Library` are
   skipped. A directory is a clone when its `.git/config` names the repository as
   `origin`: `git@host:owner/repo.git`, `https://host/owner/repo(.git)`,
   `ssh://git@host[:port]/owner/repo.git`. Matching ignores case. The scan is kept for the
   session and done again when a repository is not found.
2. Without a clone, a yes/no prompt offers `gh repo clone owner/repo` into
   `repos.clone_root/<repo>`. If that directory already exists and is not a clone of the
   repository, nothing is cloned and the statusbar says so.
3. On a pull request page (`/pull/N`), a second yes/no prompt (default no) offers
   `gh pr checkout N` in the clone.
4. The terminal opens in the clone: `terminal.command`, or plyterm.

plyterm's CLI has no working-directory option, so `:term` names a plyterm session after
the repository and opens a window on it. That is `open -na Plyterm.app --args attach REPO`
when `Plyterm.app` is in `/Applications` or `~/Applications`, and `ply attach REPO` started
detached otherwise. If the session is new, `:term` waits for `ply ls` to list it (10 s at
most) and types `cd 'DIR'` into it with `ply send`. A session that already exists is only
attached. Its focused pane may be running something, so nothing is typed into it.

Errors (not a repository page on `github.host`, a failed clone or checkout, no `ply`) go
to the statusbar.

### `:jump [QUERY...]`

One list of every tab and pane in every window, then the bookmarks:

| Row | What | Picking it |
|---|---|---|
| `t3` | the third tab of the active window | focuses the tab (`tab.focus`) |
| `t3.2` | its second pane (listed for tabs with several panes) | focuses the pane (`pane.focus`) |
| `w2:t1` | the first tab of the window with id 2 | focuses the tab and raises its window |
| `b4` | the fourth bookmark, shown as `Folder/Sub/Title` | opens it in a new tab |

Each row also shows the tab's or pane's name or title, and its URL.

`:jump` asks with a text prompt whose `items` fill the completion panel. Typing filters the
list. The filter is Ermine's own, as for `gM`'s folders: case-insensitive, rows whose label
starts with the text come first, then rows whose label, title or URL contains it. `Tab`
moves through the rows and `Return` picks the selected one. `Return` with no row selected
takes the typed text: an exact label (`t3.2`), else the best fuzzy match over label, title
and URL. Fuzzy means each word of the text appears in that order, not necessarily adjacent,
so `work board` finds the bookmark `Work/Jira/Board`.

`:jump QUERY` skips the prompt and goes straight to the best match.

Quickmarks are not listed: RPC has no method that lists them.

## Bindings

The script binds `<Space>o` (`jump`), `<Space>p` (`prs`) and `<Space>T` (`term`) in
normal mode with `keys.bind` and `if_unbound`, so a key something else binds is left
alone. More keys, in `~/.ermine/config.toml`:

```toml
[bindings.normal]
"gP" = "prs --review"
```

The commands exist only while the script is connected, so a key pressed before it has
registered them says there is no such command. For the same reason
`ermine --check-config` lists these bindings as bindings to unknown commands.

## How it works

The script connects (`ERMINE_RPC_SOCKET`, else the socket for `ERMINE_DIR`) and registers
`prs`, `term` and `jump` with `command.register`. That connection then only serves
`command.invoke`. Each invocation is answered at once, with no messages, and runs on a
thread with a connection of its own. So `gh`, a clone or an open prompt never holds up the
next invocation, and the browser never waits on the script. What a command has to say goes
to the statusbar with `message.show`. Prompts are `prompt.ask` (`choice` for `:prs`,
`yesno` for `:term`, `text` with `items` for `:jump`). The rest is `tab.list`,
`tab.current`, `bookmark.list`, `tab.focus`, `pane.focus`, `tab.open` and `pane.open`.

The script exits when the browser closes the connection, i.e. when Ermine quits.

`ERMINE_EXTRAS_DRY_RUN=1` shows the clone, checkout and terminal commands in the statusbar
instead of running them.
