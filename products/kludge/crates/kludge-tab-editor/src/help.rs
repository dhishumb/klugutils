//! The Editor's key tables: the one source of its help (the `?` modal's
//! Here section and categories, the chat's key reference and
//! `docs/guides/keys.md`). One `HelpTable` per state; the normal-mode
//! keys are split by topic, all with a `Here: normal mode...` title, and
//! no key is written in two of them. `EditorTab::here_table` picks the
//! focused state's table.

use kludge_tab_api::HelpTable;

/// Every Editor table, in reference order: normal mode first (its head is
/// the modal's "most used"), the other buffer modes, the normal-mode
/// topics, then the pickers, prompts, popups and panes.
pub(crate) const EDITOR_TABLES: &[&HelpTable] = &[
    &NORMAL,
    &INSERT,
    &COMPLETION,
    &VISUAL,
    &BLOCK,
    &SEARCH,
    &COMMAND,
    &BUFFERS,
    &SPLITS,
    &FOLDING,
    &VIM_MOTIONS,
    &VIM_OPERATORS,
    &VIM_SMALL_EDITS,
    &VIM_COMMENT,
    &VIM_REGISTERS,
    &VIM_MORE,
    &LSP,
    &LSP_EXTRAS,
    &GIT,
    &AGENT,
    &NOTES,
    &SHIP,
    &WORKSPACE_SEARCH,
    &OPTIONS,
    &WORKSPACES,
    &LEAVING,
    &DEBUG,
    &BREAKPOINTS,
    &DEBUG_SETS,
    &DEBUG_PROJECT,
    &EMPTY,
    &EXPLORER,
    &TREE_NAME,
    &TREE_DELETE,
    &PREVIEW,
    &PICKER,
    &RENAME,
    &POPUP,
    &CONFIRM,
    &CODE_ACTIONS,
    &DAP_LAUNCH,
    &DAP_EXCEPTIONS,
    &DAP_OUTPUT,
    &DEBUG_PROJECT_PANEL,
    &DAP_REPL,
    &DAP_STACK,
    &DAP_VARIABLES,
    &DAP_WATCHES,
];

/// A buffer in normal mode: the everyday keys. The rest of normal mode is
/// in the topic tables below (`Here: normal mode - ...`).
pub(crate) const NORMAL: HelpTable = HelpTable {
    title: "Editor - normal mode",
    here: "Here: normal mode",
    keys: &[
        (
            "i / a / o",
            "insert",
            "Insert mode before / after the cursor, on a new line below (I / A / O: at the line's start / end, on a new line above)",
        ),
        (
            "v / V / <leader> v",
            "visual",
            "Visual mode: characters / lines / a block",
        ),
        (
            ":w / :q / :wq",
            "save / close",
            "Write the buffer / close it (refused while it has unsaved edits) / both (:x too). Closing the last file of an edit session (kludge <file>) ends it",
        ),
        ("u / U", "undo / redo", "Undo / redo (U is redo)"),
        (
            "/ ? n N",
            "search",
            "Search forward / backward; next / previous hit (smart case: /port finds PORT, /Port only Port)",
        ),
        (
            "dd / yy / p / P",
            "cut / yank / put",
            "Delete / yank the line; put after / before the cursor (below / above for whole lines). The register is the system clipboard",
        ),
        (
            "Tab / S-Tab",
            "next / prev buffer",
            "Show the next / previous buffer in this pane (<leader> Tab cycles the panes)",
        ),
        ("<leader> ,", "buffers", "Buffer picker: the open buffers, last used first (type to filter, Enter switches)"),
        (
            "<leader> f / <leader> /",
            "search files / text",
            "The workspace search modal: Files (fuzzy path) / Text (grep)",
        ),
        (
            "<leader> e",
            "explorer",
            "Show / hide the file explorer sidebar (it gets the keys): the project's tree, open down to the file you are in, the cursor on it",
        ),
        (
            ":",
            "command line",
            "An ex command: :e <path> opens a file, :vsp splits, :grep searches",
        ),
        (
            "ZZ / ZQ",
            "save+close / discard",
            "Write and close the buffer / close it, dropping unsaved edits",
        ),
        (
            "<leader> ? / F1 / :help",
            "help",
            "This help (a bare ? searches backward in a buffer)",
        ),
        (
            "F4",
            "palette",
            "The command palette (works in insert mode too)",
        ),
    ],
};

pub(crate) const INSERT: HelpTable = HelpTable {
    title: "Editor - insert mode",
    here: "Here: insert mode",
    keys: &[
        ("Esc", "normal", "Back to normal mode"),
        (
            "type",
            "insert",
            "Text goes into the buffer; the language server's completion list pops up as you type",
        ),
        (
            "( [ { \" ' `",
            "pairs",
            "Auto-pairs ([editor] auto_pairs): the closer goes in too; typing it steps over it, Backspace in an empty pair removes both; ' stays alone after a letter and in Rust; Markdown pairs backticks only",
        ),
        (
            "Enter",
            "new line",
            "A new line, auto-indented ([editor] auto_indent): the indent is copied, one more after { ( [ (: in Python / YAML); Enter between {} makes three lines. o / O indent the same way",
        ),
        (
            "( / ,",
            "signature",
            "In a call: the function's signature from the language server, above the cursor",
        ),
        (
            "Tab / S-Tab",
            "placeholder",
            "In a snippet a completion inserted: the next / previous placeholder (typing replaces it; $0 or Esc ends the snippet)",
        ),
        ("PgUp / PgDn", "page", "Page up / down"),
        ("F4", "palette", "The command palette"),
        ("F1", "help", "This help (a bare ? is text here)"),
    ],
};

/// Insert mode with the completion list up.
pub(crate) const COMPLETION: HelpTable = HelpTable {
    title: "Editor - completion list",
    here: "Here: completion list",
    keys: &[
        (
            "Tab / Down",
            "next",
            "Select the next item (wraps)",
        ),
        (
            "S-Tab / Up",
            "previous",
            "Select the previous item (wraps)",
        ),
        ("Enter", "accept", "Insert the selected item (a snippet's first placeholder is selected)"),
        (
            "Esc",
            "close",
            "Close the list and stay in insert mode (a second Esc leaves it)",
        ),
    ],
};

