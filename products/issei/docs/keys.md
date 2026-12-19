# issei keys

<!-- Generated from the key tables (src/tui/keys.rs and each view); `ISSEI_BLESS=1 cargo test --lib keys_md_is_current` rewrites it. -->

The same rows as `?` in the TUI and `issei keys`. The status bar shows the keys of where you are (`F2` pages them when they do not fit).

## Type

| Keys | |
|---|---|
| `a` | projects: add a project: browse to its repo |
| `e` | projects: a project's alias |
| `/` | projects: filter the projects as you type |
| `Enter` | projects: an app's field (on the app's fields) |
| `e` | env: a project's alias (on a project row) |
| `i, Enter` | env: the value under the cursor |
| `a` | env: a new key, blank in every env |
| `S` | env: one key across apps (grid or master) |
| `/` | env: filter the keys (grid or master) |
| `a` | run: a new run profile: its name, then its apps |
| `e` | run: rename the run profile |
| `/` | run: filter the running app's log |
| `a` | stories: add a story: its Jira key or issue URL |
| `n` | stories: a new story: a key for it |
| `e` | stories: the story text in place (Esc saves) |
| `i, Enter` | stories: write to the agent (agent pane) |
| `e, Enter` | settings: a setting |
| `/` | logs: filter issei's log |
| `/` | popup: filter the folders (browse) |
| `p` | popup: type a path (browse) |

## Shared

| Keys | |
|---|---|
| `?` | this help (type to filter) |
| `1-7` | go to tab 1-7 |
| `[, ]` | next / previous tab |
| `q, ctrl+c` | quit |
| `F2` | the status bar's next page of keys |
| `h/j/k/l` | move; h goes back, l goes in |
| `Left/Down/Up/Right` | move, as h/j/k/l |
| `g, Home` | top |
| `G, End` | bottom |
| `K, PgUp` | page up |
| `J, PgDn` | page down |
| `Esc` | back; closes a popup |

## projects › list

| Keys | |
|---|---|
| `l, Right, Enter` | the project's page: apps, debug setups, gitops, env |
| `/` | filter the projects as you type |
| `a` | add a project: browse to its repo |
| `o` | onboard: library, env file, GitHub, gitops |
| `e` | the project's alias |
| `d` | remove the project (asks first) |
| `r` | rescan the project (and read its gitops again) |

## projects › filter

| Keys | |
|---|---|
| `type` | filter the projects: every word must match |
| `Backspace` | delete the filter's last character |
| `Enter` | keep the filter, back to the list |
| `Esc` | clear the filter |

## projects › app

| Keys | |
|---|---|
| `Enter, e, l, Right` | the app's fields: kind, run, debug, venv, env policy |
| `Space` | turn the app on or off |
| `v` | service or task (a run profile waits for a task to finish) |
| `o` | onboard again: library, GitHub, gitops, debug setups |
| `r` | rescan the project (and read its gitops again) |
| `h, Left, Esc` | back to the projects list |

## projects › debug setup

| Keys | |
|---|---|
| `Enter` | onboard again: import or fold the launch configs |
| `o` | onboard again: library, GitHub, gitops, debug setups |
| `r` | rescan the project (and read its gitops again) |
| `h, Left, Esc` | back to the projects list |

## projects › gitops

| Keys | |
|---|---|
| `Enter` | read gitops again (your edits are kept) |
| `o` | onboard again: library, GitHub, gitops, debug setups |
| `r` | rescan the project (and read its gitops again) |
| `h, Left, Esc` | back to the projects list |

## projects › env

| Keys | |
|---|---|
| `Enter` | open this project in the env tab |
| `o` | onboard again: library, GitHub, gitops, debug setups |
| `r` | rescan the project (and read its gitops again) |
| `h, Left, Esc` | back to the projects list |

## projects › app fields

