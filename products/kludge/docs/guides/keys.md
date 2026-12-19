# kludge keys

Every key kludge has, in one place: the global keys, the leader chords, the workspace search modal and each tab's keys, pane by pane, in the default tab order. In the app, `?` opens the same tables on the keys of the pane you are in; from a shell, `kludge keys <what it does>` searches them (see [Finding keys and help](help.md)).

This file is generated from the code's key tables: do not edit it. After a key change, `KLUDGE_BLESS=1 cargo test -p kludge-core --bin kludge keys_md_is_current` rewrites it.

## Global
### Global
- `? / F1` - Toggle this help (F1 works from inside an editor buffer too)
- `<leader> ?` - Toggle this help (the chord the editor also answers)
- `~` - Toggle system / process popup
- `q` - Quit: asks first - y / q ends this session (quits with --standalone), Esc or any other key stays; [ui] confirm_quit = false skips it
- `i / <leader> i` - Focus chat input (the chord works in every tab, a buffer included)
- `Space` - The leader, in every tab - no tab binds a bare Space; toggles are t / m / Enter
- `Esc` - Leave the chat input (the chat stays shown), or hide a focused terminal (its shell keeps running) - the keys go back to the tab
- `<leader> c` - Cycle chat: collapsed -> normal -> maximized, focusing its input when shown (Esc gives the keys back); also `\` where the tab is not typing
- `<leader> s` - Show the inline terminal (started on first use) and give it the keys; Esc hides it again, its shell kept (also `` ` `` where the tab is not typing)
- `!` - Suspend to $SHELL (exit shell to return)
- `Tab / S-Tab` - Cycle tabs
- `1..9 / <leader> 1..9` - Jump to tab N (leave an input-capturing tab with Esc first)
- `<leader> <leader> e / g / h / c / n / s / f` - Bring a tab forward by letter: editor / git / http / cloud / notes / settings / files (built on first visit; the second leader shows the letters)
- `<leader> <leader> q` - Quit, from every tab (an editor buffer too): the q confirm, naming unsaved buffers; in an edit session (kludge <file>) it is :qa - refused while a buffer is dirty
- `<leader> <leader> <leader>` - Session switcher: the server's sessions; Enter moves this terminal to one (also F4 > Switch session..., keymap session.switch)
- `F4` - Open the cross-app command palette (from every tab, an input-capturing one included)
- `<leader> f / F3` - Workspace search - Files mode (F3 from every tab, an input-capturing one included)
- `<leader> /` - Workspace search - Text (grep) mode
- `<leader> p` - Profile picker: @ marks this session's app profile; Enter sets it (also F4 > Set app profile...)
### Leader chords (every tab)
- `<leader> ?` - keybinding help
- `<leader> /` - search text
- `<leader> 1-9` - jump to tab
- `<leader> c` - cycle chat
- `<leader> f` - search files
- `<leader> i` - focus chat
- `<leader> p` - profile picker
- `<leader> s` - cycle terminal
- `<leader> <leader>` - The tab group: a tab's letter, q to quit, the leader again for the session switcher
### Tab group (<leader> <leader>)
- `<leader> <leader> c` - Jump to the Cloud tab: bring it forward (built on first visit)
- `<leader> <leader> e` - Jump to the Editor tab: bring it forward (built on first visit)
- `<leader> <leader> f` - Jump to the Files tab: bring it forward (built on first visit)
- `<leader> <leader> g` - Jump to the Git tab: bring it forward (built on first visit)
- `<leader> <leader> h` - Jump to the HTTP tab: bring it forward (built on first visit)
- `<leader> <leader> n` - Jump to the Notes tab: bring it forward (built on first visit)
- `<leader> <leader> s` - Jump to the Settings tab: bring it forward (built on first visit)
- `<leader> <leader> q` - quit
- `<leader> <leader> <leader>` - Session switcher
### A chord pending (which-key sheet)
- `a chord key` - Run the chord; pause after the prefix and the which-key sheet lists the keys from here ([editor] which_key_delay_ms, 300 ms; 0 opens it at once)
- `Esc` - Cancel the pending chord; nothing reaches the tab
- `Backspace` - Back one level of the chord (from the tab group to the leader's level); at the first level it cancels
- `Right / Left` - The sheet is one line: when a level has more keys than fit it says ... 1/3 and Right / Left show the next / previous page (only while the sheet is up and has pages; otherwise the keys go on as before)
- `other key` - Not a chord: the leader is replayed to the tab and the key goes to the tab too, never to a shell key
- `F4 > keys` - Pin the which-key sheet for the current level (keymap which_key.pin); again closes it
### Workspace search
- `<leader> f / F3` - Open the modal in Files mode (F3 from every tab, an input-capturing one included)
- `<leader> /` - Open the modal in Text (grep) mode
- `S-Tab` - The previous mode (Tab is the next), keeping the query
- `? (in the modal)` - Typed into the query: F1 is the help in the modal
### Workspace search - Files
- `type` - Fuzzy-match the paths under the root (gitignore-aware); every printable key is query text
- `in: t: g: !g:` - Filter tokens in the query: in:src/ (path prefix), t:py (file type), g:*.rs (include glob), !g:*_test.py (exclude glob); they override the F7 form
- `F6` - Search another folder: an absolute path, ~/x, or relative to the root (..); Up / Down walk the recent roots
- `F7` - Filter form: types, include globs, exclude globs, path prefix (kept for the session)
- `Up / Down` - Move the selection (PgUp / PgDn by ten)
- `S-Up / S-Down` - Scroll the preview
- `Enter` - Open the selected file in the Editor
- `Tab` - Cycle Files | Text | Vector | RAG | Ask, keeping the query
- `F1` - This help, on the current mode's keys
- `Esc` - Close the modal
### Workspace search - Text
- `type` - Grep the files under the root: a regex, or a literal when it isn't one (runs as you pause)
- `in: t: g: !g:` - Filter tokens in the query: in:src/ (path prefix), t:py (file type), g:*.rs (include glob), !g:*_test.py (exclude glob); they override the F7 form
- `F6` - Search another folder: an absolute path, ~/x, or relative to the root (..); Up / Down walk the recent roots
- `F7` - Filter form: types, include globs, exclude globs, path prefix (kept for the session)
- `F2` - Replace across the hits: type the replacement ($1 groups), Enter reviews, t excludes / includes a hit, Enter applies in the Editor, Esc steps back
- `Up / Down` - Move the selection (PgUp / PgDn by ten)
- `S-Up / S-Down` - Scroll the preview
- `Enter` - Open the hit in the Editor at its line
- `Tab` - Cycle Files | Text | Vector | RAG | Ask, keeping the query
- `F1` - This help, on the current mode's keys
- `Esc` - Close the modal
### Workspace search - Vector
- `type` - What to look for, by meaning: every indexed root's chunks and every note, nearest first (3+ characters; it runs as you pause)
- `Up / Down` - Move through the rows
- `Enter` - A code row: the file at the chunk's line in the Editor; a note row: that note in the Notes tab
- `S-Up / S-Down` - Scroll the preview
- `i` - When it says nothing is indexed yet: index the root, then re-run
- `F7` - Filter form: types, include globs, exclude globs, path prefix (narrows the code rows)
- `Tab` - Cycle Files | Text | Vector | RAG | Ask, keeping the query
- `F1` - This help, on the current mode's keys
- `Esc` - Close the modal
### Workspace search - RAG
- `Down / Up` - Move from the query into the rows (until then every printable key is query text); j / k move by section there
- `Enter` - Open the selected chunk / the first definition at its line, or a hub's manifest (else its first entry point), in the Editor; a note says it opens in the Notes tab
- `w` - Rows, on a chunk or the definitions: close and run !why <repo>:<path>#<symbol> in the chat (what the editor's <leader> t w runs)
- `d` - Rows: close and run !design <query> in the chat
- `F2` - Close and queue the packed sections as context for your next chat turn
- `= / -` - Rows: raise / lower the token budget by 500 (floor 500; for this open only) and re-pack
- `i` - When it says 'no index for <root>': index the root, then re-run
- `F6` - Search another folder
- `F7` - Filter form: types, include globs, exclude globs, path prefix (narrows the chunks)
- `Tab` - Cycle Files | Text | Vector | RAG | Ask, keeping the query
- `F1` - This help, on the current mode's keys
- `Esc` - From the rows back to the query; from the query close the modal
### Workspace search - Ask
- `type` - The question; filter tokens (in: t: g: !g:) narrow the sources and are not asked
- `Enter` - Ask it: the code graph's neighbourhood of the question, packed, to [search] ask_agent (else the default agent); again with the same question opens the selected source
- `F2` - Once the answer is done: close and queue the question, the answer and its sources as context for your next chat turn
- `F6` - Search another folder: an absolute path, ~/x, or relative to the root (..); Up / Down walk the recent roots
- `F7` - Filter form: types, include globs, exclude globs, path prefix (narrows the sources)
- `i` - When it says 'no index for <root>': index the root, then ask again
- `Up / Down` - Move through the sources
- `S-Up / S-Down` - Scroll the preview
- `Tab` - Cycle Files | Text | Vector | RAG | Ask, keeping the query
- `F1` - This help, on the current mode's keys
- `Esc` - Close the modal (an answer still coming is cancelled)
### Command palette (F4)
- `type` - Filter the entries - app actions, Tab N, every chat !command; every printable key is filter text, j and k included
- `Up / Down` - Move the selection
- `PgUp / PgDn` - Move the selection ten rows
- `Home / End` - The first / last entry
- `Backspace` - Delete the filter's last character
- `Enter` - Run the selected entry; a !command is put in the chat input for you to finish and send
- `Esc` - Close the palette
- `(End this session) Enter / y` - Confirm End this session: it closes for good, not just detached
- `(End this session) Esc / n` - Keep the session; other keys wait for an answer
### Key help (?)
- `j / k | Up / Down` - Move through the keys
- `h / l | Left / Right | Tab / S-Tab` - Previous / next category (drops a kept search)
- `g / G | Home / End` - The first / last key
- `PgUp / PgDn` - Move ten rows
- `/` - Fuzzy-search every binding, Here included, matched characters highlighted; with the embedder loaded, ~related rows follow
- `(search) Enter` - Keep the hits and browse them with j / k
- `(search) Esc` - Clear the search and go back to browsing
- `(search) Up / Down | PgUp / PgDn` - Move through the hits while typing (j and k are search text)
- `(search) Backspace` - Delete the query's last character
- `Esc` - Clear a kept search, else close
- `q / ?` - Close
### Session switcher
- `Enter` - Move this terminal to the selected detached session; the one you leave keeps running detached (this session: closes; an attached one: refused)
- `Esc / q` - Close
- `j / k | Up / Down` - Select a session (id, tab in front, cwd, attached / detached, age); wraps around
- `n` - Start a new session in this session's directory and move to it
- `d` - End the selected detached session for good: asks y, any other key keeps it
- `g / G | Home / End` - The first / last session
- `R` - Re-read the list
- `? / F1` - This list, over the switcher; Esc gives the switcher back
### Profile picker (<leader> p)
- `Enter` - Use the selected profile (the app profile, or the HTTP tab's pin from F4 > Set HTTP profile...)
- `Esc / q` - Close without picking
- `j / k | Up / Down` - Select a profile (@ marks this session's app profile)
- `g / G | Home / End` - The first / last profile
- `? / F1` - This list, over the picker; Esc gives the picker back
### System popup (~)
- `j / k | Up / Down` - Select a process
- `/` - Filter the processes by name, pid or command: type, Backspace edits, Enter or Esc stops typing (the filter stays)
- `K` - Send SIGTERM to the selected process: asks y, any other key cancels
- `g` - Switch the sparkline between CPU and memory
- `~ / Esc` - Close the popup
### Chat (when focused)
- `Enter` - Send the line: a !command runs (see Chat commands), anything else goes to the agent the router picks
- `Esc` - Leave the chat input; the chat stays shown and keeps what you typed
- `Up / Down` - Scroll the transcript a line
- `PgUp / PgDn` - Scroll the transcript a page
- `Home` - The top of the transcript (stops following new lines)
- `End` - Follow the newest lines again
- `Backspace` - Delete the input's last character
- `@ (empty input)` - Open the @ picker: the next key acts (p, x, @, ?)
- `paste` - Pasted text goes into the input, newlines kept
### Chat - @ picker
- `p` - Attach a system / process snapshot to your next turn
- `x` - Clear the queued attachments (as !detach)
- `@` - Toggle sticky attachments: they stay queued across turns until cleared
- `?` - Show the picker's keys in the transcript
### Chat - answering a confirm
- `(!apply) y / Enter` - Run this step of the plan
- `(!apply) n` - Skip this step
- `(!apply) a` - Run this step and every remaining one without asking (as !apply --yolo)
- `(!apply) q` - Stop the apply: no further step runs (other keys are ignored until it ends)
- `(!agent plan) y / Enter` - Run the coder's plan, step by step
- `(!agent plan) n / q` - Abort the coder run
- `(!design) y` - Send the question with the context whose counts are shown; after the answer, y again saves it as a decision note; any other key cancels
### Chat commands (!)
- `!help` - List the chat commands and the transcript's keys
- `!agents` - List the configured agents and this session's state
- `!route <name|auto>` - Send every turn to agent <name>; !route auto unpins it (the router decides again)
- `!<agent> [model|@model-id] <prompt>` - Send this one prompt to the configured agent <agent>, optionally with one of its models (an alias from its models, or @ and a literal model id)
- `!broadcast` - Toggle: the next prompt goes to every matching agent, merged by the broadcast strategy
- `!strategy [first-good|vote|none|auto]` - Show or set how a broadcast's answers are merged; auto goes back to [chat] broadcast_strategy
- `!attach <path>` - Queue a file as context for your next turn
- `!file <path[:start[-end]]>` - Read a file, or a line range of it, into your next turn's context
- `!grep <pattern>` - Run rg (else grep) in this session's directory; the output is queued as context
- `!sh <cmd>` - Run sh -c <cmd> in this session's directory; the output is queued as context
- `!detach` - Clear the queued attachments (also @x)
- `!ctx` - Show what your next turn would carry from the active tab
- `!apply [--yolo]` - Execute the last plan an agent gave, a step at a time (y / Enter runs a step, n skips it, a runs the rest, q aborts); --yolo runs every step without asking
- `!agent [--dry] <task>` - The coder loop: plan, generate each step, then an !apply-style confirm and run; --dry shows the run's setup with no agent call
- `!skip [n...]` - While a plan waits for its confirm: skip steps n... (no number: list the skipped ones)
- `!unskip [n...|all]` - While a plan waits for its confirm: run steps n... (or all) again
- `!runs` - List the saved coder runs, newest first
- `!run <id>` - Show one saved coder run in full
- `!resume [id]` - Resume a coder run that did not finish (default: the newest)
- `!plan-deps` - Show the current plan's step-dependency groups (also !plandeps)
- `!ship <path...>|--modified|--staged|--since <ref>|--last <n> [--commit|--pr]` - Run the test and format pass over the files (paths, or a git range, at most 20); --commit / --pr hand them to the Git tab's pipeline
- `!index [path|--all] [--reset]` - Index a root (default: this session's directory) or every root (--all: the indexed ones and [coder.index] roots); --reset empties the index first
- `!search <query>` - Hybrid search of the code index (vectors, full text, the symbol names in the query); text matches only when the embedder fails
- `!design <question>` - The code graph around the question, cut cheapest first to [chat] design_budget_tokens: the counts first, y sends it to the agent, then y saves the answer as a decision note
- `!why <symbol|path|repo:path#qualname> [--explain]` - The decisions, notes, uses and commits behind a symbol or file; --explain asks the agent to explain them
- `!tree` - Show the directory map the last !index captured
- `!rules [reload]` - List the merged rules and lints (reload re-reads them first)
- `!lint <path>` - Run the [[lints]] rules over one file
- `!usage` - Token totals per agent this session (also !cost)
- `!cancel` - Cancel the turn every live agent session is running
- `!reset [all]` - Drop the current agent's session (all: every agent's); the next turn starts fresh
- `!reload` - Re-read the config documents
- `!clear` - Clear the transcript on screen (the agents' sessions stay live)
- `!save <name>` - Save the transcript by name in the store
- `!load <name>` - Append a saved transcript to the chat
- `!transcripts` - List the saved transcripts
### Terminal (when focused)
- `Esc` - Hide the terminal and give the keys back; its shell keeps running, and <leader> s or ` shows it again as it was
- `any other key` - Goes to the shell - ` and Space included, and the shell's own Ctrl keys
- `paste` - Pasted text goes to the shell (bracketed when the program in it asked)

## Editor
### Editor - normal mode
- `i / a / o` - Insert mode before / after the cursor, on a new line below (I / A / O: at the line's start / end, on a new line above)
- `v / V / <leader> v` - Visual mode: characters / lines / a block
- `:w / :q / :wq` - Write the buffer / close it (refused while it has unsaved edits) / both (:x too). Closing the last file of an edit session (kludge <file>) ends it
- `u / U` - Undo / redo (U is redo)
- `/ ? n N` - Search forward / backward; next / previous hit (smart case: /port finds PORT, /Port only Port)
- `dd / yy / p / P` - Delete / yank the line; put after / before the cursor (below / above for whole lines). The register is the system clipboard
- `Tab / S-Tab` - Show the next / previous buffer in this pane (<leader> Tab cycles the panes)
- `<leader> ,` - Buffer picker: the open buffers, last used first (type to filter, Enter switches)
- `<leader> f / <leader> /` - The workspace search modal: Files (fuzzy path) / Text (grep)
- `<leader> e` - Show / hide the file explorer sidebar (it gets the keys): the project's tree, open down to the file you are in, the cursor on it
- `:` - An ex command: :e <path> opens a file, :vsp splits, :grep searches
- `ZZ / ZQ` - Write and close the buffer / close it, dropping unsaved edits
- `<leader> ? / F1 / :help` - This help (a bare ? searches backward in a buffer)
- `F4` - The command palette (works in insert mode too)
### Editor - insert mode
- `Esc` - Back to normal mode
- `type` - Text goes into the buffer; the language server's completion list pops up as you type
- `( [ { " ' `` - Auto-pairs ([editor] auto_pairs): the closer goes in too; typing it steps over it, Backspace in an empty pair removes both; ' stays alone after a letter and in Rust; Markdown pairs backticks only
- `Enter` - A new line, auto-indented ([editor] auto_indent): the indent is copied, one more after { ( [ (: in Python / YAML); Enter between {} makes three lines. o / O indent the same way
- `( / ,` - In a call: the function's signature from the language server, above the cursor
- `Tab / S-Tab` - In a snippet a completion inserted: the next / previous placeholder (typing replaces it; $0 or Esc ends the snippet)
- `PgUp / PgDn` - Page up / down
- `F4` - The command palette
- `F1` - This help (a bare ? is text here)
### Editor - completion list
- `Tab / Down` - Select the next item (wraps)
- `S-Tab / Up` - Select the previous item (wraps)
- `Enter` - Insert the selected item (a snippet's first placeholder is selected)
- `Esc` - Close the list and stay in insert mode (a second Esc leaves it)
### Editor - visual mode
- `h j k l w b` - Extend the selection with any motion
- `y` - Yank the selection (the system clipboard)
- `d / x` - Delete the selection
- `c` - Delete the selection and insert
- `> / <` - Indent / outdent the selected lines
- `= / gq` - Reindent the selected lines / reflow them to [editor] textwidth
- `gc` - Toggle comments on the selected lines
- `u / U / ~` - Lowercase / uppercase / toggle the case of the selection (gu / gU / g~ too)
- `S{char}` - Surround the selection: S" S) St<div>
- `iw / i( / a{ ...` - Select a text object - a word, a bracket pair, quotes, a tag (it / at), an argument (ia / aa); i takes its inside, a the surroundings too
- `:` - An ex command over the selection (:'<,'>s/a/b/)
- `<leader> t a` - Queue the selection as context for the next chat turn
- `<leader> t t` - Paste the selection into the inline terminal
- `<leader> t c` - The agent writes doc comments for the selection (a diff popup: y applies, n discards)
- `Esc` - Back to normal mode
### Editor - visual block
- `h j k l w b` - Grow the rectangle with any motion
- `$` - Extend every row to its end
- `I / A` - Insert before / append after the block on every row (Esc applies)
- `d / x` - Delete the rectangle
- `c` - Delete the rectangle and insert on every row
- `y` - Yank the rectangle (one line per row)
- `o` - Swap the cursor and the anchor
- `Esc` - Back to normal mode
### Editor - search prompt
- `type` - The search pattern
- `Enter` - Jump to the first hit (n / N then walk them)
- `Esc` - Back to normal mode
### Editor - command line
- `type` - An ex command: :e <path>, :enew, :vsp, :grep <pat>, :wa, :qa, :wsave <name>, :tab N, :set <option>
- `Enter` - Run it
- `Backspace` - Delete a character (on an empty line: close it)
- `Esc` - Back without running
### Editor - buffers
- `:e <path>` - Open a file, or show it when it is open already (a missing file is created on :w)
- `:e / :e!` - Reload the file from disk: :e only while the buffer is clean, :e! drops unsaved edits. A clean buffer reloads by itself when the file changes on disk
- `:enew / :new` - A new empty unnamed scratch buffer (:w <path> saves it)
- `:w <path> / :saveas <path>` - Write the buffer to <path>; the buffer takes that name
- `:bn / :bp` - Next / previous buffer in this pane (as Tab / S-Tab)
- `:b <n> / :b <name>` - Show buffer n in this pane - numbered from 0, as the buffer bar shows them - or the first whose path contains <name>
- `:bd / :bd!` - Close the buffer, as :q (the pane stays, showing the next one) / discarding unsaved edits, as :q!
- `:bdl / :bdr / :bdo` - Close the buffers left / right of this one / every other one (! discards unsaved edits)
- `:wa / :wall` - Write every changed file buffer, shown in a pane or not (scratch buffers are skipped)
- `:wqa / :xa` - Write every changed file buffer, then close them all - nothing closes when a write fails or a changed scratch buffer is open
- `:qa / :qa!` - Close every buffer (refused while one has unsaved edits) / discard them all. In an edit session this ends it
- `:open` - Save the file and open it in $EDITOR, closing the buffer here
- `:where / :pwd` - Show the project root, the marker that chose it (.git, .kludge ...) and the workspace
- `:Lex [path]` - Show / hide the explorer sidebar; with <path>, rooted there (the file you are in revealed when it is under it)
- `<leader> r m` - This project's recent files (the last 50, kept with the workspace) in a picker
### Editor - splits
- `:vsp [path] / :sp [path]` - Split the pane left / right (vertical) or top / bottom, with <path> or this buffer in the new pane
- `:close / :close!` - Close the pane; its buffer stays in the list (:b n brings it back)
- `:only` - Close every pane but this one
- `<leader> h/j/k/l` - Focus the pane in that direction (<leader> h from the leftmost pane: the explorer; <leader> l from the rightmost: the markdown preview)
- `<leader> n / b` - Focus the next / previous pane (<leader> Tab / <leader> S-Tab too; works while one is maximized)
- `S-Left / S-Right / S-Up / S-Down` - Move the nearest divider that way by 5%
- `<leader> z` - Maximize the pane / back
### Editor - folding
- `za` - Toggle the innermost fold at the cursor
- `zo / zc` - Open / close it (zc outside any fold says so)
- `zR / zM` - Open every fold / close every fold
- `zj / zk` - Next / previous fold header, open or closed (one hop per fold after zM)
- `zJ / zK` - Next / previous closed fold header
- `zv` - Open the folds around the cursor
- `]z / [z` - Last line / header of the open fold around the cursor
- `zz / zt / zb` - Scroll the cursor line to the centre / top / bottom
- `j / k` - A closed fold counts as one line (3j too). Landing inside one - a search hit, :N, go to definition, a debugger stop - opens it, and so does an edit on it. The + / - marks left of the line numbers are [editor] fold_gutter; the modeline's fold: says where folds come from (lsp, indent, md)
### Vim - counts, find, WORD, screen
- `{n} before a command` - Repeat it: 5j 3w 2dd 4x 3>>; one u undoes it
- `{n}G / {n}gg / :{n}` - Go to line n (G alone: the last line, gg: the first)
- `f / t {c}` - To / just before the next c on the line
- `F / T {c}` - The same, backwards
- `; / ,` - Repeat the last find / in reverse
- `W / B / E` - WORD motions (whitespace-separated)
- `ge / gE` - Back to the end of the previous word / WORD
- `gj / gk` - Down / up one screen row of a wrapped line (what j / k do while wrap is on)
- `^` - First non-blank character of the line
- `H / M / L` - Top / middle / bottom line of the screen
- `PgUp / PgDn` - Page up / down
### Vim - operators and text objects
- `d / c / y {motion}` - Delete / change / yank over a motion: dw de db d$ d0 dG dgg dj dk dt) cf,
- `cc / 3dd / 2yy` - Whole lines, with a count
- `C / s / S / Y / D / x` - c$ / cl / cc / yy / d$ / delete the character
- `i... / a...` - Inside / around: `w` `W` `"` `'` `` ` `` `(` `b` `{` `B` `[` `<` - `diw` `ci"` `da(`, and in visual mode
- `ip / ap` - Paragraph (around: with the blank lines after it) - dip vap gcip
- `it / at` - The HTML / XML element at the cursor, innermost first (it: its content, at: with the tags) - cit dat 2it
- `ia / aa` - A function argument (around: with its comma) - daa cia
- `> / < {motion}` - Indent / outdent lines: >> << 3>>, visual > <
### Vim - repeat, search word, small edits
- `.` - Repeat the last change, inserted text included (3. overrides the count)
- `* / #` - Search the word under the cursor forward / backward; n / N continue
- `r{c}` - Replace the character under the cursor (3rx replaces three)
- `~` - Toggle case and step right (3~)
- `gu / gU / g~ {motion}` - Lowercase / uppercase / toggle case over a motion or object (gUiw, gu3w); guu gUU g~~ the line (3gUU)
- `J / gJ` - Join lines with / without a space
### Vim - comment, surround, substitute
- `gcc` - Toggle the line's comment (3gcc three lines)
- `gc{motion}` - Toggle comments over a motion / object: gc3j gcip gcG
- `ys{motion}{char}` - Surround: ysiw) -> (word), ysiw( -> ( word ), ysiwt then a tag (em>)
- `yss{char}` - Surround the whole line
- `cs{old}{new}` - Change the surrounding pair: cs"', cs)], cst<p>
- `ds{char}` - Delete the surrounding pair: ds( ds" dst
- `:s/pat/rep/[gci]` - Substitute on the line; :%s the file, :'<,'>s the selection, :N,Ms lines. Rust regex; & and \1 in rep. The c flag asks per match: y yes, n no, a all the rest, q quit, l this one and quit
### Vim - registers, macros, marks, jumps
- `"{a-z}` - Use a named register for the next yank / delete / put ("ayy "ap)
- `"{A-Z}` - Append to the register ("Ayy)
- `"0` - The last yank (a delete doesn't touch it)
- `"_` - Delete without touching the clipboard
- `"+ / "*` - The system clipboard (also the default register)
- `:reg` - List the registers
- `q{a-z} ... q` - Record a macro (the modeline says recording @a)
- `@{a-z} / @@` - Replay it (3@a), or the last one again
- `m{a-z}` - Set a buffer mark
- `m{A-Z}` - Set a global mark (file + position, kept in the workspace)
- `'{x} / `{x}` - Jump to the mark's line / exact position
- `'' / ``` - Back to where the last jump started
- `<leader> [ / <leader> ]` - Back / forward through the jump list (G gg / n * % ]d :N, go to definition, references)
### Vim - reselect, changes, reindent, line commands
- `gv` - Reselect the last visual selection
- `gi` - Insert where insert mode was last left
- `g; / g,` - Older / newer change (the changelist, 100 entries)
- `%` - On a quote: the string's other quote; else the matching bracket; {n}% to n percent of the file
- `<leader> = / <leader> -` - Add / subtract 1 to the number at or after the cursor (decimal, -n, 0x hex, 0b binary); 5 <leader> = adds 5
- `={motion} / ==` - Reindent by the buffer's rules (=ip, gg=G, 3==); one undo step
- `gq{motion} / gqq` - Reflow to [editor] textwidth (80), keeping indent and comment leaders (gqip)
- `:g/pat/cmd / :v` - On matching / other lines: d, s/a/b/, norm keys (one undo)
- `:norm[al] {keys}` - Run keys on each line of the range (:%norm A;)
- `:sort[!] [u] [n] [i]` - Sort the range (the whole file by default): reverse, unique, numeric, ignore case
### Editor - LSP
- `gd / <leader> r d` - Go to definition; when the server has none (or no server runs: Groovy, shell, a missing pyright) this file's declarations, then the code index - the status line says which and why
- `gD` - Go to declaration (the definition on a server without declarations)
- `gy / <leader> r t` - Go to the type definition
- `<leader> r i` - Implementations: one jumps, several open the picker
- `gr / <leader> r r` - References in a picker (type to filter, Enter jumps)
- `K` - The type / docs at the cursor in a popup; the next key closes it
- `<leader> a` - The language server's code actions at the cursor, in a popup
- `<leader> r n` - Rename the symbol in every file (a prompt, prefilled)
- `<leader> r f` - Format the buffer ([editor] format_on_save does it after :w)
- `<leader> r s` - This file's symbols (an outline) in a picker
- `<leader> r w` - Workspace symbols matching the word under the cursor
- `gf` - Open the file named under the cursor (beside this file, then in the project); path:line[:col] lands there
- `gx` - Open the URL under the cursor in the OS opener (open / xdg-open)
### Editor - LSP extras, snippets, diagnostics
- `]d / [d` - Next / previous diagnostic in the buffer, wrapping
- `gl / <leader> r e` - Every diagnostic on the line, in full, in a popup
- `<leader> r l` - The diagnostics of every open buffer in a picker; Enter jumps
- `<leader> r v` - Show / hide the line's first diagnostic after it ([editor] diagnostic_text)
- `<leader> r h` - Show / hide inlay hints (: Type, name:), dim after the line ([editor] inlay_hints)
- `:set lsp` - A file over [editor] large_file_kb opens plain: this turns the language server, syntax colours and the rest back on
### Editor - git in the editor
- `]c / [c` - Next / previous git hunk, wrapping. The gutter's + ~ _ mark lines added, changed and deleted below, against the index, unsaved edits included ([editor] git_signs)
- `<leader> g s` - Stage the hunk under the cursor
- `<leader> g r` - Reset the hunk to the index (asks y / n; one undo step)
- `<leader> g p` - The hunk in a popup (a read-only viewer)
- `<leader> g b` - Blame the line on the status line: author  date  summary  sha
- `<leader> g l` - Show / hide the cursor line's blame as dim text after the line
### Editor - agent and selection
- `<leader> t c` - The agent writes doc comments for the function / type at the cursor (in visual mode: the selection); a diff popup: y applies, n discards
- `<leader> t f` - The same for every undocumented public item in the file
### Editor - notes about the code
- `<leader> t d` - A decision note for the symbol under the cursor (the innermost: a method before its class; the file when none): the Notes tab opens the decision template with its [[repo:path#symbol]] link filled in
- `<leader> t n` - The notes linking the symbol under the cursor, then its file, in a picker; Enter opens one at the linking line. [editor] note_links shows `2 notes` after a linked definition line
- `<leader> t w` - The chat's !why on the symbol under the cursor (the file when none): the notes linking and naming it, its uses and the commits touching it
### Editor - test + ship workflow
- `<leader> t s` - Send !ship <path> for this buffer's file to the chat: the agent adds tests, formats and runs the pre-commit checks
- `<leader> t p` - Open the Git tab's ship pipeline (tests, format, pre-commit, stage, commit, push, PR) over the modified files, stopping before every write
### Editor - workspace search
- `:grep <pattern>` - The workspace search modal in Text mode, pre-filled with <pattern> (bare :grep: empty)
- `:grep --root <dir> <pattern>` - The same, searching <dir> (~, .. and relative paths work)
### Editor - display options (:set)
- `:set nu / rnu / nonu` - Absolute (the default) / relative / no line numbers
- `:set wrap / nowrap` - Wrap long lines / scroll sideways
- `:set list / nolist` - Whitespace marks and indent guides as [editor] configures them / none
- `:set ws=<mode>` - Which whitespace gets a mark: none, boundary, trailing, selection or all (then what :set list restores)
- `:set ig / noig` - Indent guides on / off
- `:set cul / nocul` - Band the cursor's line / not
- `:set cuc / nocuc` - Band the cursor's column / not
- `:set tws / notws` - Tint trailing whitespace / not
- `:set bp / nobp` - Colour bracket pairs by depth / not
- `:set cc=80,120 / cc=` - Ruler columns / none
- `:set ts=N` - Tab width, 1..16
- `:set so=N` - Keep N rows around the cursor ([editor] scrolloff)
- `:set bri / nobri` - Wrapped lines continue at their indent / at column 0
- `:set tt / nott` - Trim trailing whitespace on :w / not ([editor] trim_trailing)
- `:colorscheme <name>` - Syntax colours for the session: dracula github-dark github-light solarized-dark solarized-light gruvbox-dark, or a .tmTheme (bare: the current one)
### Editor - workspaces
- `:wsave <name>` - Save the buffers, the splits and the explorer as a workspace
- `:wload <name>` - Restore one (changed file buffers stay open in the shared store; refused while a scratch buffer has unsaved edits)
- `:wlist / :ws` - List the saved workspaces
- `:wdel <name>` - Delete a workspace
- `<leader> w n / <leader> w p` - The next / previous workspace by name (a debug set's app row is skipped); in a debug set its next / previous app
- `<leader> w 1..9` - Workspace N: in a debug set its Nth app; debugging a project the header's Nth app (a debugged one comes to the front, one that only runs shows in Output); else the Nth saved workspace by name
- `<leader> w l` - The saved workspaces, read now: type to filter, Enter switches as <leader> w N does (same refusals), Esc closes; the current one says (current), one another session has in front says (session N). In a debug set its apps come first with their state, the rest dimmed (a set switches only between its apps)
### Editor - leaving the editor
- `<leader> 1..9` - Jump to kludge tab N; the editor keeps its buffers and splits
- `:tab N` - Jump to kludge tab N (from 1)
- `:tn / :tp` - The next / previous kludge tab (:tabnext / :tabprev too)
- `<leader> i` - Focus the chat input (a bare i is insert mode)
- `:cq` - In an edit session (kludge <file> as $EDITOR): close every buffer unsaved and exit 1, so a commit aborts; elsewhere it closes nothing
### Editor - debug (F-keys, with <leader> d fallback)
- `F5 / <leader> d c` - Open the launch picker (the debug document, then .vscode/launch.json), or continue a stopped program (<leader> d Enter too). A breakpoint hit brings the Editor forward from any tab and opens the debug panel
- `F9 / <leader> d b` - Toggle a breakpoint on the cursor line (a running session gets it at once)
- `F10 / <leader> d n` - Step over (next line)
- `F11 / F8 / <leader> d i` - Step into (F8 for when macOS takes F11)
- `S-F11 / S-F8 / <leader> d o` - Step out of the function
- `S-F5 / <leader> d s` - Stop debugging (or stop the program the picker's r started)
- `<leader> d h` - Pause (halt) the running program
- `<leader> d r` - End the session and launch the same configuration again (after a run: run it again)
- `<leader> d u` - Continue to the cursor line (a one-shot breakpoint, gone at the next stop)
- `<leader> d e` - Evaluate at the cursor (the visual selection, else the dotted name) in the stopped frame: the value on the status line and in the debug output
- `<leader> d a` - Watch the expression at the cursor (added to Watches, saved)
- `<leader> d x` - Pick which exceptions stop the program (once a session has named its filters)
- `<leader> o` - Show / hide the debug panel (a launch opens it; focus stays in the buffer)
- `<leader> d t` - Focus the debug output (again: back to the buffer)
- `<leader> d v / d f / d w` - Focus the variables / the call stack / the watches (again: back to the buffer)
- `<leader> d z` - The focused pane fills the editor body (with none focused: the Output pane); again: back
### Editor - breakpoints and debug commands
- `:bpcond <expr>` - The breakpoint on the cursor line stops only when <expr> is true; :bpcond alone clears it (F9 sets the breakpoint first)
- `:bphit <expr>` - Stop only when the hit count matches <expr> (>= 5, for one); :bphit alone clears it
- `:bplog <message>` - Log <message> and go on instead of stopping (a logpoint); :bplog alone clears it
- `:bpinfo` - The cursor line's breakpoint: its condition, hit count and log message
- `:dapc / :dapn / :dapi / :dapo` - Continue (or launch), step over, step into, step out - for when a function key does not get through (:dcont :dn :di :do too)
- `:daps / :dapb` - Stop debugging / toggle the breakpoint on the cursor line (:ds :db too)
### Editor - debug sets (kludge debug --set)
- `<leader> d d` - In a debug set: this app's debugger off (disconnected; the app keeps running, its breakpoints are kept) / on (attached again). The header lists every app: 1 api [attached]  2 web [stopped]  3 worker [off]; [waiting] until the app listens, [ended: <reason>] once its launcher says it ended - then nothing attaches by itself, and d d twice attaches again after a new launch
- `<leader> d g` - Go to the other stopped app, named on the status line (also stopped: <app> at <file>:<line>). An app that stops comes to the front by itself unless the front app is stopped too; a restarted app's debugger attaches again by itself. The set opens on the app's entry file when its launcher names one (--entry), else on the explorer at the app's root: open a file with l / Enter or :e <path>, then F9 sets a breakpoint. With no file open the debug panel fills the body and its console has the keys (f zooms it, Esc gives the keys to the explorer). The console is the front app's output - prints and stderr (debugpy), console.log / console.error (node); <leader> w N shows that app's
- `<leader> d m` - A Python app with Rust (pyo3 / maturin) or C code: lldb-dap attached to the same process beside debugpy, or let go (the app and Python debugging carry on). An app Issei marks native gets it by itself. A breakpoint in a .rs / .c / .cpp / .h file goes to lldb-dap (pending until the extension loads), a .py one to debugpy; a stop in Rust brings the app forward with the header [stopped: rust], and the stack, variables and step keys are lldb's until F5 continues - while it is stopped Python is paused too, so the Python side answers nothing. <leader> d h pauses Python; a second press while it still runs pauses Rust. Missing lldb-dap is installed once with brew install lldb (the debug config's [native] install); d m while it installs cancels it. Off cases (macOS developer mode, ptrace_scope, a protected python) are one line naming the fix
### Editor - debugging a project (kludge debug --project)
- `<leader> d p` - Pick a project, one of its apps or a run profile from Issei and debug it here: Kludge starts issei launch (no pane), shows every app's output from its first line and attaches to each app as its debugger listens. Also F4 > Debug a project..., or kludge debug --project <slug> from a shell
- `<leader> d q` - Stop the apps: Issei gets one SIGTERM, stops every app and restores the .env files; the status line says when they are down. Ending the session or the tab does the same
- `<leader> d l` - Let this view go and leave the apps running (the server keeps Issei); kludge debug --project <slug> again takes them back and attaches. They stop when the kludge server stops
- `<leader> d k` - Flip the left column between the debug column (Variables / Watch / Call Stack / Breakpoints, shown from the start in a terminal of 100 columns or more) and the file tree; the choice holds until the apps are down, when the file tree is back. Under 100 columns the column shows on the right at a stop, and <leader> d k keeps it there while the apps run
### Editor - no buffer open
- `:e <path>` - Open a file (created on :w when missing)
- `:enew` - A new unnamed buffer (:w <path> saves it)
- `:wload <name>` - Restore a saved workspace (:wlist lists them)
- `<leader> e` - The file explorer sidebar: with no buffer open it has the keys (j / k, Enter opens)
- `<leader> f` - The workspace search modal, Files mode
- `<leader> p` - The profile picker
- `:` - Any ex command
- `1..9 / q` - The shell's keys work here: a digit jumps to a tab, q quits
### Editor - file explorer (sidebar)
- `j / k / Down / Up` - Cursor down / up the tree
- `g / G` - First / last row
- `l / o / Enter` - Open the file in the active pane, or expand the directory
- `h` - Collapse the directory, or go to its parent (from a revealed file, up to the top of the tree)
- `a` - New file in the selected directory (a trailing / makes a directory)
- `r` - Rename the file / directory; open buffers follow it
- `d` - Delete (asks; to the trash when `trash` is on PATH); its buffers close
- `y` - Copy the path to the clipboard
- `.` - Show / hide hidden files
- `u` - Re-read the tree from disk
- `S-Left / S-Right` - Narrow / widen the sidebar
- `Esc / <leader> l` - Back to the panes (with no buffer open the explorer keeps the keys)
- `<leader> e` - Hide the sidebar
### Editor - file tree name prompt
- `type` - The new name (a trailing / makes a directory)
- `Enter` - Create / rename
- `Backspace` - Delete the last character
- `Esc` - Back without changing anything
### Editor - file tree delete
- `y` - Delete it (to the trash when `trash` is on PATH); its buffers close
- `any other key` - Keep it
### Editor - markdown preview
- `:preview / <leader> m p` - From a markdown buffer: its rendered markdown in a split at the right, following edits and the cursor's heading. Again (or <leader> l from the rightmost pane): the preview takes the keys / gives them back
- `:preview! / <leader> m o` - Open the file in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)
- `h j k l w b e 0 $` - vim motions over the rendered markdown (read-only; counts: 3j)
- `gg G { } % PgUp PgDn zz` - Top / bottom, paragraphs, the matching bracket, a page, centre
- `v V y yy Y` - Select chars / lines of the rendered text and copy them
- `/ ? n N` - Search the rendered text
- `:q` - Close the preview
- `Esc / h at col 0 / <leader> h` - Hand the keys back to the buffer (the preview keeps following it)
### Editor - picker
- `type` - Narrow the list (matches the label and the location)
- `Backspace` - Delete the last filter character
- `Up / Down` - Move the selection
- `PgUp / PgDn` - Move ten rows
- `Home / End` - First / last row
- `Enter` - Go there (the jump is recorded: <leader> [ comes back); a note opens in the Notes tab; a workspace (<leader> w l) is switched to
- `Esc` - Close the picker
### Editor - rename prompt
- `type` - The new name (prefilled with the symbol under the cursor)
- `Enter` - Rename through the language server, in every file
- `Backspace` - Delete the last character
- `Esc` - Back without renaming
### Editor - popup
- `j k w b / ?` - A read-only viewer: every motion, / and ? search
- `v / V then y` - Select and yank (Y: the whole text)
- `y / n` - The doc-comment diff: apply it (one undo step) / throw it away
- `q / Esc` - Close the popup
### Editor - confirm (y / n)
- `y` - Do it (reset the hunk)
- `any other key` - Cancel
### Editor - code actions popup
- `Down / Tab` - Select the next action (wraps)
- `Up / S-Tab` - Select the previous action (wraps)
- `Enter` - Apply the selected action
- `Esc` - Close the popup
### Editor - debug launch picker (F5)
- `j / k / Down / Up` - Select a launch configuration
- `g / G / Home / End` - First / last configuration
- `Enter / F5` - Launch the selected configuration under the debugger
- `1..9` - Launch the Nth configuration
- `r` - Run it without the debugger: the output in the debug panel, S-F5 stops it, <leader> d r runs it again
- `?` - The .vscode/launch.json configurations left out, and why (? / Esc back)
- `Esc` - Close the picker
### Editor - exception filters (<leader> d x)
- `j / k / Down / Up` - Select a filter
- `g / G / Home / End` - First / last filter
- `t / Enter` - Turn the filter on / off (a running session gets it at once)
- `Esc / q` - Close the picker
### Editor - debug output
- `t` - Switch the view: the console (the program's output, notes, the REPL - the default) or the protocol trace (every debug-adapter message, stamped)
- `h j k l w b e 0 ^ $` - Move through the debug output (counts work: 5j); PgUp / PgDn a page, zz centres
- `Home / End` - The start / end of the line (as 0 / $); long lines wrap, so the end is on screen
- `gg / G` - First line / the tail - G follows new output again (moving up stops following)
- `{ } %` - Previous / next blank line, the matching bracket
- `/ ? n N` - Search the output forward / backward; next / previous hit
- `v / V then y` - Select characters / lines and copy them (the system clipboard; "a names a register)
- `yy / Y` - Copy the line / the whole output
- `:` - A one-line prompt: Enter evaluates the expression in the stopped frame and the value appends here
- `f` - The pane fills the editor body (again: back); z here is the viewer's zz / za
- `= / -` - Grow / shrink the debug panel by 2 rows ([editor] debug_panel_height is where it starts)
- `Tab` - Focus the next pane: Stack, Variables, Watches, Output (a narrow panel shows only the focused one)
- `Esc / q` - Back to the buffer (Esc drops a selection or search first)
- `<leader> o` - Hide the debug panel (<leader> d t focuses the output again)
- `F5 F10 F11 S-F11` - Continue, step over / into / out - from the panel too
### Editor - a project's bottom panel
- `o / c / i` - OUTPUT (the apps' stdout / stderr, from Issei), DEBUG CONSOLE (the front app's debugger messages and : expressions), ISSEI (Issei's own lines: env written, pre-steps, failures)
- `s` - Whose output OUTPUT shows: the front app, each app in turn, then every app with each line tagged [app]
- `f` - The bottom panel fills the body; again: back
- `= / -` - Two rows more / less than a third of the body
- `G / k` - G goes to the tail and follows new lines; moving up stops following. The viewer keys work: j k / ? n v V y Y
- `Esc / q / Tab` - Give the keys back to the code / the next pane (Call Stack)
### Editor - debug REPL line
- `type` - The expression (the leader, q and digits are text here)
- `Enter` - Evaluate in the stopped frame; `> expr` and the value append to the output
- `Up / Down` - Older / newer lines (this session, 50)
- `Backspace` - Delete the last character
- `Esc` - Close the line (the output keeps the keys)
- `F5 F10 F11 S-F11` - Continue, step over / into / out - with the line open
### Editor - debug call stack
- `j / k / g / G` - Select a frame (Down / Up / Home / End too)
- `Enter` - Show the frame: its source in the buffer, its variables in Variables
- `t / ] / [` - Next / next / previous thread (when there is more than one)
- `z / f` - The pane fills the editor body
- `= / -` - Grow / shrink the debug panel by 2 rows (this session)
- `Tab` - Focus the next pane: Variables, Watches, Output, Stack
- `Esc / q` - Back to the buffer
- `<leader> o` - Hide the debug panel
### Editor - debug variables
- `j / k / g / G` - Select a variable (Down / Up / Home / End too)
- `l / Enter` - Show a structured variable's children below it (200 at most, then `... N more`); Enter on an open one collapses it
- `h` - Collapse the open variable, else go to its parent
- `c` - Set the variable's value: a prompt on the pane's bottom row, Enter sets (the watches refresh), Esc cancels (adapters that support it)
- `a` - Add the variable to Watches (its evaluateName, else its name)
- `y / Y` - Copy `name = value` of the row / every shown row (indented)
- `s` - Next scope (Locals, Globals, ...)
- `z / f` - The pane fills the editor body (long values)
- `= / -` - Grow / shrink the debug panel by 2 rows (this session)
- `Tab` - Focus the next pane: Watches, Output, Stack, Variables
- `Esc / q` - Back to the buffer
- `<leader> o` - Hide the debug panel
### Editor - debug watches
- `j / k / g / G` - Select a watch (Down / Up / Home / End too)
- `n` - Add a watch expression: a prompt, Enter saves, Esc cancels
- `e` - Change the selected watch's expression (the same prompt)
- `d` - Remove the selected watch
- `y` - Copy `expr = value` of the row
- `z / f` - The pane fills the editor body
- `= / -` - Grow / shrink the debug panel by 2 rows (this session)
- `Tab` - Focus the next pane: Output, Stack, Variables, Watches
- `Esc / q` - Back to the buffer
- `<leader> o` - Hide the debug panel

## Git
### Git - Status pane
- `j / k / Down / Up` - Cursor down / up; past the last / first file, the pane below / above (Status > Branches > Log > Stashes > PRs; with three columns, within the column). The Preview shows the file
- `Enter` - Review the file's changes in the review view; on a conflicted (U/U) file, the conflicts review
- `s / u` - Stage / unstage the file; while files are marked, the marked files
- `d` - Discard the file's changes after y/N (an untracked file is deleted); while files are marked, every marked file in one y/N
- `+ / U` - Stage everything (git add -A) / unstage everything
- `c` - Commit what is staged: the message editor opens empty and the agent's draft fills it when one answers; :wq commits, :q! aborts
- `a` - Amend HEAD with what is staged, editing its message (asks first when HEAD is already pushed)
- `A` - Amend HEAD with what is staged, keeping its message (--no-edit)
- `m` - Mark / unmark the file, then step down
- `*` - Mark every file; again with every file marked, clear the marks
- `Esc` - Clear the marks
- `P / p` - Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream) / pull popup (ff-only, rebase, merge, then merge or rebase onto the base branch when HEAD is another branch); conflicts open the conflicts review
- `W` - Ship pipeline over the changed files: tests, format, pre-commit, stage, commit, push, PR, stopping before each write
- `M` - Open the conflicts review on the conflicted (U/U) file under the Status cursor, else on the first one
- `Y / N` - Continue / abort the rebase, merge, cherry-pick or revert in progress (the header says which)
- `h / l / Left / Right` - Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview
- `B / L / D / O / Z` - Focus Branches / Log / Preview / PRs / Stashes
- `H / T` - PR popup (list, create, approve, comment, threads) / stash popup
- `y` - Copy the file's path
- `o` - Open the file in the Editor tab
- `r / R` - Repo dropdown / refresh status, branches, log and PRs
- `ge` - Reopen the last git error (its whole output)
### Git - Branches pane
- `j / k / Down / Up` - Cursor down / up; past the edge, the pane below / above
- `Enter` - Check out the branch (a remote one as a tracking branch; asks first when the work tree is dirty); on `remotes/`, open / close the fold
- `n` - New branch from the cursor branch (name prompt), checked out
- `d` - Delete the branch (-d) after y/N; not the checked-out one or a remote one
- `D` - Force delete (-D): type the branch name to confirm
- `R` - Rename the local branch (prompt); R does not refresh in this pane
- `m` - Merge the branch into HEAD (prompt with a --no-ff toggle)
- `b` - Rebase HEAD onto the branch, after y/N
- `f` - Fetch every remote, pruning deleted branches (git fetch --all --prune)
- `u` - Make the branch HEAD's upstream
- `y` - Copy the branch name
- `w` - Worktree popup: list, add, remove, switch the tab's repo to one
- `M` - Submodule popup: list, update --init, open one as the tab's repo
- `c` - Commit what is staged: the message editor opens empty and the agent's draft fills it when one answers; :wq commits, :q! aborts
- `+ / U` - Stage everything (git add -A) / unstage everything
- `P / p` - Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream) / pull popup (ff-only, rebase, merge, then merge or rebase onto the base branch when HEAD is another branch); conflicts open the conflicts review
- `W` - Ship pipeline over the changed files: tests, format, pre-commit, stage, commit, push, PR, stopping before each write
- `H / T` - PR popup (list, create, approve, comment, threads) / stash popup
- `Y / N` - Continue / abort the rebase, merge, cherry-pick or revert in progress (the header says which)
- `h / l / Left / Right` - Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview
- `S / L / D / O / Z` - Focus Status / Log / Preview / PRs / Stashes
- `r` - Repo dropdown
- `ge` - Reopen the last git error (its whole output)
### Git - Log pane
- `j / k / Down / Up` - Cursor down / up; past the last commit the next 200 load; past the top, the pane above
- `Enter` - Review the commit
- `Home / G / End` - First commit / last loaded commit (G and End load 200 more)
- `C` - Cherry-pick the commit onto HEAD (with a V range, the range, oldest first); conflicts open the conflicts review
- `V` - Mark a range from here: move, then C picks it; V again clears it
- `Esc` - Clear the V range
- `v` - Revert the commit (--no-edit), after y/N
- `g` - Reset HEAD to the commit: soft / mixed / hard popup (hard: type `hard`)
- `r` - Reword the commit in the message editor (HEAD: amend; older: rebase -i)
- `I` - The interactive-rebase planner, with the cursor commit as the base
- `c` - Check out the commit (detached HEAD), after y/N
- `t` - Tag the commit: name and an optional message (a message makes it annotated)
- `T` - Tag popup: list, delete, push
- `Z` - The reflog in this pane's place (the undo)
- `B` - Start a bisect: the commit is bad, a prompt asks for a good one
- `/` - Search the log: text = message, s/text = -S, a/name = author (empty clears)
- `f` - Filter by a path, following renames (empty clears)
- `M` - Show / hide merge commits
- `y` - Copy the short SHA
- `Y` - Copy the full SHA; while a rebase, merge, cherry-pick or revert is in progress, continue it
- `N` - Abort the rebase, merge, cherry-pick or revert in progress
- `+ / U` - Stage everything (git add -A) / unstage everything
- `P / p` - Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream) / pull popup (ff-only, rebase, merge, then merge or rebase onto the base branch when HEAD is another branch); conflicts open the conflicts review
- `W` - Ship pipeline over the changed files: tests, format, pre-commit, stage, commit, push, PR, stopping before each write
- `H` - PR popup (list, create, approve, comment, threads)
- `h / l / Left / Right` - Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview
- `S / D / O` - Focus Status / Preview / PRs (B is bisect and Z the reflog here)
- `R` - Refresh status, branches, log and PRs
### Git - bisect (B in Log)
- `g` - Mark the commit under test good
- `b` - Mark the commit under test bad
- `s` - Skip the commit under test
- `R` - Bisect reset: back where you started
- `Enter` - Review the commit under the cursor (after each step it jumps to the one under test)
- `j / k / Down / Up` - Cursor down / up
- `Home / G / End` - First commit / last loaded commit
- `y / Y` - Copy the short / full SHA
### Git - reflog (Z in Log)
- `j / k / Down / Up` - Entry down / up (HEAD@{n}, action, subject; newest first)
- `Enter` - Review the commit HEAD was at
- `g` - Reset to it: soft / mixed / hard popup (hard: type `hard`) - the undo
- `y` - Copy the entry's short SHA
- `Home / G / End` - First / last entry
- `PgUp / PgDn` - A page up / down
- `Z / Esc` - Back to the log
- `h / l / Left / Right` - Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview
- `B / S / D / O` - Focus Branches / Status / Preview / PRs
- `P / p` - Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream) / pull popup (ff-only, rebase, merge, then merge or rebase onto the base branch when HEAD is another branch); conflicts open the conflicts review
- `H` - PR popup
- `r / R` - Repo dropdown / refresh
### Git - Stashes pane
- `j / k / Down / Up` - Stash down / up; past the edge, the pane below / above
- `Enter` - Review the stash
- `a` - Apply the stash
- `p` - Pop the stash
- `d` - Drop the stash, after y/N
- `n` - Stash push: a message, --keep-index, --include-untracked, --staged
- `r` - Rename the stash (git drops and stores it, so it becomes stash@{0})
- `T` - Stash popup
- `c` - Commit what is staged: the message editor opens empty and the agent's draft fills it when one answers; :wq commits, :q! aborts
- `+ / U` - Stage everything (git add -A) / unstage everything
- `P` - Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream); p pops the stash here
- `W` - Ship pipeline over the changed files: tests, format, pre-commit, stage, commit, push, PR, stopping before each write
- `H` - PR popup (list, create, approve, comment, threads)
- `M` - Open the conflicts review on the conflicted (U/U) file under the Status cursor, else on the first one
- `Y / N` - Continue / abort the rebase, merge, cherry-pick or revert in progress (the header says which)
- `h / l / Left / Right` - Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview
- `B / S / L / D / O` - Focus Branches / Status / Log / Preview / PRs
- `R` - Refresh status, branches, log and PRs
- `ge` - Reopen the last git error (its whole output)
### Git - PRs pane
- `j / k / Down / Up` - PR down / up; past the top, the pane above
- `Enter` - Review the PR (merge base..head; fetches pull/<n>/head when it is not local)
- `n` - Create a PR: the review of this branch against its base opens; p there writes it
- `c` - Check out the PR's branch (gh pr checkout)
- `m` - Merge the PR: merge / squash / rebase popup, then type its number
- `o` - Open the PR in the browser
- `H` - PR popup (list, create, approve, comment, threads)
- `R` - Refresh, the PR list included (gh pr list)
- `+ / U` - Stage everything (git add -A) / unstage everything
- `P / p` - Push popup (push, --force-with-lease after typing the branch name, -u for a branch with no upstream) / pull popup (ff-only, rebase, merge, then merge or rebase onto the base branch when HEAD is another branch); conflicts open the conflicts review
- `W` - Ship pipeline over the changed files: tests, format, pre-commit, stage, commit, push, PR, stopping before each write
- `T` - Stash popup
- `M` - Open the conflicts review on the conflicted (U/U) file under the Status cursor, else on the first one
- `Y / N` - Continue / abort the rebase, merge, cherry-pick or revert in progress (the header says which)
- `h / l / Left / Right` - Move between the columns and the Preview: under 180 columns any pane goes to the Preview and h comes back; from 180 columns Branches / Log <-> Status / Stashes / PRs <-> Preview
- `B / S / L / D / Z` - Focus Branches / Status / Log / Preview / Stashes
- `r` - Repo dropdown
- `ge` - Reopen the last git error (its whole output)
### Git - Preview pane
- `h j k l w b e W B E 0 ^ $ gg G { } % PgUp PgDn zz` - Vim motions over the diff, read-only (counts: 3j); B is the WORD motion here, not Branches
- `] / [` - Next / previous hunk, unfolding it
- `s / u` - Stage / unstage the hunk under the cursor
- `d` - Discard the hunk from the work tree after y/N (an unstaged diff from Status; the index is untouched)
- `V then d` - Discard just the selected lines
- `v / V` - Select characters / lines; Esc drops the selection
- `y / yy / Y` - Copy the selection / the line / the whole diff
- `/ ? n N` - Search the diff forward / back; next / previous match
- `o` - Open the file in the Editor at this line
- `za / zo / zc` - Toggle / open / close the fold under the cursor
- `zM / zR` - Fold everything / unfold everything
- `gb` - Blame popup for the file under the cursor
- `ge` - Reopen the last git error (its whole output)
- `h / Left (column 0)` - Back to the left pane you were last in
- `S / L / O / Z` - Focus Status / Log / PRs / Stashes
- `r / R` - Repo dropdown / refresh
### Git - review: file list
- `j / k / Down / Up` - File down / up
- `Enter / l / Right` - Jump to the file's diff, expanded
- `g / Home, G / End` - First / last file
- `m / v` - Mark / unmark the file viewed
- `c` - Collapse / expand the file's diff
- `s / u` - Stage / unstage the whole file (work-tree reviews)
- `+ / U` - Stage / unstage everything (work-tree reviews)
- `t` - Toggle unified / side-by-side (split needs a 120-column diff pane; kept for this session)
- `A / R / C (PR review)` - Submit the review: approve / request changes / comment, with the draft comments
- `p (new PR)` - In the review of a PR to create: the title / body editor, then gh pr create (its URL copied)
- `R` - Re-list and re-diff, each file keeping its fold state (in a PR review R requests changes)
- `q / Esc` - Close the review
### Git - review: diff
- `j / k` - Row down / up (counts: 3j)
- `J / K` - Next / previous hunk (collapsed files are skipped)
- `] f / [ f` - Next / previous file, expanded (the file list follows)
- `m` - Mark the file viewed and jump to the next unviewed one, expanded
- `s / u` - Stage / unstage the hunk, or the selected lines (work-tree reviews; u in the staged review)
- `d` - Discard the hunk, or the selected lines, from the work tree after y/N (the unstaged review; the index is untouched)
- `+ / U` - Stage / unstage everything (work-tree reviews)
- `o` - Open the file in the Editor at this line
- `v / V` - Select characters / rows (the same key again drops it)
- `y / yy / Y` - Copy the selection / the line / the whole review
- `/ ? n N` - Search the diff forward / back; next / previous match
- `h j k l w b e W B E 0 ^ $ { } %` - Vim motions over the diff, read-only, with a column cursor
- `gg / G, Home / End` - First / last row
- `PgUp / PgDn, zz` - Page up / down; centre the cursor row
- `zc / zo / za` - Collapse / expand / toggle the current file
- `zM / zR` - Collapse / expand every file
- `x` - On a `... unchanged lines` row: show 20 more lines above and below
- `X` - Expand every fold in the current file
- `h (column 0)` - Back to the file list
- `h / l (split)` - Scroll both halves left / right; h at the left edge goes to the file list
- `t` - Toggle unified / side-by-side (split needs a 120-column diff pane)
- `c / s (PR review)` - New inline comment / suggestion on this line or the V selection: a draft until A / R / C (`send: now` posts it alone)
- `d (PR review)` - Drop the draft comment on this line
- `A / R / C (PR review)` - Submit the review: approve / request changes / comment, with the draft comments
- `p (new PR)` - In the review of a PR to create: the title / body editor, then gh pr create (its URL copied)
- `R` - Re-list and re-diff, each file keeping its fold state (in a PR review R requests changes)
- `Esc` - Drop the selection, else close the review
- `q` - Close the review
### Git - conflicts review (M)
- `r o / r t / r b` - Resolve the conflict block(s) of the hunk under the cursor as ours / theirs / both; from the file list, a header or a fold row: the whole file. Rewrites the work-tree file, stages nothing
- `r u` - Put the file's conflict markers back (git checkout -m)
- `s` - Mark the file resolved (git add) once no block is left; it leaves the list and the last one closes the review
- `J / K` - Next / previous hunk
- `j / k` - File (list) or row (diff) down / up
- `Enter / l, h` - Jump to the file's diff / back to the file list (h at column 0)
- `o` - Open the file in the Editor at this line
- `R` - Re-list and re-diff
- `q / Esc` - Close the review; then Y / N in a pane continue / abort the merge, rebase, cherry-pick or revert
### Git - message editor (commit, amend, reword, PR)
- `i / a / o` - Insert mode (a full vim buffer: every motion, operator and text object works)
- `Esc` - Back to normal mode
- `:wq / ZZ` - Save and finish: commit / amend / reword, or create / approve / comment / reply on the PR
- `:q! / ZQ` - Abort: nothing is committed or posted
### Git - prompts (push, pull, new branch, ...)
- `Enter` - Submit the prompt
- `Esc` - Cancel
- `Tab / Down, S-Tab / Up` - Next / previous field
- `t / Left / Right` - On a toggle: flip it; on a choice: cycle it (Left goes back)
- `y / n` - On a toggle: set it on / off
- `Left / Right / Home / End` - In a text field: move the cursor
- `Backspace / Delete` - In a text field: delete before / under the cursor
### Git - y/N confirm
- `y` - Yes: go ahead (Y too)
- `n / Esc` - No: cancel (any key but y cancels)
### Git - error view (ge)
- `j k gg G PgUp PgDn zz` - Move through the output, read-only (h l w b e 0 $ and counts too)
- `/ ? n N` - Search the output
- `v / V, y / yy / Y` - Select; copy the selection / the line / the whole output
- `Esc` - Drop the selection, else close
- `q` - Close (ge in a pane reopens it)
### Git - ship pipeline (W)
- `Enter` - Run the next step (a writing step stops first)
- `a` - Run every step, stopping at stage / commit / push / PR and on a failure
- `y (at a stop)` - Yes: stage / push as shown
- `n / Esc (at a stop)` - No: stop here (Enter asks again)
- `r` - Re-run the failed step
- `f` - Hand the failing step's output to the chat agent to fix
- `s` - Skip the next step
- `j / k` - Select a step (its output shows on the right)
- `g / G / Home / End` - First / last step
- `l / Right / Tab` - Into the step's output (a read-only vim viewer)
- `y` - Copy the PR's URL
- `Esc / q` - Leave the pipeline; it keeps its state and W reopens it
### Git - ship pipeline output
- `h j k l w b e 0 $ gg G PgUp PgDn` - Vim motions over the step's output, read-only
- `/ ? n N` - Search the output
- `v / V, y / yy / Y` - Select; copy the selection / the line / the whole output
- `h / Left (column 0), Esc` - Back to the step list
- `q` - Leave the pipeline (W reopens it)
### Git - PR popup: list (H)
- `j / k / Down / Up` - Select a PR (wraps around)
- `Enter / l` - The PR's detail: body and comments
- `n` - Create a PR: the review of the branch against its base opens; p there opens the title / body editor (`# Merging into:` / `# From branch:` retarget it), then gh pr create copies the new URL
- `o` - Open the PR in the browser
- `R` - Run gh pr list again
- `q / Esc` - Close the popup
### Git - PR popup: detail
- `a` - Approve: the message editor for the review body
- `c` - Comment: the message editor for the body
- `t` - The PR's review threads
- `D / d` - The PR's full diff in the Preview (the popup closes)
- `o` - Open the PR in the browser
- `h / Backspace / Esc` - Back to the list
- `q` - Close the popup
### Git - PR popup: threads
- `j / k / Down / Up` - Select a thread (wraps around)
- `r / Enter` - Reply to the thread in the message editor
- `x` - Resolve / unresolve the thread (resolved ones are dimmed)
- `o` - Open the PR in the browser
- `h / Backspace / Esc` - Back to the PR's detail
- `q` - Close the popup
### Git - stash popup (T)
- `j / k / Down / Up` - Select a stash (wraps around)
- `Enter / l / D` - The stash's diff in the Preview (the popup closes)
- `a / p` - Apply / pop the stash (the popup closes)
- `d` - Drop the stash, after y/N
- `n` - Stash push: a message, --keep-index, --include-untracked, --staged
- `r` - Rename the stash (git drops and stores it, so it becomes stash@{0})
- `R` - Reload the list
- `q / Esc` - Close the popup
### Git - interactive rebase (I in Log)
- `j / k / Down / Up` - Row down / up (wraps around)
- `g / G / Home / End` - First / last row
- `J / K` - Move the row down / up
- `p / s / f / d` - Set the row's action, then step down (d on an exec line removes it)
- `e` - Stop after the commit to amend it; Y in a pane continues the rebase
- `x` - Add an `exec <command>` line after the row (prompt; a failure stops the rebase)
- `Enter` - Run git rebase -i with this todo; a stop (conflicts, e) is continued / aborted with Y / N from a pane
- `q / Esc` - Cancel: no rebase is started
### Git - blame popup (gb in Preview)
- `j / k / Down / Up` - Line down / up
- `g / Home, G / End` - First / last line
- `PgUp / PgDn` - Ten lines up / down
- `q / Esc` - Close the popup
### Git - tags (T in Log)
- `j / k / Down / Up` - Select a tag (newest first)
- `d` - Delete the tag locally, after y/N
- `p` - Push the tag to the remote (origin, else the first)
- `y` - Copy the tag name
- `R` - Reload the list
- `q / Esc` - Close the popup
### Git - worktrees (w in Branches)
- `j / k / Down / Up` - Select a worktree
- `Enter` - Switch the tab's repo to the worktree
- `a` - Add one: a branch (created when it doesn't exist) and a path (empty: ../<repo>-<branch>)
- `d` - Remove the worktree after y/N (not the main one)
- `R` - Reload the list
- `q / Esc` - Close the popup
### Git - submodules (M in Branches)
- `j / k / Down / Up` - Select a submodule
- `Enter` - Open the submodule as the tab's repo
- `u` - git submodule update --init on it
- `R` - Reload the list
- `q / Esc` - Close the popup
### Git - custom commands ([git] commands)
- `[git] commands` - { key, name, command, confirm } entries: a plain key runs `command` (sh -c) with {sha} / {branch} / {file} from the Log / Branches / Status cursors, live in those panes (in every list pane without placeholders); the output opens in a viewer popup. A key taken by a built-in is reported and skipped
### Git - custom command output
- `h j k l w b e 0 $ gg G PgUp PgDn` - Vim motions over the output, read-only
- `v / V, y / yy / Y` - Select; copy the selection / the line / all of it
- `/ ? n N` - Search the output
- `q / Esc` - Close the viewer
### Git - repo dropdown (r)
- `j / k / Down / Up` - Select a repo (wraps around)
- `Enter` - Open the repo (kept for this session)
- `Esc` - Close the dropdown
### Git - no repo
- `r` - Scan `[git] repos` again after editing the config

## HTTP
### HTTP - every area
- `] / [` - Move between the areas: sidebar, request (URL bar and request pane), response; it wraps. Only these leave an area: arrows and h j k l move inside it
- `s` - Send the request in front (the sidebar's providers rows save an entry instead)
- `S` - Save the request in front (other windows follow a saved request; unsaved edits stay in this window)
- `gt / gT  } / {` - Next / previous request tab: the strip above the URL bar, one tab per opened request (up to 12)
- `x` - Close the request tab (y / n when it has unsaved edits, marked +); the last one resets to a blank request
- `A` - A new collection (asks its name)
- `I` - Import the clipboard's curl: a form that makes it a flow (an entry) of the saved request it matches, or a new request. In the Collections tree: a picker of the clipboard's curl or a file or folder (Postman, Bruno, OpenAPI, Insomnia, HAR, curl); in the Profiles view: a .env file
- `'` - The request history: every send, searchable, with its response
- `E` - The sidebar's Profiles view (app profile, HTTP pin, vars)
- `v` - A new profile, made this session's app profile (asks its name). Elsewhere v is the area's own: the tree's collection vars, Cookies' reveal, a GraphQL body's variables, the response body's selection
- `Y` - Copy the full URL
- `yy / yh / yp / yq` - Copy the full URL / its host / its path / its query (in the tree y yanks the request; in the response body y copies)
- `yc` - Copy the request as a curl command ({{KEY}} and secrets resolved, inherited headers and auth, the profile's connection keys)
- `yC` - Copy the request as code: a picker of fetch (JavaScript), Python requests, HTTPie, Go net/http, Rust reqwest or hurl ({{KEY}} kept)
- `gr` - The collection runner's results (the latest run; H / L older / newer)
- `Tab / S-Tab` - In the request or response pane: its sub-tabs. Elsewhere they switch kludge's tabs (<leader> N always does)
- `Esc` - Stop a streaming response from any area; in a field, prompt, form or picker: stop editing / cancel
- `paste a curl` - A curl command pasted into the URL field fills the open request (nothing saved; I imports it instead)
### HTTP - Collections tree
- `j / k  gg / G` - Rows of the tree; top / bottom
- `Enter` - A request: open it in its request tab (focus that tab when it is open; a request with flows - executeFlow, previewWorkflow - asks which flow first); a collection or folder: run every request in it (y / n, o the run options)
- `l / o / Right` - A request: open it in its tab (with flows: asks which flow first); a collection or folder: fold or unfold it
- `h / Left` - Fold the open collection or folder, else go to the row's parent
- `zR / zM / za` - Open / close every collection and folder; fold the row ([http] tree_start: how the tree starts)
- `n / N` - A new blank request / a new folder in the cursor's folder (asks the name)
- `a` - Save the working request (the tab in front: URL, headers, body) as a new request in the cursor's folder (asks the name)
- `c` - Clone the request (asks the name, `<name> copy`)
- `r` - Rename the collection, folder or request
- `m` - Move the request to another folder or collection (a picker)
- `d` - Delete the collection, folder or request (y / n)
- `J / K` - Move the request or folder down / up among its siblings
- `y / p` - Yank the request; paste it at the cursor (into any collection)
- `I` - Import a collection or a curl: a picker of the clipboard's curl (a flow when it matches a saved request) or a file or folder - Postman v2.1, Bruno, OpenAPI 3, Insomnia v4, HAR 1.2 or curl (link y / n keeps a Bruno folder in sync)
- `X` - Export the collection: a picker of Bruno folder, Postman v2.1, OpenAPI 3 or hurl, then the path
- `e` - A collection or folder: edit what its requests inherit - auth, headers, vars - as .bru text in the vim buffer (:w saves)
- `v` - The collection's vars in a grid under the tree (w saves, r reverts, h back)
- `w` - Save the collection vars' unsaved edits
- `R` - Re-read a linked collection's folder (+added ~updated -removed)
- `C` - The HTTP profile's cookie jar (the sidebar's Cookies view)
- `H / L` - Previous / next sidebar view: Collections, Profiles, Cookies
### HTTP - tree form (c / r / n / N / import path)
- `type` - Type into the field (paste works); Left / Right / Home / End move, Backspace / Delete erase; on a choice or yes / no field, t / Left / Right change it (y / n set a yes / no)
- `Enter` - Clone, rename, create or import with what is typed (a problem keeps the form open and says why)
- `Tab / Down  S-Tab / Up` - Next / previous field
- `Esc` - Close the form, nothing done
### HTTP - move to (m)
- `j / k  g / G` - Move through the rows
- `Enter` - Move the request into the folder or collection under the cursor
- `Esc / q` - Close the picker, nothing done
### HTTP - import picker (I in the tree)
- `1` - The clipboard's curl: the import form (a flow of the request it matches, or a new request)
- `2` - A path form: a Postman, Bruno, OpenAPI, Insomnia, HAR or curl file, or a Bruno folder
- `j / k  g / G` - Move through the rows
- `Enter / l / 1-9` - Take the row under the cursor; a digit takes that row at once
- `Esc / q` - Close the picker, nothing done
### HTTP - export format (X)
- `1-4` - Bruno folder, Postman v2.1, OpenAPI 3 or hurl; then a form asks the path
- `j / k  g / G` - Move through the rows
- `Enter / l / 1-9` - Take the row under the cursor; a digit takes that row at once
- `Esc / q` - Close the picker, nothing done
### HTTP - collection vars (v)
- `j / k  gg / G` - The collection's vars; PgUp / PgDn a page
- `Enter` - Edit the value (a hidden secret starts empty: Esc keeps it)
- `a` - Add a var
- `d` - Delete the var, or the V range (y confirms)
- `y / p` - Yank the real value; paste a value, or .env lines as new vars
- `V` - Start / end a range (j / k extend it); Esc clears it
- `S / v` - Toggle secret; reveal / hide the value
- `zc / zo / za` - Close / open / toggle the section's fold
- `w / r` - Save the grid's edits into the collection / drop them
- `h / Left / Esc` - Back to the tree
### HTTP - providers
- `j / k  g / G` - Rows of the providers list (the shown ones); k on the tree's first row comes up here, j past the last goes back
- `m / Enter` - On the providers head: list the providers from Valkey ([http.providers]), or collapse the list (the head then reads + providers)
- `Enter / l / o` - A provider: put its body into the runprovider request (the tab in front, another open tab, or the first in a collection) - its saved entry, else a sample from its schema; the tab is marked modified, nothing is saved
- `s` - Save the runprovider request's current body (and its own security_context header, if it sets one) as this provider's entry: saved beside its name. Without one, security_context comes from [http.providers]
- `d` - Delete this provider's saved entry (y deletes, any other key keeps it)
- `/` - Narrow the provider rows (any case); Enter keeps the filter, Esc clears it
- `r / R` - Read the provider keys from Valkey (and the saved entries) again; the filter stays
- `Esc` - Clear a kept filter
- `] / [` - Leave the sidebar
### HTTP - providers filter (/)
- `type` - Narrow the provider rows (any case); Backspace erases
- `Enter` - Keep the filter and give the keys back to the list
- `Esc` - Clear the filter
### HTTP - flows
- `j / k  g / G` - Rows of the Flows block; k on the tree's first row comes up here, k on its head goes up to the providers, j past the last goes back to the tree
- `m / Enter` - On the flows row: fold or unfold the list of flows (every collection's)
- `Enter / l / o` - A flow: open the request it fills with it applied - its vars as request vars, its body, its headers; the tab is marked modified, nothing is saved. Filling two (executeflow, previewWorkflow): asks which
- `d` - Delete the flow (y deletes, any other key keeps it)
- `a` - Requests saved with a flow id typed in (executeFlow/<id>) become flows named after the id: a store backup first, each request deleted once its flow reads back (y asks first)
- `/` - Narrow the flow rows by name, collection or flow id (any case); the head reads (2 of 5); Enter keeps the filter, Esc clears it
- `r / R` - Read the flows from the store again; the filter stays
- `Esc` - Clear a kept filter
- `] / [` - Leave the sidebar
### HTTP - flows filter (/)
- `type` - Narrow the flow rows by name, collection or flow id (any case); Backspace erases
- `Enter` - Keep the filter and give the keys back to the list
- `Esc` - Clear the filter
### HTTP - flow's request
- `j / k  g / G` - The requests the flow fills
- `Enter / l / 1-9` - Open that request with the flow applied (the tab marked modified, nothing saved)
- `Esc / q` - Close the picker, nothing opened
### HTTP - Profiles list
- `Enter` - Make the profile under the cursor this session's app profile (@); the HTTP profile follows it unless pinned
- `s` - Pin it as the HTTP profile only, for {{KEY}} and cookies in this tab (*); the app profile stays
- `=` - Un-pin: the HTTP profile follows the app profile again
- `n` - A new profile (asks its name)
- `l / Right` - Edit its vars in the grid below
- `j / k  gg / G` - The profiles (@ the app profile, * the HTTP pin)
- `w / r` - Save the profile's edits (history kept) / drop them
- `R` - The profile as raw .env text (# [http] / # [env]); :w parses and saves
- `I / E` - Import a .env file into the profile / export its http, env or both parts
- `C / D` - Clone the profile / delete it (history keeps it)
- `H / L` - Previous / next sidebar view: Collections, Profiles, Cookies
- `Esc` - Back to the Collections view
### HTTP - Profiles grid
- `j / k  g / G` - The vars, [http] then [env] (section headers included); Home / End too, PgUp / PgDn a page
- `Enter` - Edit the value (a hidden secret starts empty: Esc keeps it); on a header, fold
- `a` - Add a var under the cursor's section; in a profile, w then adds the new key, empty and (unset), to every other profile but shared
- `d` - Delete the var, or the V range (y confirms)
- `y / p` - Yank the real value (a V range: KEY=value lines); paste a value, or .env lines as new vars
- `V` - Start / end a range (j / k extend it); Esc clears it
- `S / v` - Toggle secret on the var or range; reveal / hide the value (this view only)
- `zc / zo / za` - Close / open / toggle the section's fold
- `I / E` - Import a .env file (asks http or env; http in the name picks http) / export http, env or all to a .env file
- `n / C / D` - A new profile / a copy of this one / delete it
- `w / r` - Save the grid's edits (history kept) / drop them
- `R` - Raw .env text (# [http] / # [env])
- `h / Left / Esc` - Back to the profile list (Esc clears a range first)
### HTTP - profile raw .env (R)
- `vim keys` - A full vim buffer: both parts under # [http] / # [env] markers
- `:w / :wq` - Parse and save (bad lines refused by their number) / and close
- `q / Esc / :q` - Close when clean
- `:q!` - Close, dropping the edits
### HTTP - Cookies
- `j / k  gg / G` - The cookies, by domain, path and name
- `v` - Show / mask the values (masked again when you leave)
- `e / Enter` - Edit the cookie: name, value, domain, path, expiry, secure, http only
- `n` - Add a cookie to the jar
- `d` - Delete the cookie under the cursor
- `D` - Delete every cookie of its domain
- `X` - Delete every cookie of the profile (y / n)
- `H / L` - Previous / next sidebar view: Collections, Profiles, Cookies
- `Esc` - Back to the Collections view
### HTTP - URL bar
- `e / Enter` - Edit the URL (on the method, Enter picks the next method)
- `h / l  Left / Right` - Focus the method / the URL
- `m / M` - Next / previous method: GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS, WS (a WebSocket)
- `j / Down` - Down to the request pane (k at its top comes back)
- `I` - Import the clipboard's curl: a form that makes it a flow of the saved request it matches (a flow when it matches), or a new request
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Params / Headers
- `j / k  gg / G` - Move between the rows
- `a` - Add a row
- `e / Enter` - Edit the cell under the column cursor
- `Left / Right` - The key / value column (past either one: the next sub-tab)
- `m` - Turn the row on / off ([x])
- `dd` - Delete the row
- `dimmed rows` - Headers from the folder or collection (from <folder>); a header of the same name here wins
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - Headers token preset row
- `t / Enter` - The request's token preset: off, then each preset of the profile
- `f` - The preset's token: the cached one while it is good, else a new one
- `o` - Clear the cached tokens (o then f fetches a new one)
- `j / Down` - Down to the headers
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Body
- `t / T` - Next / previous body kind: None, Raw, JSON, Form, Multipart, GraphQL
- `e / Enter` - Raw / JSON: edit the body in the vim buffer (highlighted by Content-Type); GraphQL: the query; Form / Multipart: the row's cell
- `c` - Raw: edit the body's Content-Type; Multipart: the part's
- `q` - GraphQL: edit the query
- `v` - GraphQL: edit the variables (JSON)
- `j / k  gg / G` - Form / Multipart: move between the rows
- `a` - Form / Multipart: add a row (a part opens on its name)
- `m` - Form / Multipart: turn the row on / off
- `dd` - Form / Multipart: delete the row
- `f` - Multipart: the part is a file path or text
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Auth
- `t / T` - Next / previous auth: None, Inherit (the folder's, else the collection's), Bearer, Basic, API key, OAuth 2.0, Digest, NTLM, AWS SigV4
- `j / k` - Move between the fields
- `e / Enter` - Edit the field. On a choice row: API key's Header / Query, OAuth's grant, preset or PKCE
- `Left / Right` - OAuth 2.0, on the Preset token row: the previous / next token preset
- `f` - Fetch a token (OAuth 2.0, any grant); with a preset: its cached token while it is good, else a new one
- `o` - Clear the stored access / refresh tokens and the preset's cached one (o then f fetches a new one)
- `gg` - OAuth 2.0 authorization code: build the auth URL and copy it (on the Grant row: the top)
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Settings
- `j / k` - Timeout, Follow redirects, Max redirects
- `e / Enter` - Edit the timeout / the max redirects (digits); on Follow redirects: turn it on / off
- `t` - On Follow redirects: turn it on / off
- `profile keys` - _timeout_ms _redirects _proxy _tls_verify, and _client_cert _client_key _ca_cert (mutual TLS, a private CA), in the profile's http part override these; the sub-tab shows what is in force
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Scripts
- `j / k` - The pre-request, post-response and tests blocks
- `e / Enter` - Edit the block in the vim buffer (JavaScript or Python); node / python3 from $PATH run it, its output in the response's Logs
- `t` - JavaScript / Python for the block (tests run in the post script's language)
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Assert
- `e / Enter` - Edit the request's assertions (checks) in the vim buffer, one per line - status == 200, time < 500ms, body.items[0].id exists, headers.x-id matches ^\d+$ - and :wq applies them
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Vars
- `e / Enter` - Edit the request's vars in the vim buffer: vars:pre-request (they win over every profile and collection var) and vars:post-response (a res. path such as res.body.token, written into the HTTP profile)
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - request Docs
- `e / Enter` - Edit the request's notes (markdown) in the vim buffer
- `h / l  Tab / S-Tab  H / L` - Previous / next request sub-tab: Params, Headers, Body, Auth, Settings, Scripts, Assert, Vars, Docs; k at the top goes up to the URL bar
- `S` - Save the request (other windows follow a saved request; unsaved edits stay in this window)
- `s / w / n` - Send the request; w: send it once with another auth (a picker: as saved, a token preset, a pasted token); n: the request's entries (send once with one, fill the tab, save the tab as one)
### HTTP - editing a field
- `type` - Type into the field; paste works (a curl pasted into the URL fills the request)
- `Esc / Enter` - Stop editing (the text stays)
- `Left / Right  Home / End` - Move the cursor
- `Backspace / Delete` - Erase a character
### HTTP - editing a key / value cell
- `type` - Type into the cell; paste works
- `Tab / S-Tab` - Swap to the row's other cell (key <-> value)
- `Esc / Enter` - Stop editing (the text stays)
- `Left / Right  Home / End` - Move the cursor
- `Backspace / Delete` - Erase a character
### HTTP - editing a multipart part
- `type` - Type into the cell; paste works
- `Tab / S-Tab` - Next / previous column: name, value (text or file path), Content-Type
- `Esc / Enter` - Stop editing (the text stays)
- `Backspace / Delete` - Erase a character
### HTTP - editing a number (Settings)
- `0-9` - Type the timeout (ms) / the max redirects
- `Backspace` - Drop the last digit
- `Esc / Enter` - Stop editing
### HTTP - body editor
- `vim keys` - A full vim buffer, highlighted for what it holds (JSON, GraphQL, JavaScript, Python, .bru)
- `:w` - Write the text into the request (a JSON body that does not parse is still applied; the status says where)
- `:wq / :x` - Write and close
- `=` - Re-indent JSON at 2 spaces, key order kept (normal mode)
- `q / Esc / :q` - Close when clean (dirty: it stays open and says so)
- `:q!` - Close, dropping the edits
### HTTP - send with auth (w)
- `1` - Send with the request's own auth (what it is says on the row)
- `2-9` - Send once with that token preset; the last row: paste a token (a masked form) - this send only, nothing saved
- `j / k  g / G` - Move through the rows
- `Enter / l / 1-9` - Take the row under the cursor; a digit takes that row at once
- `Esc / q` - Close the picker, nothing done
### HTTP - paste a token (w)
- `type / paste` - The bearer token (masked)
- `Enter` - Send the request once with it (nothing saved)
- `Esc` - Close the form, nothing sent
### HTTP - entries (n)
- `j / k  g / G` - Rows: As saved, then each entry (flow) that applies to this request
- `Enter` - Send the request with the entry under the cursor (its vars, body, headers) - this send only, the tab is not changed; As saved sends it as it is
- `o` - Fill the tab with the entry: its vars as request vars, its body, its headers; the tab is marked modified, nothing is saved (S saves)
- `s` - Save the open tab as an entry (asks a name): its request vars, its body when it differs from the saved request's, its headers that differ; Authorization / Cookie / Host / Content-Length are left out
- `d` - Delete the entry under the cursor (y deletes, any other key keeps it)
- `/` - Narrow the rows by name or var (any case); Enter keeps the filter, Esc clears it
- `Esc / q` - Close the picker (Esc clears a kept filter first)
### HTTP - flows on open
- `j / k  g / G` - Rows: As saved, then each flow that applies to the request just opened
- `Enter / o` - Put the flow into the tab: its vars as request vars, its body, its headers; the tab is marked modified, nothing is saved. As saved: the request as it is
- `d` - Delete the flow under the cursor (y deletes, any other key keeps it)
- `/` - Narrow the rows by name or var (any case); Enter keeps the filter, Esc clears it
- `Esc / q` - Close the picker: the request as saved (Esc clears a kept filter first)
### HTTP - import curl (I)
- `t / Left / Right` - On the collection row: the next / previous collection; the verdict follows (a flow of a request, a new request, or the nearest request and why it does not match)
- `type` - The flow's (entry's) name, or the new request's; it starts as the verdict's and follows it until you type
- `t / y / n` - On the replace row: overwrite a flow (or request) of that name
- `Tab / Up / Down` - Next / previous field
- `Enter` - Save it: a flow (selected in the Flows block; Enter there opens it), or a new request opened in its tab; never an Authorization header
- `Esc` - Close the form, nothing saved
### HTTP - response
- `Tab / S-Tab  H / L` - Body, Headers, Cookies, Logs
- `h j k l  w b e  0 ^ $` - vim motions over the body, read-only (W B E too; counts: 3j); Home / End the first / last line
- `gg G  { }  %  PgUp PgDn  zz` - Top / bottom, paragraphs, the matching bracket, a page, centre the line
- `za zo zc  zM zR` - Toggle / open / close the JSON fold here; close / open every fold
- `zh / zl` - Scroll the body left / right
- `/ ?  n N` - Search the whole body forward / backward (smart case, the count in the title); next / previous match
- `v / V  y` - Select characters / lines, y copies them (Esc clears); y + a motion copies that
- `yy` - Copy the line (on a closed fold: the whole block)
- `Y` - Copy the whole body
- `yh / yc` - Copy the response headers / the request as curl
- `yC` - Copy the request as code: a picker of fetch, Python requests, HTTPie, Go net/http, Rust reqwest or hurl
- `f` - The response over the whole tab (f / q / Esc back)
- `.` - A JSON body: show the value at a path such as .data.items[0] (. or Esc: the whole body)
- `x` - A JSON body: save the value on the line as a profile var (a form: key, value, http / env part)
- `o` - Open the body in the Editor tab as a scratch buffer
- `s` - Write the body to a new file (a path form)
- `+` - Save the response as a named example on its saved request
- `D` - Diff the response against another: a picker of this request's last 20 responses (history) and its examples
- `Esc` - Stop a streaming (chunked / SSE) body, what arrived stays; else clear the selection, the search, then the JSON filter
### HTTP - response search (/ ?)
- `type` - The text to find (smart case); Backspace erases
- `Enter` - Go to the next (/) or previous (?) match; n / N then step
- `Esc` - Drop the query
### HTTP - JSON filter (.)
- `type` - A path such as .data.items[0] or .name; Backspace erases
- `Enter` - Show only the value at the path (. alone: the whole body)
- `Esc` - Close the line, the view unchanged
### HTTP - response form (s / + / x)
- `type` - Type into the field (paste works); Left / Right / Home / End move, Backspace / Delete erase; on a choice or yes / no field, t / Left / Right change it (y / n set a yes / no)
- `Enter` - Write the body to the path / save the example under the name / set the profile var
- `Tab / Down  S-Tab / Up` - Next / previous field
- `Esc` - Close the form, nothing done
### HTTP - diff against (D)
- `rows` - This request's last 20 responses from the history, newest first, then its saved examples
- `j / k  g / G` - Move through the rows
- `Enter / l / 1-9` - Take the row under the cursor; a digit takes that row at once
- `Esc / q` - Close the picker, nothing done
### HTTP - response diff
- `j / k  gg / G  PgUp PgDn` - The diff's rows
- `n / N` - Next / previous hunk
- `< / >` - Diff against the previous / next response of the picker's list
- `D` - Swap the two sides
- `f` - The diff over the whole tab
- `q / Esc` - Back to the response
### HTTP - copy as code (yC)
- `1-6` - fetch (JavaScript), Python requests, HTTPie, Go net/http, Rust reqwest, hurl; {{KEY}} resolved as a send would
- `j / k  g / G` - Move through the rows
- `Enter / l / 1-9` - Take the row under the cursor; a digit takes that row at once
- `Esc / q` - Close the picker, nothing done
### HTTP - WebSocket (method WS)
- `s` - With the method WS, send connects the socket; the response pane shows the messages
- `i` - Type a message (while the socket is open)
- `Esc` - Close the socket and the WebSocket view
- `] / [` - Leave the response pane
### HTTP - WebSocket message (i)
- `type` - The message; Backspace erases, paste works. The tab's own letters s S x y Y v A E I ' ] [ } { act instead of being typed: paste text that holds them
- `Enter` - Send the message
- `Esc` - Stop typing (the socket stays open)
### HTTP - history (')
- `j / k  g / G` - The sends, newest first
- `Enter / l` - Load the request and its response into the request tab
- `/` - Search method, URL, status, date, request, collection and the bodies (every word must match; filters as you type, Enter keeps it)
- `f` - Show one collection's sends; again for the next, then all
- `d` - Delete the entry
- `X` - Clear the whole history (y clears, any other key keeps it)
- `Esc` - Clear the search and the collection filter, then close
- `q / '` - Close the history
### HTTP - history search (/)
- `type` - Filter the sends as you type; Backspace erases
- `Enter` - Keep the search and give the keys back to the list
- `Esc` - Drop what was typed (a kept search stays)
### HTTP - runner
- `j / k  g / G` - The steps of the run: pass when every check passed (no checks: a status below 400)
- `Enter` - Open the step's request in its tab
- `H / L` - The previous / next run (the last 20 are kept this session)
- `s` - Write the run as JUnit XML (.xml) or JSON (.json) (a path form)
- `Esc` - Stop a running run, else close the view
- `q` - Close the view (a run keeps going; gr reopens it)
### HTTP - run? (Enter on a collection or folder)
- `y` - Run every request in it, in order, once
- `o` - Run options: iterations, a CSV / JSON data file ({{column}} vars per row), a delay, bail on the first failure
- `n / Esc` - Do not run
### HTTP - form (cookie, run options, report or export path)
- `type` - Type into the field (paste works); Left / Right / Home / End move, Backspace / Delete erase; on a choice or yes / no field, t / Left / Right change it (y / n set a yes / no)
- `Enter` - Save the cookie / run / write the report / export (a problem keeps the form open and says why)
- `Tab / Down  S-Tab / Up` - Next / previous field
- `Esc` - Close the form, nothing done
### HTTP - name prompt (A / a / v)
- `type` - The new collection's, request's or profile's name; Backspace erases, paste works
- `Enter` - Create it
- `Esc` - Nothing created
### HTTP - confirm (d / x / X)
- `y` - Delete the tree row / close the tab with its unsaved edits / clear the cookie jar / delete the provider's entry
- `n / Esc` - Keep it (a provider entry's delete: any other key keeps it)

## Cloud
### Cloud - Valkey keys
- `j / k` - Keys (type and TTL fill in for the rows on screen); the value shows in the detail once the cursor rests
- `Enter / l` - The key's value in the detail
- `/` - Filter by name live; Enter keeps it and makes it the SCAN MATCH (a bare word is *word* inside the namespace, user:* as written), Esc clears
- `?` - Search the values of the listed keys, ignoring case, up to [cloud] value_search_max_keys (Enter starts, Esc cancels; F1 is help here)
- `A` - The Adapt view on the provider whose hash is under the cursor (a hash with metadata.provider_id) - its only way in; Esc / [ back
- `w` - SCAN again and re-read the open value every [cloud] valkey_watch_secs (5 s); w again, or leaving the view, stops
- `G / m` - G (End): the last row, and keep loading pages until there are no more (100,000 rows at most; Esc stops); m: the next page now (reaching the end loads it too)
- `g / PgUp / PgDn` - First row; a page up / down (Home too)
- `y` - Copy the key
- `s` - Export the listed keys as {key, type, ttl, value}
- `R` - New keys: SCAN the pattern again (cursor on its key, filter and badges kept) and the open value in place
- `Esc` - Stop a running value search / G / export; else drop the value-search hits, then the filter and its SCAN MATCH
- `h / Left / Backspace` - The left pane
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Valkey connections and namespaces
- `j / k` - Connections ([aws], [manual]; @ = this session's), then the namespace tree
- `Enter / l` - A connection: connect (an [aws] cache with IAM auth as VALKEY_USER - the profile's, else shared's) and list its first namespace, never every key. A collapsed namespace: expand it; an open or leaf one, or * all keys: list its keys
- `h / Left / Backspace` - Collapse the namespace node, or its parent
- `n` - Add a Valkey connection, in the section under the cursor ([aws] or [manual]): the connection form; Enter on it connects
- `e` - A [manual] connection: the form, prefilled; an [aws] row: its ELASTICACHE_CACHES entry (alias, host, port); the profile's own: open the profile in Settings
- `d` - Remove the [manual] connection / the [aws] entry from the profile (y confirms); the profile's own one: e edits it
- `/` - Filter connections and namespaces live (every node, open or not)
- `?` - To the keys, searching the values of the listed keys
- `g / G / PgUp / PgDn` - First / last row; a page up / down (Home / End too)
- `y` - Copy the namespace / the connection's name (never its URL)
- `R` - The connections and the profile (its ELASTICACHE_CACHES), then the keys and the open value; the connection, cursors, expanded nodes and pattern stay
- `Esc` - Clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - detail
- `h j k l w b e W B E 0 ^ $` - vim motions over what is shown (read-only); counts: 3j, 2w
- `gg G { } % PgUp PgDn zz` - Top / bottom ({n}G: line n), paragraphs, the matching bracket, a page, the cursor line centred
- `Home / End` - The first / last line
- `/ ? n N` - Search forward / back (smart case; the count is in the title); next / previous hit
- `v V y  yy  Y` - Select chars / lines and copy them; the line (y + a motion: yw, y$); the whole text
- `z a / z o / z c / z M / z R` - Fold the JSON block: toggle / open / close / all / none
- `f / q` - The detail over the whole tab (f, q or Esc back)
- `.` - JSON: the value at a path (.a.b[0], ["a b"]; . alone clears). A Valkey table: only the rows whose field / index / score / id holds the text (empty shows all)
- `Enter` - A Valkey table row (hash field, list / set element, sorted-set member, stream entry): its value full size, pretty when JSON (Esc back to the table)
- `m` - An S3 object: read the next 1 MB; a Valkey list / set / sorted set: the next 200 elements
- `r` - A DynamoDB item: raw attribute-typed JSON / plain
- `s` - Export the value / the S3 object (the whole body) / the item
- `R` - The value again; Valkey: in place, the . filter, row filter, zoomed row, search and place re-applied ((key gone) when it is)
- `z h / z l` - Scroll 8 columns left / right (the view also follows the cursor)
- `h at col 0 / Backspace / [` - Back to the list (digits are counts here: [ first to switch views)
- `Esc` - A selection, then the search, a . filter, a zoomed row, a row filter, full size; then back to the list
### Cloud - S3 buckets
- `j / k` - Buckets (S3_BUCKETS or AWS_S3_BUCKET_PREFIXES name them: never listed then)
- `Enter / l` - List its objects in the middle
- `/` - Filter by name live (Enter keeps, Esc clears)
- `g / G / PgUp / PgDn` - First / last row; a page up / down (Home / End too)
- `y` - Copy the bucket's name
- `R` - List the buckets again
- `Esc` - Clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - S3 objects
- `j / k` - Prefixes and objects
- `Enter / l` - A prefix: into it; an object: its body in the detail
- `h / Left / Backspace` - Up a prefix (the parent's cursor comes back); at the top, the buckets
- `/` - Filter by name live (Enter keeps, Esc clears)
- `G / m` - G (End): the last row, and keep loading pages until there are no more (100,000 rows at most; Esc stops); m: the next page now (reaching the end loads it too)
- `g / PgUp / PgDn` - First row; a page up / down (Home too)
- `y` - Copy s3://bucket/key
- `s` - Export the listing
- `D / P` - Delete the object / put a local file of at most 5 MB ([cloud] allow_writes; y confirms)
- `R` - List this prefix again
- `Esc` - Stop a running G / export; else clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - DynamoDB tables
- `j / k` - Tables (DYNAMODB_TABLES or AWS_DYNAMODB_TABLES name them: never listed then)
- `Enter / l` - Scan its items into the middle
- `Q` - Query the open table or one of its indexes (the query form)
- `/` - Filter by name live (Enter keeps, Esc clears)
- `g / G / PgUp / PgDn` - First / last row; a page up / down (Home / End too)
- `y` - Copy the table's name
- `R` - List the tables again
- `Esc` - Clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - DynamoDB items
- `j / k` - Items of the scan / filter / query
- `Enter / l` - The item in the detail (r there: raw typed JSON)
- `/` - Filter the items by any attribute's text live; Enter on an expression (status = "a" AND age > 3) scans with it
- `Q` - Query the table or an index: key condition, filter, limit, order, consistent
- `G / m` - G (End): the last row, and keep loading pages until there are no more (100,000 rows at most; Esc stops); m: the next page now (reaching the end loads it too)
- `n` - The next page now, as m (LastEvaluatedKey; a query's next page)
- `g / PgUp / PgDn` - First row; a page up / down (Home too)
- `y` - Copy the item as JSON
- `s` - Export all / the selected items as jsonl / csv
- `D / P` - Delete the item / put one as DynamoDB JSON ([cloud] allow_writes; y confirms)
- `R` - Run the scan / filter / query again, the cursor kept
- `Esc` - Stop a running G / export; else clear the text filter, then the query / filter expression
- `h / Left / Backspace` - Back to the tables
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - DynamoDB query form (Q)
- `t / Left / Right` - index (the table or a GSI / LSI), sort-key condition, order
- `type` - Key values ("..." forces a string; else the key's type), filter expression, limit
- `y / n` - Consistent read on / off (table and LSI)
- `Tab / S-Tab / Down / Up` - Move between the fields
- `Enter` - Run it: the items pane shows the results (n: the next page)
- `Esc` - Nothing changes
### Cloud - Vault applications
- `a` - Type an application (ap number): Enter lists it and keeps it for the session
- `Enter / l` - List the application (a typed one, or one under --- all ---)
- `d` - Forget the typed application under the cursor
- `/` - Filter the list live
- `g / G / PgUp / PgDn` - First / last row; a page up / down (Home / End too)
- `y` - Copy the application's name
- `R` - A new Vault login, then the top level and the open application
- `Esc` - Clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Vault secrets
- `j / k` - Folders (+ / -) and secrets of the application
- `Enter / l` - A folder: expand it (one LIST); a secret: its keys, values masked
- `h / Left / Backspace` - Collapse the folder, or its parent; at the top, the applications
- `/` - Filter the loaded folders and secrets
- `a` - Type another application
- `g / PgUp / PgDn` - First row; a page up / down (Home too)
- `y` - Copy the path (never a value)
- `R` - LIST the application and every opened folder again
- `Esc` - Clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Vault secret
- `v` - Reveal / mask the value under the cursor (until you leave the secret)
- `V` - Reveal / mask every value of this secret
- `yy` - Copy the real value of the revealed row under the cursor
- `Y` - Copy every key and value - refused while anything is masked
- `[ / ]` - The previous / next version of the secret
- `m` - The metadata JSON (m again: the values, masked)
- `h j k l w b e W B E 0 ^ $` - vim motions over what is shown (read-only); counts: 3j, 2w
- `/ ? n N` - Search forward / back (smart case; the count is in the title); next / previous hit
- `f / q` - The detail over the whole tab (f, q or Esc back)
- `R` - Read the secret again
- `h at col 0 / Backspace / Esc` - Back to the tree (the values are masked again)
### Cloud - Vault application prompt (a)
- `type` - The ap number (e.g. ap000001)
- `Enter` - List it (LIST <kv>/metadata/<ap>/) and keep it for the session
- `Esc` - Nothing changes
### Cloud - Lambda functions
- `j / k` - Functions: name, runtime, memory, timeout, last modified (LAMBDA_FUNCTIONS names them: never listed then)
- `Enter / l` - Open the function: Config, Environment, Tags, Versions, Aliases, Policy, Logs load at once
- `/` - Filter by name / runtime live
- `g / G / PgUp / PgDn` - First / last row; a page up / down (Home / End too)
- `y` - Copy the function's name
- `s` - Export the function list as JSON
- `R` - List the functions again
- `Esc` - Clear the filter
- `] / [` - Next / previous pane: left, middle, then the detail once something is open
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Lambda sections
- `j / k` - Config, Environment, Tags, Versions, Aliases, Policy, Logs: shown in the detail (... loading, ! failed, - not permitted / none)
- `Enter / l / ]` - Into the section's detail
- `s` - Export the section as shown (the environment masked)
- `y` - Copy the function's name
- `R` - Read every section of the function again
- `h / Left / Backspace / [` - Back to the functions
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Lambda detail
- `h j k l w b e W B E 0 ^ $` - vim motions over what is shown (read-only); counts: 3j, 2w
- `gg G { } % PgUp PgDn zz` - Top / bottom ({n}G: line n), paragraphs, the matching bracket, a page, the cursor line centred
- `Home / End` - The first / last line
- `/ ? n N` - Search forward / back (smart case; the count is in the title); next / previous hit
- `v V y  yy  Y` - Select chars / lines and copy them; the line (y + a motion: yw, y$); the whole text
- `z a / z o / z c / z M / z R` - Fold the JSON block: toggle / open / close / all / none
- `f / q` - The detail over the whole tab (f, q or Esc back)
- `.` - The value at a path (.Runtime; . alone clears)
- `s` - Export the section as JSON
- `R` - Read the shown section again
- `h at col 0 / Backspace / [ / Esc` - Back to the sections (digits are counts here: [ first to switch views)
### Cloud - Lambda environment
- `v` - Reveal / mask the value under the cursor (until you leave the section)
- `V` - Reveal / mask every value of the environment
- `yy` - Copy the real value of the revealed row under the cursor
- `Y` - Copy every key and value - refused while anything is masked
- `s` - Export the environment as JSON: masked values stay masked
- `h j k l w b e W B E 0 ^ $` - vim motions over what is shown (read-only); counts: 3j, 2w
- `/ ? n N` - Search forward / back (smart case; the count is in the title); next / previous hit
- `f / q` - The detail over the whole tab (f, q or Esc back)
- `R` - Read the function (GetFunction) again
- `h at col 0 / Backspace / [ / Esc` - Back to the sections (the values are masked again)
### Cloud - Lambda logs
- `R` - Read the last log lines again ([cloud] lambda_log_lines, FilterLogEvents)
- `/ ? n N` - Search forward / back (smart case; the count is in the title); next / previous hit
- `h j k l w b e W B E 0 ^ $` - vim motions over what is shown (read-only); counts: 3j, 2w
- `gg G { } % PgUp PgDn zz` - Top / bottom ({n}G: line n), paragraphs, the matching bracket, a page, the cursor line centred
- `v V y  yy  Y` - Select chars / lines and copy them; the line (y + a motion: yw, y$); the whole text
- `f / q` - The detail over the whole tab (f, q or Esc back)
- `s` - Export the lines to a .log file
- `h at col 0 / Backspace / [ / Esc` - Back to the sections (digits are counts here: [ first to switch views)
### Cloud - Adapt sections (A on a Valkey key)
- `j / k` - Provider, Access, Installs, Runtime, People, Cache, Health (the items in the middle)
- `Enter / l / ]` - Into the section's items
- `s` - The joined provider JSON (secrets masked), or what the detail shows
- `y` - Copy the provider id
- `R` - Read the hash and every store again
- `/` - Filter the sections
- `Esc / [` - Back to the view Adapt was opened from (Esc clears a filter first)
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Adapt items
- `j / k` - Versions, roles, installs, segments, people, hash fields, flags: shown in the detail (a version's mappings start folded: z a opens them)
- `Enter / l / ]` - Into the item's detail
- `d` - A numbered version: its mappings against LATEST (Esc back)
- `/` - Filter the items
- `y` - Copy the row (a user / install: its id)
- `s` - The joined provider JSON (secrets masked), or what the detail shows
- `R` - Read the hash and every store again
- `h / Left / Backspace / [` - Back to the sections
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Adapt detail
- `h j k l w b e W B E 0 ^ $` - vim motions over what is shown (read-only); counts: 3j, 2w
- `gg G { } % PgUp PgDn zz` - Top / bottom ({n}G: line n), paragraphs, the matching bracket, a page, the cursor line centred
- `/ ? n N` - Search forward / back (smart case; the count is in the title); next / previous hit
- `v V y  yy  Y` - Select chars / lines and copy them; the line (y + a motion: yw, y$); the whole text
- `z a / z o / z c / z M / z R` - Fold the JSON block: toggle / open / close / all / none
- `d` - A numbered version: its mappings against LATEST (Esc back)
- `f / q` - The detail over the whole tab (f, q or Esc back)
- `s` - The joined provider JSON (secrets masked), or what is shown
- `h at col 0 / Backspace / Esc` - Back from a diff, then to the items
### Cloud - list filter and value search
- `type` - The filter (applied live) or the value search's text
- `Enter` - Keep the filter (Valkey keys: also the SCAN MATCH; DynamoDB items: an expression scans) / run the value search
- `Backspace` - Erase the last character
- `Esc` - Clear the filter / drop the search
### Cloud - Valkey connection form (n / e)
- `type` - Fields: alias, section, host, port, user, password, timeout ms, TLS, IAM auth, cache name, serverless. [aws] takes alias, host, port (the rest follow from the cache); [manual] also user, password (kept unless typed), timeout ms, TLS
- `t / Left / Right` - The section [aws] / [manual], or a [x] toggle; y / n set a toggle
- `Tab / S-Tab / Down / Up` - Move between the fields (a greyed one is fixed by the section)
- `Enter` - [aws]: the entry [alias=]host[:port] in the profile's ELASTICACHE_CACHES (IAM auth, TLS); [manual]: a stored connection
- `Esc` - Nothing changes
### Cloud - put form (P)
- `type` - S3: the local file and the key; DynamoDB: the item as DynamoDB JSON
- `Tab / S-Tab / Down / Up` - Move between the fields
- `Enter` - Put it (y confirms)
- `Esc` - Nothing changes
### Cloud - export (s)
- `type` - The file to write (relative to the session's directory)
- `t / Left / Right` - A choice: the format, all or the selected items
- `Tab / S-Tab / Down / Up` - Move between the path and the choices
- `Enter` - Write it (an existing file asks first; Esc stops a long one)
- `Esc` - Nothing changes
### Cloud - confirm
- `y` - Do it
- `any other key` - Nothing changes
### Cloud - Valkey: no connection yet
- `n` - Add a Valkey connection: [aws] (an ElastiCache cache into the profile's ELASTICACHE_CACHES: TLS, IAM auth) or [manual] (user / password, TLS toggle)
- `e` - Open the profile in the Settings tab (its cloud credentials)
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - not configured (S3, DynamoDB, Vault, Lambda)
- `e` - Open the profile in the Settings tab to set the keys
- `R` - Try the login again
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs
### Cloud - Adapt not configured
- `e` - Open the profile in the Settings tab (its cloud credentials)
- `R` - Try the login again
- `Esc / [` - Back to the view Adapt was opened from
- `1 - 5` - Valkey / S3 / DynamoDB / Vault / Lambda: keys, buckets, tables, secrets, functions (a function's config, environment, logs); Adapt has no digit (A on a Valkey key); <leader> N still jumps tabs

## Notes
### Notes - browse
- `j / k` - Cursor in the list (Down / Up too)
- `n` - A new note in the inline vim editor; with notes in the [notes] templates category, pick a template first
- `e` - Edit the selected note
- `l / Enter / Right` - Focus the detail: the note in a read-only vim viewer
- `h / Left` - Focus the list
- `b` - Focus the Links section: backlinks with their lines, Related notes and code
- `/` - Full-text search over titles, bodies, tags and categories (every word as a prefix), best match first with a snippet on each row; a title filter when the store has no text index
- `t / C` - Filter by tag / by category: the notes whose tag or category path holds the text
- `s` - Search every note by meaning
- `d` - Move the note to the trash at once, no confirm (T lists the trash; r there restores)
- `T` - The trash: restore or purge for good; a trashed note is purged after [notes] trash_days (30 days; 0 never)
- `f` - Follow the note's first [[link]] that resolves: a note (at its #heading), or code - [[file.rs#symbol]] opens the Editor at the line
- `G` - The note's link graph, two levels deep: links out ->, links in <-, code # rows
- `<leader> d` - Today's note (titled YYYY-MM-DD, in the Daily category) in the editor; a new one starts from the template titled daily
- `P` - Pin / unpin the note: pinned notes sort first
- `L` - Load the embedder so the Related section runs (it runs only while the embedder is resident)
- `I` - Import a folder of .md / .markdown / .txt (asks for it): category from the folder path, front matter, images and links kept; a re-import updates, never duplicates
- `E` - Write every note as <slug>.md into a directory (asks for it)
- `a` - Then a digit: remove that image attachment of the note (0 is the first)
- `r` - The detail: the raw markdown / the rendered note
- `O` - Open the note (a temp .md) in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)
- `R` - Re-read the notes from the store, regenerate the repo hub notes (@ repo: <name>, one per indexed repo; from ## Notes on the text is yours) and sync the [notes] vault folder
- `g / End` - The first / the last note (Home too; G is the graph)
- `1 / 2  ] / [` - The Notes view (1) / the DB view (2); ] / [ switch between them. 3..9 still jump tabs
### Notes - note detail
- `h j k l w b e 0 $` - vim motions over the note, read-only (W B E ^ too; counts: 3j)
- `gg G { } % PgUp PgDn zz` - Top / bottom, paragraphs, the matching bracket, a page, centre
- `v V y yy Y` - Select chars / lines and copy; the line; the whole note ("a: a register)
- `/ ? n N` - Search the note forward / back; next / previous
- `Enter` - Edit the note in the inline vim editor
- `f / gf` - Follow the [[link]] under the cursor (else the nearest on its line): a note, a #heading, code (the Editor at the line)
- `r` - The raw markdown / the rendered note
- `O` - Open the note (a temp .md) in [ui] markdown_viewer
- `P t C s T L R` - As from the list: pin, the tag / category filter, vector search, the trash, load the embedder, reload
- `i a o d c x p u` - The edit keys do nothing: the note is read-only here (Enter edits)
- `h at col 0 / Esc` - Back to the list (Esc first closes a search)
- `] / [` - The DB view and back (digits are counts here)
### Notes - links
- `j / k` - Through the backlinks (the linking note and line), the Related notes, the Related code
- `Enter` - A backlink: its note at the linking line; a Related note: select it; Related code: the Editor at the chunk
- `L` - Load the embedder: Related (the 8 nearest notes and code chunks) runs only while it is resident
- `h / Esc / b` - Back to the list
- `1 / 2  ] / [` - The Notes view (1) / the DB view (2); ] / [ switch
### Notes - editor
- `vim keys` - A full vim buffer: i / a / o insert, motions, operators, text objects, ., u / U undo / redo
- `:wq / :x / ZZ` - Save the note (re-embedded) and close
- `Esc` - Insert -> normal; in normal mode close when unchanged (edited: it stays open and says so)
- `:q! / ZQ` - Close without saving
- `:w` - Saves nothing yet: the note is saved when the editor closes (:wq, or Esc / :q after :w)
- `:export <path>` - Write the text to a file (.md added when the path has no extension; ~ works)
- `[[` - Typing [[ lists note titles and workspace files: Tab / Down next, S-Tab / Up previous, Enter completes and closes the ]], Esc closes the list
- `[[file#` - After # on a code link: the file's symbols from the code index
- `[[Title]] [[Title#Heading]] [[Title|alias]]` - A link to a note, at a heading; the alias is the text shown
- `[[file.rs]] [[file.rs#symbol]] [[repo:path#symbol]]` - A link to a workspace file, at a symbol's declaration; the optional repo: prefix resolves through the code index
### Notes - filter (/ t C)
- `type` - The list narrows as you type: / full text (every word as a prefix), t a tag, C a category path
- `Backspace` - Erase a character
- `Enter / Esc` - Back to the browse keys with every note listed again: the filter is not kept
### Notes - vector search (s)
- `type` - What to search for, by meaning (j and k are text here)
- `Enter` - Run the search: the list shows the hits, nearest first (a failure shows its reason in the title)
- `Up / Down` - Through the hits
- `Esc` - Back to the list
### Notes - path prompt (E I)
- `type` - A directory to export into (E) or a folder to import (I); ~ and relative paths work
- `Enter` - Export / import
- `Backspace` - Erase a character
- `Esc` - Back to the list
### Notes - detach an image (a)
- `0-9` - Remove that attachment (0 is the first)
- `any other key` - Back, nothing removed
### Notes - trash (T)
- `j / k` - Through the trashed notes, newest first
- `r / Enter` - Restore the note (re-embedded, back in the list)
- `x` - Delete it for good (y confirms)
- `Esc / T / q` - Back to the list
### Notes - purge for good? (x)
- `y` - Delete the trashed note for good (Y too)
- `any other key` - Keep it in the trash
### Notes - link graph (G)
- `j / k` - Through the tree: -> links out, <- links in, @ a repo hub note, # code (its uses / used by below it), ? a missing note
- `Enter` - A note: select it in the list; a # code row: open it in the Editor at its line
- `1 / 2 / 3` - How many levels the tree shows (2 when it opens)
- `/` - Keep rows whose title holds the text (and their parents): Enter keeps it, Esc clears it
- `Esc / G / q` - Back to the list
### Notes - pick a template (n)
- `j / k` - (blank), then decision, then each note in the [notes] templates category
- `Enter` - A new note from it: {{date}}, {{time}}, {{title}} expand to YYYY-MM-DD, HH:MM and the new title; (blank) is an empty note
- `decision` - Context / Options considered / Decision / Consequences / Links, tagged decision, filed under [notes] decisions_category; a template titled decision of your own wins
- `Esc` - Back to the list
### DB view - tables
- `j / k` - Cursor in the table list (rows and size on each; Down / Up too)
- `Enter / l` - Open the table's rows in Entries
- `g / G` - The first / the last table
- `/` - Filter the open table's keys: any part of the key, any case (on notes/items full text over the notes)
- `v` - Vector search over the code index
- `M` - Load the next 100 keys of the open table
- `D` - Drop the table: type its name (y / n when it is empty); config/docs and env/profiles are refused
- `C` - Hand the store's free pages back to the disk, where deleted rows' space comes back (one file holds every table)
- `R` - Re-discover the tables (rows, size on disk)
- `1 / 2  ] / [` - The Notes view (1) / the DB view (2); ] / [ switch
### DB view - entries
- `j / k` - Cursor in the rows (Down / Up too)
- `Enter / l` - The row's detail
- `h / Left` - Back to the table list
- `e` - Edit the row's text in a vim buffer (JSON pretty-printed); :w checks it and saves it through the table's owner
- `r` - On a masked row (cloud/creds, cloud/valkey, http/oauth_tokens, a profile's secrets, a password or token field): its detail, revealed; leaving the detail masks it again
- `d` - Delete the row (y confirms)
- `/` - Filter the keys: any part of the key, any case
- `M` - Load the next 100 keys
- `g / G` - The first / the last row
- `D / C` - Drop the table / hand the store's free pages back
- `v` - Vector search over the code index
- `R` - Re-discover the tables
- `1 / 2  ] / [` - The Notes view (1) / the DB view (2); ] / [ switch
### DB view - detail
- `h j k l w b e 0 $` - vim motions over the value, read-only (W B E ^ too; counts: 3j)
- `gg G { } % PgUp PgDn zz` - Top / bottom, paragraphs, the matching bracket, a page, centre
- `v V y yy Y` - Select chars / lines and copy; the line; the whole value ("a: a register)
- `/ ? n N` - Search the value forward / back (a capital makes it exact); next / previous
- `za zM zR` - Fold the JSON block / all / none
- `Enter` - Edit the row's text in a vim buffer (JSON pretty-printed); :w saves through its owner
- `r` - On a masked row: reveal / mask its values again
- `D / C` - Drop the table / hand the store's free pages back
- `h at col 0 / Esc` - Back to the entries (Esc first closes a search)
- `] / [` - The Notes view and back (digits are counts here)
### DB view - detail search (/ ?)
- `type` - Search the value (a capital makes it exact)
- `Enter` - Jump to the nearest hit (/ forward, ? back)
- `Esc` - Close the search line
### DB view - row editor (e)
- `:w` - Check the text (JSON / the config parsers / the profile shape) and save it through the table's owner
- `:wq / :x` - Save, then back to the entries
- `:q / Esc` - Close a clean buffer (edited: it stays open and says so)
- `:q!` - Close and drop the edits
- `vim keys` - A full vim buffer over the row's text
- `F1` - This help (? is typed into the buffer)
### DB view - key filter (/)
- `type` - Keys holding the text, any case (on notes/items: full text over the notes, best first)
- `Backspace` - Erase a character
- `Enter` - The first match's detail; the prompt stays open (Esc leaves it)
- `Esc` - Drop the filter and close the prompt
### DB view - vector search prompt (v)
- `type` - What to search the code index for
- `Enter` - Run the vector search
- `Esc` - Close the prompt
### DB view - vector hits
- `j / k` - Cursor in the hits
- `Enter` - Open the chunk's file in the Editor tab
- `M` - Double top-K (at most 200) and run again
- `Esc` - Close the hits: back to the table's rows
### DB view - confirm (d D)
- `y` - Delete the row / drop the empty table (a lowercase y only)
- `any other key` - Nothing changes
### DB view - drop a table (D)
- `type` - The table's name, exactly
- `Enter` - Drop it when the name matches
- `Esc` - Nothing changes

## Settings
### Settings - config grid
- `j / k  g / G` - Rows of the document (Down / Up, Home / End too; PgUp / PgDn a page)
- `Enter` - Edit the value in a one-line form (an array or inline table opens raw mode at its line); on a table, fold it
- `a` - Add a property under the current table (a key and a TOML value)
- `A` - Add a table (a.b for a nested one)
- `d` - Delete the row (y confirms)
- `y` - Yank the value (a string's text, else TOML); on a table, the table and its sub-tables as TOML
- `p` - Paste the clipboard into the value; on a table, merge a TOML fragment into it (w saves)
- `Y / P` - Yank the whole document / replace it from the clipboard (validated, y / n with the line counts, history kept)
- `/` - Filter keys and values; Esc clears a kept filter
- `w` - Validate, save (history kept) and reload every session
- `R` - Raw TOML at this row
- `u` - The document's saved versions
- `zc / zo / za` - Close / open / toggle the table's fold
- `h / Left` - Back to the tree
### Settings - tree
- `j / k` - The config documents, the overlays, the profiles
- `l / Enter / Right` - Open it in the grid (asks first when the open one has unsaved edits)
- `w` - Save the open document or profile
- `R / u` - The open one's raw text / saved versions
- `Y / P` - Yank the open document or profile / replace it from the clipboard
- `/` - Filter the open document's keys and values (not a profile's)
- `s` - With a profile open: make it this session's app profile (profile:<name> on the status row)
- `n / C / D` - With a profile open: a new profile / a copy of the open one / delete it
- `I / E` - With a profile open: import a .env file into it / export its http, env or both parts
### Settings - profile grid
- `j / k  g / G` - The vars, [http] then [env] (section headers included); Home / End too, PgUp / PgDn a page
- `Enter` - Edit the value (a hidden secret starts empty: Esc keeps it); on a header, fold
- `a` - Add a var under the cursor's section; in a profile, w then adds the new key, empty and (unset), to every other profile but shared
- `d` - Delete the var, or the V range (y confirms)
- `y / p` - Yank the real value (a V range: KEY=value lines); paste a value, or .env lines as new vars
- `V` - Start / end a range (j / k extend it); Esc clears it
- `S / v` - Toggle secret on the var or range; reveal / hide the value (this view only)
- `zc / zo / za` - Close / open / toggle the section's fold
- `I / E` - Import a .env file (asks http or env; http in the name picks http) / export http, env or all to a .env file
- `n / C / D` - A new profile / a copy of this one / delete it
- `s` - Make this profile this session's app profile (profile:<name> on the status row)
- `w` - Save the profile (history kept)
- `R` - Raw .env text (# [http] / # [env] markers); :w parses, a bad line is named by its number
- `u` - The profile's saved versions
- `c` - Copy the var or the V range to another profile (the same part)
- `Y / P` - Yank it as .env text with the real values / replace it from the clipboard's .env text (y / n with the counts, then saved)
- `h / Left` - Back to the tree (a V range is dropped)
### Settings - form
- `type` - The field's text
- `Tab / S-Tab` - Move between the fields
- `Enter` - Apply it (w saves the document)
- `Esc` - Leave the document as it was
### Settings - filter (/)
- `type` - Keys and values that hold the text (applied as typed)
- `Backspace` - Erase a character
- `Enter` - Keep the filter and go back to the grid (Esc there clears it)
- `Esc` - Clear the filter
### Settings - confirm
- `y` - Do it (a lowercase y only)
- `any other key` - Nothing changes
### Settings - raw text (R)
- `vim keys` - A full vim buffer: the document's TOML, or the profile's .env text under # [http] / # [env] markers
- `:w` - Validate with the real parser and save; line N: <error> keeps it unsaved
- `:wq / :x / ZZ` - Save and back to the grid
- `q / :q / Esc` - Back to the grid when unchanged (edited: it stays open and says so)
- `:q! / ZQ` - Back, dropping the edits
### Settings - history (u)
- `j / k` - The versions; the diff shows what restoring would change
- `Enter` - Restore the version (itself a save, with history)
- `Esc / q` - Back to the grid
### Settings - copy to a profile (c)
- `j / k` - The profile to copy into
- `Enter` - Copy the vars into its same parts
- `Esc / q` - Nothing copied

## Files
### Files - browse
- `j / k / Down / Up` - Cursor down / up
- `l / Enter / Right` - Enter the directory, or open the file in the Editor tab
- `h / Left` - Up to the parent directory
- `f` - Filter this listing live: type to narrow, Enter keeps it, Esc clears it
- `s / S` - Cycle the sort name / modified / size / extension; reverse it (dirs stay first; the title shows it)
- `.` - Show / hide dotfiles and dot-directories (hidden files)
- `gg / G / Home / End` - First / last entry
- `g.` - Go to the root of the git repo this directory is in
- `gh` - Go to your home directory (~ is the shell's process popup)
- `-` - Back to the directory you were in before
- `b{a-z}` - Bookmark this directory under a letter (shared by every session)
- `' / '{a-z}` - List the bookmarks / jump to one
- `m` - Toggle the mark on the entry (and step down); marks drive every bulk operation
- `M` - Mark every entry here; again unmarks them
- `u` - Clear every mark
- `y / x / p` - Yank or cut the marked entries (or the cursor's), paste into this directory (a taken name gets (1), (2), ...)
- `a` - Add a file or directory (a trailing / makes a directory)
- `r` - Rename the entry; with marks, bulk rename them in a vim buffer (:wq applies)
- `dd / D` - Move the marked entries (or the entry) to the trash, asking y / n first ([files] trash = false: delete)
- `X` - Delete the marked entries (or the entry) permanently - type yes to confirm
- `z` - Count the size of the entry (or the marked ones) on a worker, shown in the row; Esc stops
- `L` - Follow the symlink under the cursor (a @ after the name) to its target
- `]` - Focus the preview: a read-only vim viewer over a text file (not an image, a directory or a binary)
- `E` - Open the file in the Editor tab (Enter on a file does the same; nothing on a directory)
- `I` - Edit the file here, in the preview pane, with vim keys (nothing on a directory)
- `e` - Open the file in $EDITOR - kludge suspends to it (nothing on a directory)
- `o` - Open the entry with the OS default app (macOS open, Linux xdg-open): PDFs, Office files, images
- `O` - A markdown file: open it in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)
- `Y` - Copy the entry's full path to the clipboard
- `/` - Fuzzy text grep through fzf, rg when installed (<leader> f / F3 is the project-wide file finder)
- `R` - Re-read the listing (it also follows the disk by itself, within a second)
- `Esc` - Stop a size count; else drop a kept filter
### Files - preview (])
- `h j k l w b e 0 $` - vim motions over the file (read-only; W B E ^ too, counts: 3j)
- `gg G { } % PgUp PgDn zz` - Top / bottom, paragraphs, the matching bracket, a page, centre
- `v V y yy Y` - Select chars / lines and copy; the line; the whole file ("a: a register)
- `/ ? n N` - Search the file forward / back; next / previous
- `r` - A markdown file: show the raw text / the rendered view
- `O` - A markdown file: open it in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)
- `[ / Esc / h at col 0` - Back to the listing
### Files - filter (f)
- `type` - Show only the entries whose name contains the text (any case)
- `Up / Down` - Move the cursor through the matches
- `Enter` - Keep the filter and give the keys back to the listing
- `Esc` - Drop the filter (Esc in the listing clears a kept one too)
- `Backspace` - Erase a character; on an empty filter, leave the prompt
### Files - bookmarks (')
- `a-z` - Go to the directory bookmarked under that letter
- `Esc` - Close the list
### Files - name prompt (a / r)
- `type` - The name (paste works too); Backspace erases
- `Enter` - Create / rename with the typed name
- `Esc` - Back to the listing, nothing changed
### Files - delete? (dd / D)
- `y / Y` - Move them to the trash ([files] trash = false: delete them)
- `n / N / Esc` - Keep them
### Files - delete for good? (X)
- `yes Enter` - Delete them for good (no trash); anything else keeps them
- `Esc` - Keep them
### Files - bulk rename (r with marks)
- `vim keys` - Edit the names, one line per marked entry
- `:wq / :x / ZZ` - Rename every changed line; collisions, empty names, a / and deleted or added lines are refused before anything moves
- `:q! / Esc` - Close without renaming (Esc closes an unchanged buffer)
### Files - inline edit (I)
- `h j k l w b e 0 $ gg G` - vim motions; counts, operators + motion, text objects, ., U redo - the Editor's vim keys
- `i / a / o` - Insert mode
- `Esc` - Insert -> normal; in normal mode close when clean (as :q)
- `:w` - Write the file
- `:wq / :x / ZZ` - Write and close the editor
- `:q` - Close (refused while the buffer is dirty)
- `:q! / ZQ` - Close without saving
- `:open` - Save if dirty and hand the file to $EDITOR
- `:e <path>` - Close this edit and open the path in the Editor tab