pub(crate) const VISUAL: HelpTable = HelpTable {
    title: "Editor - visual mode",
    here: "Here: visual mode",
    keys: &[
        (
            "h j k l w b",
            "extend",
            "Extend the selection with any motion",
        ),
        ("y", "yank", "Yank the selection (the system clipboard)"),
        ("d / x", "delete", "Delete the selection"),
        ("c", "change", "Delete the selection and insert"),
        ("> / <", "indent", "Indent / outdent the selected lines"),
        (
            "= / gq",
            "reindent / reflow",
            "Reindent the selected lines / reflow them to [editor] textwidth",
        ),
        ("gc", "comment", "Toggle comments on the selected lines"),
        (
            "u / U / ~",
            "case",
            "Lowercase / uppercase / toggle the case of the selection (gu / gU / g~ too)",
        ),
        ("S{char}", "surround", "Surround the selection: S\" S) St<div>"),
        (
            "iw / i( / a{ ...",
            "object",
            "Select a text object - a word, a bracket pair, quotes, a tag (it / at), an argument (ia / aa); i takes its inside, a the surroundings too",
        ),
        (":", "command", "An ex command over the selection (:'<,'>s/a/b/)"),
        (
            "<leader> t a",
            "to chat",
            "Queue the selection as context for the next chat turn",
        ),
        (
            "<leader> t t",
            "to terminal",
            "Paste the selection into the inline terminal",
        ),
        (
            "<leader> t c",
            "doc comments",
            "The agent writes doc comments for the selection (a diff popup: y applies, n discards)",
        ),
        ("Esc", "normal", "Back to normal mode"),
    ],
};

pub(crate) const BLOCK: HelpTable = HelpTable {
    title: "Editor - visual block",
    here: "Here: visual block",
    keys: &[
        (
            "h j k l w b",
            "extend",
            "Grow the rectangle with any motion",
        ),
        ("$", "to ends", "Extend every row to its end"),
        (
            "I / A",
            "insert",
            "Insert before / append after the block on every row (Esc applies)",
        ),
        ("d / x", "delete", "Delete the rectangle"),
        (
            "c",
            "change",
            "Delete the rectangle and insert on every row",
        ),
        ("y", "yank", "Yank the rectangle (one line per row)"),
        ("o", "other corner", "Swap the cursor and the anchor"),
        ("Esc", "normal", "Back to normal mode"),
    ],
};

pub(crate) const SEARCH: HelpTable = HelpTable {
    title: "Editor - search prompt",
    here: "Here: search prompt",
    keys: &[
        ("type", "pattern", "The search pattern"),
        (
            "Enter",
            "find",
            "Jump to the first hit (n / N then walk them)",
        ),
        ("Esc", "cancel", "Back to normal mode"),
    ],
};

pub(crate) const COMMAND: HelpTable = HelpTable {
    title: "Editor - command line",
    here: "Here: command line",
    keys: &[
        (
            "type",
            "command",
            "An ex command: :e <path>, :enew, :vsp, :grep <pat>, :wa, :qa, :wsave <name>, :tab N, :set <option>",
        ),
        ("Enter", "run", "Run it"),
        ("Backspace", "delete", "Delete a character (on an empty line: close it)"),
        ("Esc", "cancel", "Back without running"),
    ],
};

pub(crate) const BUFFERS: HelpTable = HelpTable {
    title: "Editor - buffers",
    here: "Here: normal mode - buffers",
    keys: &[
        (
            ":e <path>",
            "open",
            "Open a file, or show it when it is open already (a missing file is created on :w)",
        ),
        (
            ":e / :e!",
            "reload",
            "Reload the file from disk: :e only while the buffer is clean, :e! drops unsaved edits. A clean buffer reloads by itself when the file changes on disk",
        ),
        (
            ":enew / :new",
            "scratch",
            "A new empty unnamed scratch buffer (:w <path> saves it)",
        ),
        (
            ":w <path> / :saveas <path>",
            "save as",
            "Write the buffer to <path>; the buffer takes that name",
        ),
        (
            ":bn / :bp",
            "next / prev",
            "Next / previous buffer in this pane (as Tab / S-Tab)",
        ),
        (
            ":b <n> / :b <name>",
            "switch",
            "Show buffer n in this pane - numbered from 0, as the buffer bar shows them - or the first whose path contains <name>",
        ),
        (
            ":bd / :bd!",
            "close",
            "Close the buffer, as :q (the pane stays, showing the next one) / discarding unsaved edits, as :q!",
        ),
        (
            ":bdl / :bdr / :bdo",
            "close others",
            "Close the buffers left / right of this one / every other one (! discards unsaved edits)",
        ),
        (
            ":wa / :wall",
            "write all",
            "Write every changed file buffer, shown in a pane or not (scratch buffers are skipped)",
        ),
        (
            ":wqa / :xa",
            "write + close all",
            "Write every changed file buffer, then close them all - nothing closes when a write fails or a changed scratch buffer is open",
        ),
        (
            ":qa / :qa!",
            "close all",
            "Close every buffer (refused while one has unsaved edits) / discard them all. In an edit session this ends it",
        ),
        (
            ":open",
            "external editor",
            "Save the file and open it in $EDITOR, closing the buffer here",
        ),
        (
            ":where / :pwd",
            "project root",
            "Show the project root, the marker that chose it (.git, .kludge ...) and the workspace",
        ),
        (
            ":Lex [path]",
            "explorer",
            "Show / hide the explorer sidebar; with <path>, rooted there (the file you are in revealed when it is under it)",
        ),
        (
            "<leader> r m",
            "recent files",
            "This project's recent files (the last 50, kept with the workspace) in a picker",
        ),
    ],
};

pub(crate) const SPLITS: HelpTable = HelpTable {
    title: "Editor - splits",
    here: "Here: normal mode - splits",
    keys: &[
        (":vsp [path] / :sp [path]", "split", "Split the pane left / right (vertical) or top / bottom, with <path> or this buffer in the new pane"),
        (
            ":close / :close!",
            "close pane",
            "Close the pane; its buffer stays in the list (:b n brings it back)",
        ),
        (":only", "only", "Close every pane but this one"),
        (
            "<leader> h/j/k/l",
            "focus pane",
            "Focus the pane in that direction (<leader> h from the leftmost pane: the explorer; <leader> l from the rightmost: the markdown preview)",
        ),
        (
            "<leader> n / b",
            "next / prev pane",
            "Focus the next / previous pane (<leader> Tab / <leader> S-Tab too; works while one is maximized)",
        ),
        (
            "S-Left / S-Right / S-Up / S-Down",
            "resize",
            "Move the nearest divider that way by 5%",
        ),
        ("<leader> z", "maximize", "Maximize the pane / back"),
    ],
};