| Keys | |
|---|---|
| `Enter, e` | edit the field (on / off and role flip, native debug cycles) |
| `Space` | turn the app on or off |
| `r` | re-sync the app's keys from its sample file |
| `h, Left, Esc` | back to the project's page |

## run › profiles

| Keys | |
|---|---|
| `Enter` | start every app, in the profile's mode |
| `b` | debug every app (b = break) |
| `Space` | the next env (saved with it) |
| `m` | run, debug, test (saved with it) |
| `l, Right` | the profile's apps |
| `a` | a new profile: a name, then its apps |
| `e` | rename the profile |
| `d` | delete the profile (asks first) |
| `w` | write its apps' attach entries to .vscode/launch.json |
| `Tab, S-Tab` | the next section: profiles, apps, running |

## run › profile env

| Keys | |
|---|---|
| `Enter, Space` | the next env (saved with it) |
| `a` | add apps to the profile |
| `h, Left, Esc` | back to the profiles |
| `Tab, S-Tab` | the next section: profiles, apps, running |

## run › profile app

| Keys | |
|---|---|
| `Enter` | run this app alone |
| `b` | debug this app alone (b = break) |
| `a` | add apps to the profile |
| `d` | remove this app from the profile |
| `h, Left, Esc` | back to the profiles |
| `Tab, S-Tab` | the next section: profiles, apps, running |

## run › apps

