# No capital keybindings

Owner, 2026-10-12, on `<leader> D c`: "i dont like capital key binds.
they are a royal pain to run", then "that should be a general rule caps
key binds are just horrible".

## The rule

kludge never binds a shifted letter for anything it invents: a tab
command, a popup key, a leader chord. Lowercase letters, two-key
lowercase chords, F-keys. If the lowercase letter is taken, pick another
letter or make the key a chord; never reach for the capital.

What is **not** kludge's to rename: vim's own vocabulary inside a
`Buffer` or a viewer (`G`, `N`, `V`, `Y`, `U`, `W` `B` `E`, `J`, `P`,
`O`, `A`, `I`, `C`, `D`, `S`, `X`), the `G` = last row every list
answers, and a capital that is only a courtesy alias beside its
lowercase on the same arm (`y | Y`, `n | N`, `q | Q`).

Rule text lives in the root `CLAUDE.md` next to the no-Alt/Ctrl rule.

## The guard

`key_scan::no_capital_bindings` (kludge-core) reads every line of
`crates/*/src` (outside `kludge-buffer`) and fails on a `Char('A'..'Z')`
used as a key pattern (the same binding-vs-value test as
`no_bare_space_bindings`), except:

- a line that also binds the same letter in lowercase (alias pair);
- `Char('G')` (last row, every list);
- an `ALLOW` entry: `(file, line text, why)`, each of which must still
  match a line (`every_capital_allow_entry_still_matches_a_line`, the
  glyph guard's pattern), so the list only shrinks. `why` is `vim`
  (vocabulary in a viewer, stays) or `pending` (a remap this plan still
  owes; retired tab by tab below).

So a new capital fails the gate with `file:line: text`, and the old ones
are a visible, shrinking debt.

## Pass 1 - the editor (v4.4.0)

| Was | Now | Note |
|---|---|---|
| `<leader> D <x>` debug group | `<leader> d <x>` | the trigger; `leader_d_pending` already carries the name |
| `<leader> d` go to definition | `<leader> r d` | definition joins the lsp group |
| `<leader> r d` diagnostics list | `<leader> r l` | "list" |
| `<leader> N` previous pane | `<leader> b` | "back"; `<leader> S-Tab` stays |
| `<leader> P` profile picker | gone | `<leader> p` only, in every tab (`GlobalChord`, `GLOBAL_LEADER_TREE`, the editor trees) |
| `<leader> t S` ship through a PR | `<leader> t p` | "pr" |
| `<leader> t C` comment the file | `<leader> t f` | "file" |
| `<leader> r S` workspace symbols | `<leader> r w` | "workspace" |
| `<leader> g B` toggle line blame | `<leader> g l` | "line" |
| debug panel `T` previous thread | `[` (and `]` = `t`, next) | call-stack pane |
| explorer sidebar `R` refresh | `u` | "update"; the sidebar's `r` is rename (pass 2's `a r d y`), so not `r` |

Every string that names the old chord changes with it: the status
lines (`dap: ... S-F5 (or <leader> d s) stops it`, the `debug:` hint),
`help_sections`, the Here tables, the which-key titles (`Space d
debug`), the `keymaps` document comment in kludge-config, the guides
(`docs/guides/editor.md`, `keybindings.md`, `profiles.md`, `git.md`,
`coder.md`), `README.md`, root `CLAUDE.md`, and the crate `CLAUDE.md`s
(editor, core, tab-api, settings).

## Later passes - the inventory (owner to review the targets)

Counts are invented capitals per tab after the exemptions above, from
`grep -rn "Char('[A-Z]')" crates/*/src` on 2026-10-12. Proposed targets
are a first cut; a pass gets its own design before it is built.

| Tab / surface | Capitals today | First-cut targets |
|---|---|---|
| Git (`lib.rs`) | `B S L D O Z` focus a pane; `A` amend, `R` refresh, `M` submodules / resolve, `T` tags, `C` cherry-pick, `V` anchors a commit range in the Log (vim, stays), `Y`/`N` continue / abort an in-progress op, `U` `W` `P` `H` `I`, `J`/`K` in the preview | pane focus: `1`..`6` are tabs, so `<leader> b s l d o z`? or `g b` / `g s` ... chords (`g` as "go to pane"); `R` -> `r` where `r` is free, else `g r`; `Y`/`N` -> `y`/`n` while an op is in progress (nothing else is bound then); the rest one at a time |
| Git review | `A`pprove `R`equest `C`omment, `R` reload, `J`/`K`, `X` | `a r c` are list keys - check; reload `r`? |
| HTTP | `T` cycle tab back, `C`, `S` save, `A` new collection, `E` profiles, `I` import curl, `Y` copy URL, `M`, `H`/`L` side views, tree `N J K I X C R M`, cookies `D X`, response `C Y D`, runner `H L` | `H`/`L` beside `h`/`l` stay as aliases where both exist (3017, 3020); the rest need letters |
| Files | `R`efresh, `M`ark all, `D`elete, `X` permanent delete, `S`, `L` follow link, `E`, `I` inline edit, `O` open external, `Y` copy path, `O` (393) | `D` -> `d` is already delete? check; `M` -> `m a`?; `Y` -> `y p` ("yank path") |
| Notes | `G` graph, `T` trash, `I` import, `L` load embedder, `R`, `O` open external, `P` pin, `C` category filter, `E` export, popup `T`/`G` close | |
| DB view | `R` refresh, `D` drop, `C` compact, `M` | |
| Cloud | `A` adapt, `R` refresh, `D`, `P`, `Q` | |
| Settings | `A`, `Y` yank doc, `P` replace doc, `R` raw; env `Y P R` | |
| Profile grid (tab-api) | `V S I E C D` | shared by Settings and HTTP |
| Shell | process popup `K` kill, session switcher `R` | |

The vim-vocabulary lines (`G` last row, `V`/`Y`/`U` in viewers, `N`
search back, `y | Y` confirms) are not in the table and stay.

## Gate

The usual: `cargo test --workspace --no-fail-fast` (exit code), `cargo
build -p kludge-core`, `cargo check --no-default-features -p kludge-core
--tests`, zero warnings (dev + release), the glyph guard. Plus the new
guard itself: `no_capital_bindings` passes with the `ALLOW` list, and
`every_capital_allow_entry_still_matches_a_line` holds.