pub(crate) const FOLDING: HelpTable = HelpTable {
    title: "Editor - folding",
    here: "Here: normal mode - folding",
    keys: &[
        ("za", "toggle", "Toggle the innermost fold at the cursor"),
        (
            "zo / zc",
            "open / close",
            "Open / close it (zc outside any fold says so)",
        ),
        ("zR / zM", "open all / close all", "Open every fold / close every fold"),
        (
            "zj / zk",
            "next / prev fold",
            "Next / previous fold header, open or closed (one hop per fold after zM)",
        ),
        ("zJ / zK", "next / prev closed", "Next / previous closed fold header"),
        ("zv", "show cursor", "Open the folds around the cursor"),
        (
            "]z / [z",
            "fold edges",
            "Last line / header of the open fold around the cursor",
        ),
        (
            "zz / zt / zb",
            "scroll",
            "Scroll the cursor line to the centre / top / bottom",
        ),
        (
            "j / k",
            "over a fold",
            "A closed fold counts as one line (3j too). Landing inside one - a search hit, :N, go to definition, a debugger stop - opens it, and so does an edit on it. The + / - marks left of the line numbers are [editor] fold_gutter; the modeline's fold: says where folds come from (lsp, indent, md)",
        ),
    ],
};

pub(crate) const VIM_MOTIONS: HelpTable = HelpTable {
    title: "Vim - counts, find, WORD, screen",
    here: "Here: normal mode - motions",
    keys: &[
        (
            "{n} before a command",
            "count",
            "Repeat it: 5j 3w 2dd 4x 3>>; one u undoes it",
        ),
        ("{n}G / {n}gg / :{n}", "go to line", "Go to line n (G alone: the last line, gg: the first)"),
        ("f / t {c}", "find", "To / just before the next c on the line"),
        ("F / T {c}", "find back", "The same, backwards"),
        ("; / ,", "repeat find", "Repeat the last find / in reverse"),
        ("W / B / E", "WORD", "WORD motions (whitespace-separated)"),
        ("ge / gE", "back to end", "Back to the end of the previous word / WORD"),
        (
            "gj / gk",
            "screen row",
            "Down / up one screen row of a wrapped line (what j / k do while wrap is on)",
        ),
        ("^", "first non-blank", "First non-blank character of the line"),
        ("H / M / L", "screen", "Top / middle / bottom line of the screen"),
        (
            "PgUp / PgDn",
            "page",
            "Page up / down",
        ),
    ],
};

pub(crate) const VIM_OPERATORS: HelpTable = HelpTable {
    title: "Vim - operators and text objects",
    here: "Here: normal mode - operators",
    keys: &[
        (
            "d / c / y {motion}",
            "operator",
            "Delete / change / yank over a motion: dw de db d$ d0 dG dgg dj dk dt) cf,",
        ),
        ("cc / 3dd / 2yy", "lines", "Whole lines, with a count"),
        ("C / s / S / Y / D / x", "short forms", "c$ / cl / cc / yy / d$ / delete the character"),
        (
            "i... / a...",
            "inside / around",
            "Inside / around: `w` `W` `\"` `'` `` ` `` `(` `b` `{` `B` `[` `<` - `diw` `ci\"` `da(`, and in visual mode",
        ),
        (
            "ip / ap",
            "paragraph",
            "Paragraph (around: with the blank lines after it) - dip vap gcip",
        ),
        (
            "it / at",
            "tag",
            "The HTML / XML element at the cursor, innermost first (it: its content, at: with the tags) - cit dat 2it",
        ),
        (
            "ia / aa",
            "argument",
            "A function argument (around: with its comma) - daa cia",
        ),
        (
            "> / < {motion}",
            "indent",
            "Indent / outdent lines: >> << 3>>, visual > <",
        ),
    ],
};

pub(crate) const VIM_SMALL_EDITS: HelpTable = HelpTable {
    title: "Vim - repeat, search word, small edits",
    here: "Here: normal mode - small edits",
    keys: &[
        (
            ".",
            "repeat",
            "Repeat the last change, inserted text included (3. overrides the count)",
        ),
        (
            "* / #",
            "search word",
            "Search the word under the cursor forward / backward; n / N continue",
        ),
        (
            "r{c}",
            "replace",
            "Replace the character under the cursor (3rx replaces three)",
        ),
        ("~", "toggle case", "Toggle case and step right (3~)"),
        (
            "gu / gU / g~ {motion}",
            "case",
            "Lowercase / uppercase / toggle case over a motion or object (gUiw, gu3w); guu gUU g~~ the line (3gUU)",
        ),
        ("J / gJ", "join", "Join lines with / without a space"),
    ],
};

pub(crate) const VIM_COMMENT: HelpTable = HelpTable {
    title: "Vim - comment, surround, substitute",
    here: "Here: normal mode - comment, surround",
    keys: &[
        ("gcc", "comment line", "Toggle the line's comment (3gcc three lines)"),
        (
            "gc{motion}",
            "comment",
            "Toggle comments over a motion / object: gc3j gcip gcG",
        ),
        (
            "ys{motion}{char}",
            "surround",
            "Surround: ysiw) -> (word), ysiw( -> ( word ), ysiwt then a tag (em>)",
        ),
        ("yss{char}", "surround line", "Surround the whole line"),
        ("cs{old}{new}", "change pair", "Change the surrounding pair: cs\"', cs)], cst<p>"),
        ("ds{char}", "delete pair", "Delete the surrounding pair: ds( ds\" dst"),
        (
            ":s/pat/rep/[gci]",
            "substitute",
            "Substitute on the line; :%s the file, :'<,'>s the selection, :N,Ms lines. Rust regex; & and \\1 in rep. The c flag asks per match: y yes, n no, a all the rest, q quit, l this one and quit",
        ),
    ],
};

pub(crate) const VIM_REGISTERS: HelpTable = HelpTable {
    title: "Vim - registers, macros, marks, jumps",
    here: "Here: normal mode - registers, marks",
    keys: &[
        (
            "\"{a-z}",
            "register",
            "Use a named register for the next yank / delete / put (\"ayy \"ap)",
        ),
        ("\"{A-Z}", "append", "Append to the register (\"Ayy)"),
        ("\"0", "last yank", "The last yank (a delete doesn't touch it)"),
        ("\"_", "blackhole", "Delete without touching the clipboard"),
        ("\"+ / \"*", "clipboard", "The system clipboard (also the default register)"),
        (":reg", "registers", "List the registers"),
        ("q{a-z} ... q", "record", "Record a macro (the modeline says recording @a)"),
        ("@{a-z} / @@", "replay", "Replay it (3@a), or the last one again"),
        ("m{a-z}", "mark", "Set a buffer mark"),
        ("m{A-Z}", "global mark", "Set a global mark (file + position, kept in the workspace)"),
        ("'{x} / `{x}", "to mark", "Jump to the mark's line / exact position"),
        ("'' / ``", "back", "Back to where the last jump started"),
        (
            "<leader> [ / <leader> ]",
            "jump list",
            "Back / forward through the jump list (G gg / n * % ]d :N, go to definition, references)",
        ),
    ],
};