| Keys | |
|---|---|
| `Enter` | run the app |
| `b` | debug the app (b = break: it starts under its debugger) |
| `Space` | the next env (the project's real ones) |
| `p` | the apps of another project |
| `B` | debug, waiting for your editor to attach first (VS Code: early breakpoints) |
| `t` | run its test command |
| `w` | write its attach entry to .vscode/launch.json |
| `Tab, S-Tab` | the next section: profiles, apps, running |

## run › running

| Keys | |
|---|---|
| `l, Right` | the selected app's log |
| `x` | stop every app of the run (asks first) |
| `r` | start the last run again |
| `/` | filter the log as you type |
| `y` | copy the log (pbcopy) |
| `w` | save the log to a file (logs/saved in the store) |
| `o` | your editor on the project being debugged |
| `c` | where each debugged app attaches |
| `C` | copy the VS Code attach config (launch.json entries) |
| `a` | every app's log merged, or the selected app's |
| `Tab, S-Tab` | the next section: profiles, apps, running |

## run › log

| Keys | |
|---|---|
| `h, Left` | back to the apps |
| `G, End` | follow the end of the log |
| `x` | stop every app of the run (asks first) |
| `r` | start the last run again |
| `/` | filter the log as you type |
| `y` | copy the log (pbcopy) |
| `w` | save the log to a file (logs/saved in the store) |
| `o` | your editor on the project being debugged |
| `c` | where each debugged app attaches |
| `C` | copy the VS Code attach config (launch.json entries) |
| `a` | every app's log merged, or the selected app's |
| `Tab, S-Tab` | the next section: profiles, apps, running |

## run › log filter

| Keys | |
|---|---|
| `type` | filter the log: lines holding it are shown |
| `Backspace` | delete the filter's last character |
| `Enter` | keep the filter |
| `Esc` | clear the filter |

## env › projects

| Keys | |
|---|---|
| `Enter` | the project's env grid |
| `l, Right` | the project's apps (on an open project, the grid) |
| `a` | add a project: browse to its repo |
| `e` | the project's alias |
| `d` | remove the project (asks first) |
| `o` | onboard: library, env file, GitHub, gitops |
| `r` | rescan the project (and read its gitops again) |
| `Space` | turn all the project's apps on or off |
| `Tab, S-Tab` | switch between this list and the grid |
| `m` | the master list: every key across projects |
| `!` | lint: the findings list |

## env › app row

| Keys | |
|---|---|
| `l, Right, Enter, e` | the app's env grid |
| `Space` | turn the app on or off |
| `h, Left` | back to the project row |
| `a` | add a project: browse to its repo |
| `r` | rescan the project (and read its gitops again) |
| `d` | say how an app goes: Space turns it off, d on the project row removes the project |
| `Tab, S-Tab` | switch between this list and the grid |
| `m` | the master list: every key across projects |
| `!` | lint: the findings list |

## env › grid

| Keys | |
|---|---|
| `i, Enter` | edit the value under the cursor |
| `/` | filter the keys as you type |
| `a` | a new key, blank in every env |
| `d` | delete the key (asks first) |
| `*` | show or mask secret values |
| `#` | mark the key secret or plain (every env) |
| `E` | this env in your editor (the editor command setting) |
| `I` | merge a file into this env |
| `S` | one key in one env across apps |
| `c` | copy an env column into another |
| `y` | keep the value to paste |
| `p` | paste the kept value here |
| `Esc` | clear the filter; with none, back to the projects list |
| `h, Left` | left; at the first column, back to the projects list |
| `Tab, S-Tab` | the projects list |
| `A` | all four envs in your editor |
| `r` | re-sync the keys from the apps' samples |
| `m` | the master list: every key across projects |
| `!` | lint: the findings list |

## env › store grid

| Keys | |
|---|---|
| `i, Enter` | edit the value under the cursor |
| `/` | filter the keys as you type |
| `a` | a new key, blank in every env |
| `d` | delete the key (asks first) |
| `*` | show or mask secret values |
| `#` | mark the key secret or plain (every env) |
| `E` | this env in your editor (the editor command setting) |
| `I` | merge a file into this env |
| `S` | one key in one env across apps |
| `c` | copy an env column into another |
| `y` | keep the value to paste |
| `p` | paste the kept value here |
| `Esc` | clear the filter; with none, back to the projects list |
| `h, Left` | left; at the first column, back to the projects list |
| `Tab, S-Tab` | the projects list |
| `t` | take gitops's value for a cell marked gitops differs |
| `r` | read gitops again (your edits are kept) |
| `R` | make plain every key secret only by the pre-5.0 rule (asks first) |
| `A, s` | say why there is no all-envs file for a gitops project |
| `m` | the master list: every key across projects |
| `!` | lint: the findings list |

## env › editing

| Keys | |
|---|---|
| `type` | type the value (Left / Right / Home / End move) |
| `Backspace` | delete the character before the cursor |
| `Enter` | save the value |
| `Esc` | cancel the edit |

## env › filter

| Keys | |
|---|---|
| `type` | filter the keys: the ones holding it are shown |
| `Backspace` | delete the filter's last character |
| `Enter` | keep the filter |
| `Esc` | clear the filter |

## env › master

| Keys | |
|---|---|
| `Enter` | each project's value of the key |
| `/` | filter the keys as you type |
| `S` | set the key in the column's env, across apps |
| `*` | show or mask secret values |
| `r` | rebuild the master list |
| `m, Esc` | back to the project face |
| `!` | lint: the findings list |
| `h/l, Left/Right` | the env column |

## env › master values

| Keys | |
|---|---|
| `Enter, l, Right` | open the cell in the project face |
| `*` | show or mask secret values |
| `h, Left, Esc` | back to the keys |
| `m` | the project face |
| `!` | lint: the findings list |

## env › master filter

| Keys | |
|---|---|
| `type` | filter the keys: every word must match |
| `Backspace` | delete the filter's last character |
| `Enter` | keep the filter |
| `Esc` | clear the filter |

## env › lint

| Keys | |
|---|---|
| `Enter` | open the finding's cell in the project face |
| `f` | cycle the kind of finding shown |
| `r` | run the checks again |
| `!, Esc` | back to the project face |
| `m` | the master list |

## stories › list

| Keys | |
|---|---|
| `l, Right, Enter` | the story's page |
| `a` | add a story: its Jira key or issue URL |
| `n` | a new story: a key for it |
| `d` | remove the story (asks first) |
| `r` | fetch the story again |
| `f` | ask Jira again for your open stories |
| `Tab, S-Tab` | the other pane: work, agent |

## stories › your Jira

| Keys | |
|---|---|
| `Enter, a` | add this Jira story |
| `l, Right` | what Jira says of it |
| `f` | ask Jira again for your open stories |
| `n` | a new story: a key for it |
| `d` | remove the selected stored story (asks first) |
| `r` | fetch the selected stored story again |
| `Tab, S-Tab` | the other pane: work, agent |

## stories › story

| Keys | |
|---|---|
| `s` | pick up: repos, questions, plan, agent |
| `p` | pick repos, or clone one by its git URL |
| `e` | edit the story text here (Esc saves) |
| `w` | write the plan, show it in the agent pane |
| `b` | kludge's Git tab on a repo: make branches there |
| `r` | fetch again (asks before replacing your edits) |
| `x` | mark the story done, or not |
| `h, Left, Esc` | back to the stories list |
| `Tab, S-Tab` | the other pane: work, agent |

## stories › story text

| Keys | |
|---|---|
| `type` | type the text |
| `Esc` | save the text, stop editing |
| `Enter` | a new line |
| `Backspace, Delete` | delete a character |
| `Left/Right/Up/Down, Home, End, PgUp, PgDn` | move |

## stories › agent

| Keys | |
|---|---|
| `i, Enter` | write to the agent (picks the story up first) |
| `s` | pick up the story, the next step, or start the agent |
| `y` | allow what the agent asks |
| `Y` | allow it always |
| `n` | reject what the agent asks |
| `c` | cancel the agent's turn |
| `x` | stop the agent (asks first) |
| `e` | edit the plan here (Esc saves) |
| `l, Right` | the plan pane |
| `h, Left, Esc` | back to the stories list |
| `Tab, S-Tab` | the other pane: work, agent |

## stories › agent plan

| Keys | |
|---|---|
| `i, Enter` | write to the agent (picks the story up first) |
| `s` | pick up the story, the next step, or start the agent |
| `y` | allow what the agent asks |
| `Y` | allow it always |
| `n` | reject what the agent asks |
| `c` | cancel the agent's turn |
| `x` | stop the agent (asks first) |
| `e` | edit the plan here (Esc saves) |
| `h, Left` | back to the chat |
| `Esc` | back to the stories list |
| `Tab, S-Tab` | the other pane: work, agent |

## stories › agent typing

| Keys | |
|---|---|
| `type` | a repo, a note or an answer; to the agent once it runs |
| `Enter` | send the line (an empty one moves on) |
| `Esc` | stop typing |
| `Backspace` | delete the character before the cursor |

## stories › plan text

| Keys | |
|---|---|
| `type` | type the text |
| `Esc` | save the text, stop editing |
| `Enter` | a new line |
| `Backspace, Delete` | delete a character |
| `Left/Right/Up/Down, Home, End, PgUp, PgDn` | move |

## settings › list

| Keys | |
|---|---|
| `e, Enter` | edit the setting (a yes / no one flips) |

## store › tables

| Keys | |
|---|---|
| `l, Right, Enter` | the table's rows |
| `r` | read the store again |

## store › rows

| Keys | |
|---|---|
| `Enter` | the row in full, every column |
| `h, Left, Esc` | back to the tables |
| `r` | read the store again |

## store › row

| Keys | |
|---|---|
| `Esc, Enter, q, h, Left` | close the row |
| `j/k, Down/Up, g/G, Home/End, J/K, PgDn/PgUp` | scroll |

## logs › log

| Keys | |
|---|---|
| `/` | filter the log as you type |
| `G, End` | follow the end of the log |
| `g, Home` | the first line (stops following) |
| `j/k, Down/Up, PgDn/PgUp` | scroll |

## logs › filter

| Keys | |
|---|---|
| `type` | type the filter: lines holding it are shown |
| `Backspace` | delete the filter's last character |
| `Enter` | keep the filter |
| `Esc` | clear the filter |

## popup › confirm

| Keys | |
|---|---|
| `y, Y` | yes |
| `n, N, Esc` | no |
| `Enter` | the highlighted answer |
| `Tab, S-Tab, h, l, Left, Right` | move the highlight between yes and no |

## popup › prompt

| Keys | |
|---|---|
| `type` | type the answer (Left / Right / Home / End move in it) |
| `Backspace` | delete the character before the cursor |
| `Enter` | use the answer |
| `Esc` | cancel: nothing changes |

## popup › pick some

| Keys | |
|---|---|
| `Space` | check or uncheck the row |
| `a` | check all, or none |
| `Enter` | use the checked rows |
| `Esc` | cancel: nothing changes |

## popup › pick one

| Keys | |
|---|---|
| `Enter, Space` | choose the row |
| `Esc` | cancel: nothing changes |

## popup › browse

| Keys | |
|---|---|
| `Enter` | add the selected repo (or go into the folder) |
| `.` | add this folder |
| `s` | the repos under here (again: the folder) |
| `l, Right` | into the folder |
| `h, Left, Backspace` | up a folder |
| `/` | filter the folders as you type |
| `p` | type a path |
| `-` | show or hide hidden folders |
| `~` | your home folder |
| `r` | read the folder again |
| `?` | these keys (the bar's `? keys`) |
| `Esc` | close |

## popup › pick a file

| Keys | |
|---|---|
| `Enter` | pick the file, or go into the folder |
| `l, Right` | into the folder |
| `h, Left, Backspace` | up a folder |
| `/` | filter the folders as you type |
| `p` | type a path |
| `-` | show or hide hidden folders |
| `~` | your home folder |
| `r` | read the folder again |
| `?` | these keys (the bar's `? keys`) |
| `Esc` | close |

## popup › browse filter

| Keys | |
|---|---|
| `type` | filter the folders: the ones holding it are shown |
| `Backspace` | delete the filter's last character |
| `Enter` | keep the filter |
| `Esc` | clear the filter |

## popup › onboard apps

| Keys | |
|---|---|
| `Enter` | next: is it a library? |
| `Space` | turn the app (or launch config) on or off |
| `v` | service or task |
| `Esc` | discard the onboarding |
| `j/k, Down/Up` | move |

## popup › onboard library

| Keys | |
|---|---|
| `y, Y` | a library: store it now |
| `n, N, Enter` | it runs: next |
| `Esc` | the step before |

## popup › onboard env file

| Keys | |
|---|---|
| `Enter` | use the file, next |
| `Up, Down` | pick a file (Home / End: the first / last) |
| `type` | filter the files, or type a path |
| `Esc` | the step before |

## popup › onboard GitHub

| Keys | |
|---|---|
| `Enter` | use the GitHub repo, next |
| `type` | the GitHub repo (read from the git config) |
| `Esc` | the step before |

## popup › onboard gitops

| Keys | |
|---|---|
| `Enter` | onboard (empty: no gitops for now) |
| `type` | the gitops folder, repo or URL |
| `Esc` | the step before |

## popup › onboard looking

| Keys | |
|---|---|
| `Esc` | stop waiting (the field stays) |

## popup › onboard pick

| Keys | |
|---|---|
| `Enter` | use the folder picked |
| `Up, Down` | pick a folder |
| `type` | filter the folders |
| `Esc` | back to the field |

## popup › help

| Keys | |
|---|---|
| `Left, Right, Tab, S-Tab` | the previous / next topic |
| `Up, Down` | the previous / next key |
| `PgUp, PgDn, Home, End` | a page up / down, the first / last key |
| `type` | filter every topic: every word must match |
| `Backspace` | delete the filter's last character |
| `Esc` | clear the filter; with none, close |
| `Enter, ?` | close (with no filter typed) |