pub(crate) const VIM_MORE: HelpTable = HelpTable {
    title: "Vim - reselect, changes, reindent, line commands",
    here: "Here: normal mode - more vim",
    keys: &[
        ("gv", "reselect", "Reselect the last visual selection"),
        ("gi", "last insert", "Insert where insert mode was last left"),
        ("g; / g,", "changes", "Older / newer change (the changelist, 100 entries)"),
        (
            "%",
            "match",
            "On a quote: the string's other quote; else the matching bracket; {n}% to n percent of the file",
        ),
        (
            "<leader> = / <leader> -",
            "increment",
            "Add / subtract 1 to the number at or after the cursor (decimal, -n, 0x hex, 0b binary); 5 <leader> = adds 5",
        ),
        (
            "={motion} / ==",
            "reindent",
            "Reindent by the buffer's rules (=ip, gg=G, 3==); one undo step",
        ),
        (
            "gq{motion} / gqq",
            "reflow",
            "Reflow to [editor] textwidth (80), keeping indent and comment leaders (gqip)",
        ),
        (":g/pat/cmd / :v", "global", "On matching / other lines: d, s/a/b/, norm keys (one undo)"),
        (":norm[al] {keys}", "normal", "Run keys on each line of the range (:%norm A;)"),
        (
            ":sort[!] [u] [n] [i]",
            "sort",
            "Sort the range (the whole file by default): reverse, unique, numeric, ignore case",
        ),
    ],
};

pub(crate) const LSP: HelpTable = HelpTable {
    title: "Editor - LSP",
    here: "Here: normal mode - LSP",
    keys: &[
        (
            "gd / <leader> r d",
            "definition",
            "Go to definition; when the server has none (or no server runs: Groovy, shell, a missing pyright) this file's declarations, then the code index - the status line says which and why",
        ),
        (
            "gD",
            "declaration",
            "Go to declaration (the definition on a server without declarations)",
        ),
        ("gy / <leader> r t", "type definition", "Go to the type definition"),
        (
            "<leader> r i",
            "implementations",
            "Implementations: one jumps, several open the picker",
        ),
        ("gr / <leader> r r", "references", "References in a picker (type to filter, Enter jumps)"),
        ("K", "hover", "The type / docs at the cursor in a popup; the next key closes it"),
        ("<leader> a", "code actions", "The language server's code actions at the cursor, in a popup"),
        ("<leader> r n", "rename", "Rename the symbol in every file (a prompt, prefilled)"),
        ("<leader> r f", "format", "Format the buffer ([editor] format_on_save does it after :w)"),
        ("<leader> r s", "symbols", "This file's symbols (an outline) in a picker"),
        ("<leader> r w", "workspace symbols", "Workspace symbols matching the word under the cursor"),
        (
            "gf",
            "file under cursor",
            "Open the file named under the cursor (beside this file, then in the project); path:line[:col] lands there",
        ),
        (
            "gx",
            "URL under cursor",
            "Open the URL under the cursor in the OS opener (open / xdg-open)",
        ),
    ],
};

pub(crate) const LSP_EXTRAS: HelpTable = HelpTable {
    title: "Editor - LSP extras, snippets, diagnostics",
    here: "Here: normal mode - diagnostics",
    keys: &[
        ("]d / [d", "diagnostic", "Next / previous diagnostic in the buffer, wrapping"),
        (
            "gl / <leader> r e",
            "line diagnostics",
            "Every diagnostic on the line, in full, in a popup",
        ),
        (
            "<leader> r l",
            "diagnostics list",
            "The diagnostics of every open buffer in a picker; Enter jumps",
        ),
        (
            "<leader> r v",
            "diagnostic text",
            "Show / hide the line's first diagnostic after it ([editor] diagnostic_text)",
        ),
        (
            "<leader> r h",
            "inlay hints",
            "Show / hide inlay hints (: Type, name:), dim after the line ([editor] inlay_hints)",
        ),
        (
            ":set lsp",
            "large file",
            "A file over [editor] large_file_kb opens plain: this turns the language server, syntax colours and the rest back on",
        ),
    ],
};

pub(crate) const GIT: HelpTable = HelpTable {
    title: "Editor - git in the editor",
    here: "Here: normal mode - git",
    keys: &[
        (
            "]c / [c",
            "hunk",
            "Next / previous git hunk, wrapping. The gutter's + ~ _ mark lines added, changed and deleted below, against the index, unsaved edits included ([editor] git_signs)",
        ),
        ("<leader> g s", "stage hunk", "Stage the hunk under the cursor"),
        (
            "<leader> g r",
            "reset hunk",
            "Reset the hunk to the index (asks y / n; one undo step)",
        ),
        (
            "<leader> g p",
            "preview hunk",
            "The hunk in a popup (a read-only viewer)",
        ),
        (
            "<leader> g b",
            "blame",
            "Blame the line on the status line: author  date  summary  sha",
        ),
        (
            "<leader> g l",
            "line blame",
            "Show / hide the cursor line's blame as dim text after the line",
        ),
    ],
};

pub(crate) const AGENT: HelpTable = HelpTable {
    title: "Editor - agent and selection",
    here: "Here: normal mode - agent",
    keys: &[
        (
            "<leader> t c",
            "doc comments",
            "The agent writes doc comments for the function / type at the cursor (in visual mode: the selection); a diff popup: y applies, n discards",
        ),
        (
            "<leader> t f",
            "file comments",
            "The same for every undocumented public item in the file",
        ),
    ],
};

pub(crate) const NOTES: HelpTable = HelpTable {
    title: "Editor - notes about the code",
    here: "Here: normal mode - notes",
    keys: &[
        (
            "<leader> t d",
            "decision note",
            "A decision note for the symbol under the cursor (the innermost: a method before its class; the file when none): the Notes tab opens the decision template with its [[repo:path#symbol]] link filled in",
        ),
        (
            "<leader> t n",
            "notes here",
            "The notes linking the symbol under the cursor, then its file, in a picker; Enter opens one at the linking line. [editor] note_links shows `2 notes` after a linked definition line",
        ),
        (
            "<leader> t w",
            "why this",
            "The chat's !why on the symbol under the cursor (the file when none): the notes linking and naming it, its uses and the commits touching it",
        ),
    ],
};

pub(crate) const SHIP: HelpTable = HelpTable {
    title: "Editor - test + ship workflow",
    here: "Here: normal mode - ship",
    keys: &[
        (
            "<leader> t s",
            "tests + ship",
            "Send !ship <path> for this buffer's file to the chat: the agent adds tests, formats and runs the pre-commit checks",
        ),
        (
            "<leader> t p",
            "ship via PR",
            "Open the Git tab's ship pipeline (tests, format, pre-commit, stage, commit, push, PR) over the modified files, stopping before every write",
        ),
    ],
};

pub(crate) const WORKSPACE_SEARCH: HelpTable = HelpTable {
    title: "Editor - workspace search",
    here: "Here: normal mode - search",
    keys: &[
        (
            ":grep <pattern>",
            "grep",
            "The workspace search modal in Text mode, pre-filled with <pattern> (bare :grep: empty)",
        ),
        (
            ":grep --root <dir> <pattern>",
            "grep in dir",
            "The same, searching <dir> (~, .. and relative paths work)",
        ),
    ],
};

pub(crate) const OPTIONS: HelpTable = HelpTable {
    title: "Editor - display options (:set)",
    here: "Here: normal mode - options",
    keys: &[
        (":set nu / rnu / nonu", "line numbers", "Absolute (the default) / relative / no line numbers"),
        (":set wrap / nowrap", "wrap", "Wrap long lines / scroll sideways"),
        (":set list / nolist", "whitespace", "Whitespace marks and indent guides as [editor] configures them / none"),
        (
            ":set ws=<mode>",
            "whitespace mode",
            "Which whitespace gets a mark: none, boundary, trailing, selection or all (then what :set list restores)",
        ),
        (":set ig / noig", "indent guides", "Indent guides on / off"),
        (":set cul / nocul", "cursor line", "Band the cursor's line / not"),
        (":set cuc / nocuc", "cursor column", "Band the cursor's column / not"),
        (":set tws / notws", "trailing space", "Tint trailing whitespace / not"),
        (":set bp / nobp", "bracket colours", "Colour bracket pairs by depth / not"),
        (":set cc=80,120 / cc=", "rulers", "Ruler columns / none"),
        (":set ts=N", "tab width", "Tab width, 1..16"),
        (":set so=N", "scrolloff", "Keep N rows around the cursor ([editor] scrolloff)"),
        (":set bri / nobri", "breakindent", "Wrapped lines continue at their indent / at column 0"),
        (":set tt / nott", "trim on save", "Trim trailing whitespace on :w / not ([editor] trim_trailing)"),
        (
            ":colorscheme <name>",
            "colours",
            "Syntax colours for the session: dracula github-dark github-light solarized-dark solarized-light gruvbox-dark, or a .tmTheme (bare: the current one)",
        ),
    ],
};

pub(crate) const WORKSPACES: HelpTable = HelpTable {
    title: "Editor - workspaces",
    here: "Here: normal mode - workspaces",
    keys: &[
        (":wsave <name>", "save", "Save the buffers, the splits and the explorer as a workspace"),
        (
            ":wload <name>",
            "load",
            "Restore one (changed file buffers stay open in the shared store; refused while a scratch buffer has unsaved edits)",
        ),
        (":wlist / :ws", "list", "List the saved workspaces"),
        (":wdel <name>", "delete", "Delete a workspace"),
        (
            "<leader> w n / <leader> w p",
            "next / prev",
            "The next / previous workspace by name (a debug set's app row is skipped); in a debug set its next / previous app",
        ),
        (
            "<leader> w 1..9",
            "workspace N",
            "Workspace N: in a debug set its Nth app; debugging a project the header's Nth app (a debugged one comes to the front, one that only runs shows in Output); else the Nth saved workspace by name",
        ),
        (
            "<leader> w l",
            "list",
            "The saved workspaces, read now: type to filter, Enter switches as <leader> w N does (same refusals), Esc closes; the current one says (current), one another session has in front says (session N). In a debug set its apps come first with their state, the rest dimmed (a set switches only between its apps)",
        ),
    ],
};

pub(crate) const LEAVING: HelpTable = HelpTable {
    title: "Editor - leaving the editor",
    here: "Here: normal mode - other tabs",
    keys: &[
        ("<leader> 1..9", "tab N", "Jump to kludge tab N; the editor keeps its buffers and splits"),
        (":tab N", "tab N", "Jump to kludge tab N (from 1)"),
        (":tn / :tp", "next / prev tab", "The next / previous kludge tab (:tabnext / :tabprev too)"),
        ("<leader> i", "chat", "Focus the chat input (a bare i is insert mode)"),
        (
            ":cq",
            "abort edit",
            "In an edit session (kludge <file> as $EDITOR): close every buffer unsaved and exit 1, so a commit aborts; elsewhere it closes nothing",
        ),
    ],
};

pub(crate) const DEBUG: HelpTable = HelpTable {
    title: "Editor - debug (F-keys, with <leader> d fallback)",
    here: "Here: normal mode - debug",
    keys: &[
        (
            "F5 / <leader> d c",
            "launch / continue",
            "Open the launch picker (the debug document, then .vscode/launch.json), or continue a stopped program (<leader> d Enter too). A breakpoint hit brings the Editor forward from any tab and opens the debug panel",
        ),
        (
            "F9 / <leader> d b",
            "breakpoint",
            "Toggle a breakpoint on the cursor line (a running session gets it at once)",
        ),
        ("F10 / <leader> d n", "step over", "Step over (next line)"),
        (
            "F11 / F8 / <leader> d i",
            "step into",
            "Step into (F8 for when macOS takes F11)",
        ),
        ("S-F11 / S-F8 / <leader> d o", "step out", "Step out of the function"),
        (
            "S-F5 / <leader> d s",
            "stop",
            "Stop debugging (or stop the program the picker's r started)",
        ),
        ("<leader> d h", "pause", "Pause (halt) the running program"),
        (
            "<leader> d r",
            "restart",
            "End the session and launch the same configuration again (after a run: run it again)",
        ),
        (
            "<leader> d u",
            "run to cursor",
            "Continue to the cursor line (a one-shot breakpoint, gone at the next stop)",
        ),
        (
            "<leader> d e",
            "evaluate",
            "Evaluate at the cursor (the visual selection, else the dotted name) in the stopped frame: the value on the status line and in the debug output",
        ),
        (
            "<leader> d a",
            "watch",
            "Watch the expression at the cursor (added to Watches, saved)",
        ),
        (
            "<leader> d x",
            "exception filters",
            "Pick which exceptions stop the program (once a session has named its filters)",
        ),
        (
            "<leader> o",
            "panel",
            "Show / hide the debug panel (a launch opens it; focus stays in the buffer)",
        ),
        (
            "<leader> d t",
            "focus output",
            "Focus the debug output (again: back to the buffer)",
        ),
        (
            "<leader> d v / d f / d w",
            "focus pane",
            "Focus the variables / the call stack / the watches (again: back to the buffer)",
        ),
        (
            "<leader> d z",
            "zoom",
            "The focused pane fills the editor body (with none focused: the Output pane); again: back",
        ),
    ],
};

pub(crate) const BREAKPOINTS: HelpTable = HelpTable {
    title: "Editor - breakpoints and debug commands",
    here: "Here: normal mode - breakpoints",
    keys: &[
        (
            ":bpcond <expr>",
            "condition",
            "The breakpoint on the cursor line stops only when <expr> is true; :bpcond alone clears it (F9 sets the breakpoint first)",
        ),
        (
            ":bphit <expr>",
            "hit count",
            "Stop only when the hit count matches <expr> (>= 5, for one); :bphit alone clears it",
        ),
        (
            ":bplog <message>",
            "logpoint",
            "Log <message> and go on instead of stopping (a logpoint); :bplog alone clears it",
        ),
        (":bpinfo", "info", "The cursor line's breakpoint: its condition, hit count and log message"),
        (
            ":dapc / :dapn / :dapi / :dapo",
            "continue / step",
            "Continue (or launch), step over, step into, step out - for when a function key does not get through (:dcont :dn :di :do too)",
        ),
        (
            ":daps / :dapb",
            "stop / breakpoint",
            "Stop debugging / toggle the breakpoint on the cursor line (:ds :db too)",
        ),
    ],
};

pub(crate) const DEBUG_SETS: HelpTable = HelpTable {
    title: "Editor - debug sets (kludge debug --set)",
    here: "Here: normal mode - debug sets",
    keys: &[
        (
            "<leader> d d",
            "debugger off / on",
            "In a debug set: this app's debugger off (disconnected; the app keeps running, its breakpoints are kept) / on (attached again). The header lists every app: 1 api [attached]  2 web [stopped]  3 worker [off]; [waiting] until the app listens, [ended: <reason>] once its launcher says it ended - then nothing attaches by itself, and d d twice attaches again after a new launch",
        ),
        (
            "<leader> d g",
            "other stop",
            "Go to the other stopped app, named on the status line (also stopped: <app> at <file>:<line>). An app that stops comes to the front by itself unless the front app is stopped too; a restarted app's debugger attaches again by itself. The set opens on the app's entry file when its launcher names one (--entry), else on the explorer at the app's root: open a file with l / Enter or :e <path>, then F9 sets a breakpoint. With no file open the debug panel fills the body and its console has the keys (f zooms it, Esc gives the keys to the explorer). The console is the front app's output - prints and stderr (debugpy), console.log / console.error (node); <leader> w N shows that app's",
        ),
        (
            "<leader> d m",
            "rust debugger on / off",
            "A Python app with Rust (pyo3 / maturin) or C code: lldb-dap attached to the same process beside debugpy, or let go (the app and Python debugging carry on). An app Issei marks native gets it by itself. A breakpoint in a .rs / .c / .cpp / .h file goes to lldb-dap (pending until the extension loads), a .py one to debugpy; a stop in Rust brings the app forward with the header [stopped: rust], and the stack, variables and step keys are lldb's until F5 continues - while it is stopped Python is paused too, so the Python side answers nothing. <leader> d h pauses Python; a second press while it still runs pauses Rust. Missing lldb-dap is installed once with brew install lldb (the debug config's [native] install); d m while it installs cancels it. Off cases (macOS developer mode, ptrace_scope, a protected python) are one line naming the fix",
        ),
    ],
};

pub(crate) const DEBUG_PROJECT: HelpTable = HelpTable {
    title: "Editor - debugging a project (kludge debug --project)",
    here: "Here: normal mode - debugging a project",
    keys: &[
        (
            "<leader> d p",
            "debug a project",
            "Pick a project, one of its apps or a run profile from Issei and debug it here: Kludge starts issei launch (no pane), shows every app's output from its first line and attaches to each app as its debugger listens. Also F4 > Debug a project..., or kludge debug --project <slug> from a shell",
        ),
        (
            "<leader> d q",
            "stop the apps",
            "Stop the apps: Issei gets one SIGTERM, stops every app and restores the .env files; the status line says when they are down. Ending the session or the tab does the same",
        ),
        (
            "<leader> d l",
            "leave running",
            "Let this view go and leave the apps running (the server keeps Issei); kludge debug --project <slug> again takes them back and attaches. They stop when the kludge server stops",
        ),
        (
            "<leader> d k",
            "file tree / debug column",
            "Flip the left column between the debug column (Variables / Watch / Call Stack / Breakpoints, shown from the start in a terminal of 100 columns or more) and the file tree; the choice holds until the apps are down, when the file tree is back. Under 100 columns the column shows on the right at a stop, and <leader> d k keeps it there while the apps run",
        ),
    ],
};

pub(crate) const EMPTY: HelpTable = HelpTable {
    title: "Editor - no buffer open",
    here: "Here: no buffer open",
    keys: &[
        (
            ":e <path>",
            "open",
            "Open a file (created on :w when missing)",
        ),
        (
            ":enew",
            "scratch",
            "A new unnamed buffer (:w <path> saves it)",
        ),
        (
            ":wload <name>",
            "workspace",
            "Restore a saved workspace (:wlist lists them)",
        ),
        (
            "<leader> e",
            "explorer",
            "The file explorer sidebar: with no buffer open it has the keys (j / k, Enter opens)",
        ),
        (
            "<leader> f",
            "find file",
            "The workspace search modal, Files mode",
        ),
        ("<leader> p", "profile", "The profile picker"),
        (":", "command line", "Any ex command"),
        (
            "1..9 / q",
            "tab / quit",
            "The shell's keys work here: a digit jumps to a tab, q quits",
        ),
    ],
};

pub(crate) const EXPLORER: HelpTable = HelpTable {
    title: "Editor - file explorer (sidebar)",
    here: "Here: explorer sidebar",
    keys: &[
        ("j / k / Down / Up", "move", "Cursor down / up the tree"),
        ("g / G", "top / bottom", "First / last row"),
        (
            "l / o / Enter",
            "open",
            "Open the file in the active pane, or expand the directory",
        ),
        (
            "h",
            "collapse",
            "Collapse the directory, or go to its parent (from a revealed file, up to the top of the tree)",
        ),
        (
            "a",
            "new",
            "New file in the selected directory (a trailing / makes a directory)",
        ),
        (
            "r",
            "rename",
            "Rename the file / directory; open buffers follow it",
        ),
        (
            "d",
            "delete",
            "Delete (asks; to the trash when `trash` is on PATH); its buffers close",
        ),
        ("y", "copy path", "Copy the path to the clipboard"),
        (".", "hidden", "Show / hide hidden files"),
        ("u", "refresh", "Re-read the tree from disk"),
        ("S-Left / S-Right", "resize", "Narrow / widen the sidebar"),
        (
            "Esc / <leader> l",
            "leave",
            "Back to the panes (with no buffer open the explorer keeps the keys)",
        ),
        ("<leader> e", "close", "Hide the sidebar"),
    ],
};

pub(crate) const TREE_NAME: HelpTable = HelpTable {
    title: "Editor - file tree name prompt",
    here: "Here: file tree prompt",
    keys: &[
        (
            "type",
            "name",
            "The new name (a trailing / makes a directory)",
        ),
        ("Enter", "do it", "Create / rename"),
        ("Backspace", "delete", "Delete the last character"),
        ("Esc", "cancel", "Back without changing anything"),
    ],
};

pub(crate) const TREE_DELETE: HelpTable = HelpTable {
    title: "Editor - file tree delete",
    here: "Here: file tree delete",
    keys: &[
        (
            "y",
            "delete",
            "Delete it (to the trash when `trash` is on PATH); its buffers close",
        ),
        ("any other key", "cancel", "Keep it"),
    ],
};

/// The focused markdown preview.
pub(crate) const PREVIEW: HelpTable = HelpTable {
    title: "Editor - markdown preview",
    here: "Here: markdown preview",
    keys: &[
        (
            ":preview / <leader> m p",
            "preview",
            "From a markdown buffer: its rendered markdown in a split at the right, following edits and the cursor's heading. Again (or <leader> l from the rightmost pane): the preview takes the keys / gives them back",
        ),
        (
            ":preview! / <leader> m o",
            "md viewer",
            "Open the file in [ui] markdown_viewer (default mdx; missing or empty: the OS opener)",
        ),
        (
            "h j k l w b e 0 $",
            "move",
            "vim motions over the rendered markdown (read-only; counts: 3j)",
        ),
        (
            "gg G { } % PgUp PgDn zz",
            "jump",
            "Top / bottom, paragraphs, the matching bracket, a page, centre",
        ),
        (
            "v V y yy Y",
            "copy",
            "Select chars / lines of the rendered text and copy them",
        ),
        ("/ ? n N", "search", "Search the rendered text"),
        (":q", "close", "Close the preview"),
        (
            "Esc / h at col 0 / <leader> h",
            "back",
            "Hand the keys back to the buffer (the preview keeps following it)",
        ),
    ],
};

/// References, symbols, the diagnostics list, the buffer picker, recent
/// files and the notes linking a symbol.
pub(crate) const PICKER: HelpTable = HelpTable {
    title: "Editor - picker",
    here: "Here: location picker",
    keys: &[
        (
            "type",
            "filter",
            "Narrow the list (matches the label and the location)",
        ),
        ("Backspace", "unfilter", "Delete the last filter character"),
        ("Up / Down", "move", "Move the selection"),
        ("PgUp / PgDn", "page", "Move ten rows"),
        ("Home / End", "first / last", "First / last row"),
        (
            "Enter",
            "jump",
            "Go there (the jump is recorded: <leader> [ comes back); a note opens in the Notes tab; a workspace (<leader> w l) is switched to",
        ),
        ("Esc", "close", "Close the picker"),
    ],
};

pub(crate) const RENAME: HelpTable = HelpTable {
    title: "Editor - rename prompt",
    here: "Here: rename prompt",
    keys: &[
        (
            "type",
            "name",
            "The new name (prefilled with the symbol under the cursor)",
        ),
        (
            "Enter",
            "rename",
            "Rename through the language server, in every file",
        ),
        ("Backspace", "delete", "Delete the last character"),
        ("Esc", "cancel", "Back without renaming"),
    ],
};

/// The read-only popup: the hunk preview, the line's diagnostics, the
/// doc-comment diff.
pub(crate) const POPUP: HelpTable = HelpTable {
    title: "Editor - popup",
    here: "Here: popup",
    keys: &[
        (
            "j k w b / ?",
            "move / search",
            "A read-only viewer: every motion, / and ? search",
        ),
        (
            "v / V then y",
            "copy",
            "Select and yank (Y: the whole text)",
        ),
        (
            "y / n",
            "apply / discard",
            "The doc-comment diff: apply it (one undo step) / throw it away",
        ),
        ("q / Esc", "close", "Close the popup"),
    ],
};

/// A yes / no on the status line (`<leader> g r`).
pub(crate) const CONFIRM: HelpTable = HelpTable {
    title: "Editor - confirm (y / n)",
    here: "Here: confirm",
    keys: &[
        ("y", "yes", "Do it (reset the hunk)"),
        ("any other key", "no", "Cancel"),
    ],
};

pub(crate) const CODE_ACTIONS: HelpTable = HelpTable {
    title: "Editor - code actions popup",
    here: "Here: code actions",
    keys: &[
        ("Down / Tab", "next", "Select the next action (wraps)"),
        ("Up / S-Tab", "previous", "Select the previous action (wraps)"),
        ("Enter", "apply", "Apply the selected action"),
        ("Esc", "close", "Close the popup"),
    ],
};

/// The F5 launch picker.
pub(crate) const DAP_LAUNCH: HelpTable = HelpTable {
    title: "Editor - debug launch picker (F5)",
    here: "Here: debug picker",
    keys: &[
        ("j / k / Down / Up", "move", "Select a launch configuration"),
        ("g / G / Home / End", "first / last", "First / last configuration"),
        ("Enter / F5", "debug", "Launch the selected configuration under the debugger"),
        ("1..9", "launch N", "Launch the Nth configuration"),
        (
            "r",
            "run",
            "Run it without the debugger: the output in the debug panel, S-F5 stops it, <leader> d r runs it again",
        ),
        (
            "?",
            "why skipped",
            "The .vscode/launch.json configurations left out, and why (? / Esc back)",
        ),
        ("Esc", "cancel", "Close the picker"),
    ],
};

/// `<leader> d x`.
pub(crate) const DAP_EXCEPTIONS: HelpTable = HelpTable {
    title: "Editor - exception filters (<leader> d x)",
    here: "Here: exception filters",
    keys: &[
        ("j / k / Down / Up", "move", "Select a filter"),
        ("g / G / Home / End", "first / last", "First / last filter"),
        (
            "t / Enter",
            "toggle",
            "Turn the filter on / off (a running session gets it at once)",
        ),
        ("Esc / q", "close", "Close the picker"),
    ],
};

/// A project's bottom panel (focused) on OUTPUT or ISSEI.
pub(crate) const DEBUG_PROJECT_PANEL: HelpTable = HelpTable {
    title: "Editor - a project's bottom panel",
    here: "Here: bottom panel",
    keys: &[
        (
            "o / c / i",
            "tab",
            "OUTPUT (the apps' stdout / stderr, from Issei), DEBUG CONSOLE (the front app's debugger messages and : expressions), ISSEI (Issei's own lines: env written, pre-steps, failures)",
        ),
        (
            "s",
            "source",
            "Whose output OUTPUT shows: the front app, each app in turn, then every app with each line tagged [app]",
        ),
        ("f", "zoom", "The bottom panel fills the body; again: back"),
        (
            "= / -",
            "height",
            "Two rows more / less than a third of the body",
        ),
        (
            "G / k",
            "follow",
            "G goes to the tail and follows new lines; moving up stops following. The viewer keys work: j k / ? n v V y Y",
        ),
        (
            "Esc / q / Tab",
            "leave / next",
            "Give the keys back to the code / the next pane (Call Stack)",
        ),
    ],
};

/// The debug panel's Output pane (focused): the viewer vocabulary.
pub(crate) const DAP_OUTPUT: HelpTable = HelpTable {
    title: "Editor - debug output",
    here: "Here: debug output",
    keys: &[
        (
            "t",
            "console / protocol",
            "Switch the view: the console (the program's output, notes, the REPL - the default) or the protocol trace (every debug-adapter message, stamped)",
        ),
        (
            "h j k l w b e 0 ^ $",
            "move",
            "Move through the debug output (counts work: 5j); PgUp / PgDn a page, zz centres",
        ),
        (
            "Home / End",
            "line start / end",
            "The start / end of the line (as 0 / $); long lines wrap, so the end is on screen",
        ),
        (
            "gg / G",
            "top / tail",
            "First line / the tail - G follows new output again (moving up stops following)",
        ),
        (
            "{ } %",
            "jump",
            "Previous / next blank line, the matching bracket",
        ),
        (
            "/ ? n N",
            "search",
            "Search the output forward / backward; next / previous hit",
        ),
        (
            "v / V then y",
            "copy",
            "Select characters / lines and copy them (the system clipboard; \"a names a register)",
        ),
        (
            "yy / Y",
            "copy line / all",
            "Copy the line / the whole output",
        ),
        (
            ":",
            "repl",
            "A one-line prompt: Enter evaluates the expression in the stopped frame and the value appends here",
        ),
        (
            "f",
            "zoom",
            "The pane fills the editor body (again: back); z here is the viewer's zz / za",
        ),
        (
            "= / -",
            "height",
            "Grow / shrink the debug panel by 2 rows ([editor] debug_panel_height is where it starts)",
        ),
        (
            "Tab",
            "next pane",
            "Focus the next pane: Stack, Variables, Watches, Output (a narrow panel shows only the focused one)",
        ),
        (
            "Esc / q",
            "leave",
            "Back to the buffer (Esc drops a selection or search first)",
        ),
        (
            "<leader> o",
            "hide",
            "Hide the debug panel (<leader> d t focuses the output again)",
        ),
        (
            "F5 F10 F11 S-F11",
            "debug",
            "Continue, step over / into / out - from the panel too",
        ),
    ],
};

/// The REPL line open in the Output pane.
pub(crate) const DAP_REPL: HelpTable = HelpTable {
    title: "Editor - debug REPL line",
    here: "Here: debug repl",
    keys: &[
        (
            "type",
            "expression",
            "The expression (the leader, q and digits are text here)",
        ),
        (
            "Enter",
            "evaluate",
            "Evaluate in the stopped frame; `> expr` and the value append to the output",
        ),
        (
            "Up / Down",
            "history",
            "Older / newer lines (this session, 50)",
        ),
        ("Backspace", "delete", "Delete the last character"),
        ("Esc", "close", "Close the line (the output keeps the keys)"),
        (
            "F5 F10 F11 S-F11",
            "debug",
            "Continue, step over / into / out - with the line open",
        ),
    ],
};

/// The debug panel's Stack pane (focused).
pub(crate) const DAP_STACK: HelpTable = HelpTable {
    title: "Editor - debug call stack",
    here: "Here: debug call stack",
    keys: &[
        ("j / k / g / G", "move", "Select a frame (Down / Up / Home / End too)"),
        (
            "Enter",
            "select",
            "Show the frame: its source in the buffer, its variables in Variables",
        ),
        (
            "t / ] / [",
            "thread",
            "Next / next / previous thread (when there is more than one)",
        ),
        ("z / f", "zoom", "The pane fills the editor body"),
        (
            "= / -",
            "height",
            "Grow / shrink the debug panel by 2 rows (this session)",
        ),
        (
            "Tab",
            "next pane",
            "Focus the next pane: Variables, Watches, Output, Stack",
        ),
        ("Esc / q", "leave", "Back to the buffer"),
        ("<leader> o", "hide", "Hide the debug panel"),
    ],
};

/// The debug panel's Variables pane (focused).
pub(crate) const DAP_VARIABLES: HelpTable = HelpTable {
    title: "Editor - debug variables",
    here: "Here: debug variables",
    keys: &[
        ("j / k / g / G", "move", "Select a variable (Down / Up / Home / End too)"),
        (
            "l / Enter",
            "expand",
            "Show a structured variable's children below it (200 at most, then `... N more`); Enter on an open one collapses it",
        ),
        (
            "h",
            "collapse / parent",
            "Collapse the open variable, else go to its parent",
        ),
        (
            "c",
            "set value",
            "Set the variable's value: a prompt on the pane's bottom row, Enter sets (the watches refresh), Esc cancels (adapters that support it)",
        ),
        (
            "a",
            "watch",
            "Add the variable to Watches (its evaluateName, else its name)",
        ),
        (
            "y / Y",
            "copy",
            "Copy `name = value` of the row / every shown row (indented)",
        ),
        ("s", "scope", "Next scope (Locals, Globals, ...)"),
        (
            "z / f",
            "zoom",
            "The pane fills the editor body (long values)",
        ),
        (
            "= / -",
            "height",
            "Grow / shrink the debug panel by 2 rows (this session)",
        ),
        (
            "Tab",
            "next pane",
            "Focus the next pane: Watches, Output, Stack, Variables",
        ),
        ("Esc / q", "leave", "Back to the buffer"),
        ("<leader> o", "hide", "Hide the debug panel"),
    ],
};

/// The debug panel's Watches pane (focused).
pub(crate) const DAP_WATCHES: HelpTable = HelpTable {
    title: "Editor - debug watches",
    here: "Here: debug watches",
    keys: &[
        ("j / k / g / G", "move", "Select a watch (Down / Up / Home / End too)"),
        ("n", "new", "Add a watch expression: a prompt, Enter saves, Esc cancels"),
        ("e", "edit", "Change the selected watch's expression (the same prompt)"),
        ("d", "delete", "Remove the selected watch"),
        ("y", "copy", "Copy `expr = value` of the row"),
        ("z / f", "zoom", "The pane fills the editor body"),
        (
            "= / -",
            "height",
            "Grow / shrink the debug panel by 2 rows (this session)",
        ),
        (
            "Tab",
            "next pane",
            "Focus the next pane: Output, Stack, Variables, Watches",
        ),
        ("Esc / q", "leave", "Back to the buffer"),
        ("<leader> o", "hide", "Hide the debug panel"),
    ],
};
