//! qutebrowser's default key bindings (generated from `configdata.yml`, `bindings.default`).
//! Keys use the `<Ctrl-x>` syntax from `keys.rs`; values are command lines.

/// `(mode, [(keys, command)])` for every mode that has default bindings.
pub const DEFAULT_BINDINGS: &[(&str, &[(&str, &str)])] = &[
    (
        "normal",
        &[
            // Ermine's (3.17): Escape also hides the downloads bar (qutebrowser's line, then
            // `download-bar-toggle --hide`, which does nothing while the bar is hidden).
            (
                "<Escape>",
                "clear-keychain ;; search ;; fullscreen --leave ;; download-bar-toggle --hide",
            ),
            ("o", "cmd-set-text -s :open"),
            ("go", "cmd-set-text :open {url:pretty}"),
            ("O", "cmd-set-text -s :open -t"),
            ("gO", "cmd-set-text :open -t -r {url:pretty}"),
            ("xo", "cmd-set-text -s :open -b"),
            ("xO", "cmd-set-text :open -b -r {url:pretty}"),
            // Ermine's: hide and show the tab bar and the pane borders (the `x` toggles
            // qutebrowser users bind themselves).
            ("xt", "config-cycle tabs.show always never"),
            ("xb", "config-cycle panes.borders"),
            // Ermine's (3.13): the title bar and the tab bar together, for this run.
            ("xx", "window-top-toggle"),
            // `xd` (the downloads bar) is with the download keys below, so `:keys` lists
            // it after them.
            ("wo", "cmd-set-text -s :open -w"),
            ("wO", "cmd-set-text :open -w {url:pretty}"),
            ("/", "cmd-set-text /"),
            ("?", "cmd-set-text ?"),
            (":", "cmd-set-text :"),
            ("ga", "open -t"),
            ("<Ctrl-T>", "open -t"),
            ("<Ctrl-N>", "open -w"),
            ("<Ctrl-Shift-N>", "open -p"),
            ("d", "tab-close"),
            ("<Ctrl-W>", "tab-close"),
            ("<Ctrl-Shift-W>", "close"),
            ("D", "tab-close -o"),
            ("co", "tab-only"),
            ("T", "cmd-set-text -sr :tab-focus"),
            ("gm", "tab-move"),
            ("gK", "tab-move -"),
            ("gJ", "tab-move +"),
            ("J", "tab-next"),
            ("<Ctrl-PgDown>", "tab-next"),
            ("K", "tab-prev"),
            ("<Ctrl-PgUp>", "tab-prev"),
            ("gC", "tab-clone"),
            ("r", "reload"),
            ("<F5>", "reload"),
            ("R", "reload -f"),
            ("<Ctrl-F5>", "reload -f"),
            ("H", "back"),
            ("<back>", "back"),
            ("th", "back -t"),
            ("wh", "back -w"),
            ("L", "forward"),
            ("<forward>", "forward"),
            ("tl", "forward -t"),
            ("wl", "forward -w"),
            ("<F11>", "fullscreen"),
            ("f", "hint"),
            ("F", "hint all tab"),
            ("wf", "hint all window"),
            (";b", "hint all tab-bg"),
            // Ermine: a link into a new pane of this tab.
            (";p", "hint links pane"),
            (";f", "hint all tab-fg"),
            (";h", "hint all hover"),
            (";i", "hint images"),
            (";I", "hint images tab"),
            (";o", "hint links fill :open {hint-url}"),
            (";O", "hint links fill :open -t -r {hint-url}"),
            (";y", "hint links yank"),
            (";Y", "hint links yank-primary"),
            (";r", "hint --rapid links tab-bg"),
            (";R", "hint --rapid links window"),
            (";d", "hint links download"),
            (";t", "hint inputs"),
            // Ermine: put the caret at the start of a text block and enter caret mode.
            (";c", "hint text caret"),
            ("gi", "hint inputs --first"),
            ("gI", "focus-input"),
            // Ermine: lynx's link keys. Shift+Down/Up move a highlight through the
            // elements `f` labels, Shift+Right follows it, Shift+Left goes back. A focused
            // text field keeps Shift+arrows for its selection
            // (`ModeManager::field_keeps`); the plain arrows stay unbound (the page
            // scrolls with them).
            ("<Shift-Down>", "link-select next"),
            ("<Shift-Up>", "link-select prev"),
            ("<Shift-Right>", "link-follow"),
            ("<Shift-Left>", "back"),
            // Ermine: into the frames of the page and back (vimium's `gF` is the main
            // frame; its `gf`, next frame, is qutebrowser's view-source here, so next
            // and previous are `]f`/`[f`, like `]]`/`[[`).
            ("]f", "frame-focus next"),
            ("[f", "frame-focus prev"),
            ("gF", "frame-focus main"),
            ("h", "scroll left"),
            ("j", "scroll down"),
            ("k", "scroll up"),
            ("l", "scroll right"),
            ("u", "undo"),
            ("U", "undo -w"),
            ("<Ctrl-Shift-T>", "undo"),
            ("gg", "scroll-to-perc 0"),
            ("G", "scroll-to-perc"),
            ("n", "search-next"),
            ("N", "search-prev"),
            ("i", "mode-enter insert"),
            ("v", "mode-enter caret"),
            ("V", "mode-enter caret ;; selection-toggle --line"),
            ("`", "mode-enter set_mark"),
            ("'", "mode-enter jump_mark"),
            ("yy", "yank"),
            ("yY", "yank -s"),
            ("yt", "yank title"),
            ("yT", "yank title -s"),
            ("yd", "yank domain"),
            ("yD", "yank domain -s"),
            ("yp", "yank pretty-url"),
            ("yP", "yank pretty-url -s"),
            ("ym", "yank inline [{title}]({url:yank})"),
            ("yM", "yank inline [{title}]({url:yank}) -s"),
            ("pp", "open -- {clipboard}"),
            ("pP", "open -- {primary}"),
            ("Pp", "open -t -- {clipboard}"),
            ("PP", "open -t -- {primary}"),
            ("wp", "open -w -- {clipboard}"),
            ("wP", "open -w -- {primary}"),
            ("m", "quickmark-save"),
            ("b", "cmd-set-text -s :quickmark-load"),
            ("B", "cmd-set-text -s :quickmark-load -t"),
            ("wb", "cmd-set-text -s :quickmark-load -w"),
            ("M", "bookmark-add"),
            ("gM", "bookmark-add --ask-folder"),
            ("gb", "cmd-set-text -s :bookmark-load"),
            ("gB", "cmd-set-text -s :bookmark-load -t"),
            ("wB", "cmd-set-text -s :bookmark-load -w"),
            ("sf", "save"),
            ("ss", "cmd-set-text -s :set"),
            ("sl", "cmd-set-text -s :set -t"),
            ("sk", "cmd-set-text -s :bind"),
            ("-", "zoom-out"),
            ("+", "zoom-in"),
            ("=", "zoom"),
            ("[[", "navigate prev"),
            ("]]", "navigate next"),
            ("{{", "navigate prev -t"),
            ("}}", "navigate next -t"),
            ("gu", "navigate up"),
            ("gU", "navigate up -t"),
            ("<Ctrl-A>", "navigate increment"),
            ("<Ctrl-X>", "navigate decrement"),
            ("wi", "devtools"),
            ("wIh", "devtools left"),
            ("wIj", "devtools bottom"),
            ("wIk", "devtools top"),
            ("wIl", "devtools right"),
            ("wIw", "devtools window"),
            ("wIf", "devtools-focus"),
            ("gd", "download"),
            ("ad", "download-cancel"),
            ("cd", "download-clear"),
            // Ermine's (3.17): the downloads bar out of the way, with the `x` toggles of
            // the window's bars; its downloads go on in the background.
            ("xd", "download-bar-toggle"),
            ("gf", "view-source"),
            ("gt", "cmd-set-text -s :tab-select"),
            // Ermine's (3.13): switch by tab name; the completion lists named tabs first.
            ("gn", "cmd-set-text :tab-select name:"),
            ("<Ctrl-Tab>", "tab-focus last"),
            ("<Ctrl-Shift-Tab>", "nop"),
            ("<Ctrl-^>", "tab-focus last"),
            ("<Ctrl-V>", "mode-enter passthrough"),
            ("<Ctrl-Q>", "quit"),
            // Ermine: the searchable bindings list, kludge-style (`<leader> ?`, F1).
            ("<Space>?", "keys"),
            ("<F1>", "keys"),
            // Ermine: the pane commands behind the leader (0.20's chords, dwm's letters).
            ("<Space>t", "pane-zoom"),
            ("<Space>f", "pane-fullscreen"),
            ("<Space>0", "pane-reset"),
            ("<Space>h", "pane-focus left"),
            ("<Space>l", "pane-focus right"),
            ("<Space>j", "pane-focus down"),
            ("<Space>k", "pane-focus up"),
            ("<Space>m", "pane-focus master"),
            ("<Space><Return>", "pane-promote"),
            ("<Space>,", "pane-ratio -"),
            ("<Space>.", "pane-ratio +"),
            ("<Space>i", "pane-masters +"),
            ("<Space>d", "pane-masters -"),
            // Ermine: the bookmark picker, a label per bookmark (`Sb` stays qutebrowser's list).
            ("<Space>b", "bookmark-jump"),
            // Ermine: fill a saved login (Bitwarden's key), here and in a field.
            ("<Ctrl-Shift-L>", "password-fill"),
            // The plyterm chords (`<Meta-...>` and `<Alt-...>`) are in `PANE_CHORDS`.
            ("ZQ", "quit"),
            ("ZZ", "quit --save"),
            ("<Ctrl-F>", "scroll-page 0 1"),
            ("<Ctrl-B>", "scroll-page 0 -1"),
            ("<Ctrl-D>", "scroll-page 0 0.5"),
            ("<Ctrl-U>", "scroll-page 0 -0.5"),
            ("<Alt-1>", "tab-focus 1"),
            ("g0", "tab-focus 1"),
            ("g^", "tab-focus 1"),
            ("<Alt-2>", "tab-focus 2"),
            ("<Alt-3>", "tab-focus 3"),
            ("<Alt-4>", "tab-focus 4"),
            ("<Alt-5>", "tab-focus 5"),
            ("<Alt-6>", "tab-focus 6"),
            ("<Alt-7>", "tab-focus 7"),
            ("<Alt-8>", "tab-focus 8"),
            ("<Alt-9>", "tab-focus -1"),
            ("g$", "tab-focus -1"),
            ("<Ctrl-h>", "home"),
            ("<Ctrl-s>", "stop"),
            ("<Ctrl-Alt-p>", "print"),
            ("Ss", "set"),
            ("Sb", "bookmark-list --jump"),
            ("Sq", "bookmark-list"),
            ("Sh", "history"),
            ("<Return>", "selection-follow"),
            ("<Ctrl-Return>", "selection-follow -t"),
            (".", "cmd-repeat-last"),
            ("<Ctrl-p>", "tab-pin"),
            ("<Alt-m>", "tab-mute"),
            ("gD", "tab-give"),
            ("q", "macro-record"),
            ("@", "macro-run"),
            (
                "tsh",
                "config-cycle -p -t -u *://{url:host}/* content.javascript.enabled",
            ),
            (
                "tSh",
                "config-cycle -p -u *://{url:host}/* content.javascript.enabled",
            ),
            (
                "tsH",
                "config-cycle -p -t -u *://*.{url:host}/* content.javascript.enabled",
            ),
            (
                "tSH",
                "config-cycle -p -u *://*.{url:host}/* content.javascript.enabled",
            ),
            (
                "tsu",
                "config-cycle -p -t -u {url} content.javascript.enabled ;; reload",
            ),
            (
                "tSu",
                "config-cycle -p -u {url} content.javascript.enabled ;; reload",
            ),
            // qutebrowser's `tp*`/`tP*` toggle `content.plugins`: Chromium has no plugins
            // (its PDF viewer is built in), so Ermine leaves them unbound.
            (
                "tih",
                "config-cycle -p -t -u *://{url:host}/* content.images ;; reload",
            ),
            (
                "tIh",
                "config-cycle -p -u *://{url:host}/* content.images ;; reload",
            ),
            (
                "tiH",
                "config-cycle -p -t -u *://*.{url:host}/* content.images ;; reload",
            ),
            (
                "tIH",
                "config-cycle -p -u *://*.{url:host}/* content.images ;; reload",
            ),
            (
                "tiu",
                "config-cycle -p -t -u {url} content.images ;; reload",
            ),
            ("tIu", "config-cycle -p -u {url} content.images ;; reload"),
            (
                "tch",
                "config-cycle -p -t -u *://{url:host}/* content.cookies.accept",
            ),
            (
                "tCh",
                "config-cycle -p -u *://{url:host}/* content.cookies.accept",
            ),
            (
                "tcH",
                "config-cycle -p -t -u *://*.{url:host}/* content.cookies.accept",
            ),
            (
                "tCH",
                "config-cycle -p -u *://*.{url:host}/* content.cookies.accept",
            ),
            ("tcu", "config-cycle -p -t -u {url} content.cookies.accept"),
            ("tCu", "config-cycle -p -u {url} content.cookies.accept"),
        ],
    ),
    (
        "insert",
        &[
            ("<Ctrl-E>", "edit-text"),
            ("<Ctrl-Shift-L>", "password-fill"),
            ("<Shift-Ins>", "insert-text -- {primary}"),
            ("<Escape>", "mode-leave"),
            ("<Shift-Escape>", "fake-key <Escape>"),
        ],
    ),
    (
        "hint",
        &[
            ("<Return>", "hint-follow"),
            ("<Ctrl-R>", "hint --rapid links tab-bg"),
            ("<Ctrl-F>", "hint links"),
            ("<Ctrl-B>", "hint all tab-bg"),
            ("<Escape>", "mode-leave"),
        ],
    ),
    ("passthrough", &[("<Shift-Escape>", "mode-leave")]),
    (
        "command",
        &[
            ("<Ctrl-P>", "command-history-prev"),
            ("<Ctrl-N>", "command-history-next"),
            ("<Up>", "completion-item-focus --history prev"),
            ("<Down>", "completion-item-focus --history next"),
            ("<Shift-Tab>", "completion-item-focus prev"),
            ("<Tab>", "completion-item-focus next"),
            ("<Ctrl-Tab>", "completion-item-focus next-category"),
            ("<Ctrl-Shift-Tab>", "completion-item-focus prev-category"),
            ("<PgDown>", "completion-item-focus next-page"),
            ("<PgUp>", "completion-item-focus prev-page"),
            ("<Ctrl-D>", "completion-item-del"),
            ("<Shift-Delete>", "completion-item-del"),
            ("<Ctrl-C>", "completion-item-yank"),
            ("<Ctrl-Shift-C>", "completion-item-yank --sel"),
            ("<Return>", "command-accept"),
            ("<Ctrl-Return>", "command-accept --rapid"),
            ("<Ctrl-B>", "rl-backward-char"),
            ("<Ctrl-F>", "rl-forward-char"),
            ("<Alt-B>", "rl-backward-word"),
            ("<Alt-F>", "rl-forward-word"),
            ("<Ctrl-A>", "rl-beginning-of-line"),
            ("<Ctrl-E>", "rl-end-of-line"),
            ("<Ctrl-U>", "rl-unix-line-discard"),
            ("<Ctrl-K>", "rl-kill-line"),
            ("<Alt-D>", "rl-kill-word"),
            ("<Ctrl-W>", "rl-rubout \" \""),
            ("<Ctrl-Shift-W>", "rl-filename-rubout"),
            ("<Alt-Backspace>", "rl-backward-kill-word"),
            ("<Ctrl-Y>", "rl-yank"),
            ("<Ctrl-?>", "rl-delete-char"),
            ("<Ctrl-H>", "rl-backward-delete-char"),
            ("<Escape>", "mode-leave"),
        ],
    ),
    (
        "prompt",
        &[
            ("<Return>", "prompt-accept"),
            ("<Ctrl-X>", "prompt-open-download"),
            ("<Ctrl-P>", "prompt-open-download --pdfjs"),
            ("<Shift-Tab>", "prompt-item-focus prev"),
            ("<Up>", "prompt-item-focus prev"),
            ("<Tab>", "prompt-item-focus next"),
            ("<Down>", "prompt-item-focus next"),
            ("<Alt-Y>", "prompt-yank"),
            ("<Alt-Shift-Y>", "prompt-yank --sel"),
            ("<Alt-E>", "prompt-fileselect-external"),
            ("<Ctrl-B>", "rl-backward-char"),
            ("<Ctrl-F>", "rl-forward-char"),
            ("<Alt-B>", "rl-backward-word"),
            ("<Alt-F>", "rl-forward-word"),
            ("<Ctrl-A>", "rl-beginning-of-line"),
            ("<Ctrl-E>", "rl-end-of-line"),
            ("<Ctrl-U>", "rl-unix-line-discard"),
            ("<Ctrl-K>", "rl-kill-line"),
            ("<Alt-D>", "rl-kill-word"),
            ("<Ctrl-W>", "rl-rubout \" \""),
            ("<Ctrl-Shift-W>", "rl-filename-rubout"),
            ("<Alt-Backspace>", "rl-backward-kill-word"),
            ("<Ctrl-?>", "rl-delete-char"),
            ("<Ctrl-H>", "rl-backward-delete-char"),
            ("<Ctrl-Y>", "rl-yank"),
            ("<Escape>", "mode-leave"),
        ],
    ),
    (
        "yesno",
        &[
            ("<Return>", "prompt-accept"),
            ("y", "prompt-accept yes"),
            ("n", "prompt-accept no"),
            ("Y", "prompt-accept --save yes"),
            ("N", "prompt-accept --save no"),
            ("<Alt-Y>", "prompt-yank"),
            ("<Alt-Shift-Y>", "prompt-yank --sel"),
            ("<Escape>", "mode-leave"),
        ],
    ),
    (
        "caret",
        &[
            ("v", "selection-toggle"),
            ("V", "selection-toggle --line"),
            ("<Space>", "selection-toggle"),
            ("<Ctrl-Space>", "selection-drop"),
            ("c", "mode-enter normal"),
            ("j", "move-to-next-line"),
            ("k", "move-to-prev-line"),
            ("l", "move-to-next-char"),
            ("h", "move-to-prev-char"),
            ("e", "move-to-end-of-word"),
            ("w", "move-to-next-word"),
            ("b", "move-to-prev-word"),
            ("o", "selection-reverse"),
            ("]", "move-to-start-of-next-block"),
            ("[", "move-to-start-of-prev-block"),
            ("}", "move-to-end-of-next-block"),
            ("{", "move-to-end-of-prev-block"),
            ("0", "move-to-start-of-line"),
            ("$", "move-to-end-of-line"),
            ("gg", "move-to-start-of-document"),
            ("G", "move-to-end-of-document"),
            ("Y", "yank selection -s"),
            ("y", "yank selection"),
            ("<Return>", "yank selection"),
            ("H", "scroll left"),
            ("J", "scroll down"),
            ("K", "scroll up"),
            ("L", "scroll right"),
            ("<Escape>", "mode-leave"),
            // Ermine: the arrows move as `h` `j` `k` `l` do; with Shift they start a
            // selection (if none is on) and extend it, as in a text editor.
            ("<Left>", "move-to-prev-char"),
            ("<Down>", "move-to-next-line"),
            ("<Up>", "move-to-prev-line"),
            ("<Right>", "move-to-next-char"),
            ("<Shift-Left>", "selection-toggle --on ;; move-to-prev-char"),
            ("<Shift-Down>", "selection-toggle --on ;; move-to-next-line"),
            ("<Shift-Up>", "selection-toggle --on ;; move-to-prev-line"),
            (
                "<Shift-Right>",
                "selection-toggle --on ;; move-to-next-char",
            ),
            // Ermine: jump the caret to a hinted text block, or to a search match.
            ("f", "hint text caret"),
            ("/", "cmd-set-text /"),
            ("?", "cmd-set-text ?"),
        ],
    ),
    ("register", &[("<Escape>", "mode-leave")]),
];

/// Ermine: plyterm's pane and tab chords (its README, "Groups", "Splits & panes", "Tabs"),
/// written with `<Meta-...>` (⌘). [`default_bindings`] binds each in normal mode with Meta
/// and with the platform's second modifier (macOS Alt, Linux Ctrl+Alt: [`linux`]), and in
/// insert and passthrough mode with the platform's modifier (macOS ⌘, Linux Ctrl+Alt),
/// except [`TEXT_FIELD_CHORDS`] and, on Linux, [`LINUX_WM_CHORDS`]. Two keys, never three:
/// a ⌘ chord and one letter for the `⌘p` (panes) and `⌘t` (tabs) groups.
pub const PANE_CHORDS: &[(&str, &str)] = &[
    // New pane: plyterm's split right, new pane, split down, new stacked pane. Under dwm
    // every pane but the masters is in the stack, so they all mean `pane-new`.
    ("<Meta-d>", "pane-new"),
    ("<Meta-p>n", "pane-new"),
    ("<Meta-Shift-p>", "pane-new"),
    ("<Meta-p>s", "pane-new"),
    ("<Meta-p>d", "pane-new"),
    ("<Meta-w>", "pane-close"),
    ("<Meta-p>x", "pane-close"),
    ("<Meta-h>", "pane-focus left"),
    ("<Meta-j>", "pane-focus down"),
    ("<Meta-k>", "pane-focus up"),
    ("<Meta-l>", "pane-focus right"),
    ("<Meta-Shift-Left>", "pane-focus left"),
    ("<Meta-Shift-Down>", "pane-focus down"),
    ("<Meta-Shift-Up>", "pane-focus up"),
    ("<Meta-Shift-Right>", "pane-focus right"),
    ("<Meta-n>", "pane-focus next"),
    // dwm has one master share, so only left/right resize; `⌘↑`/`⌘↓` stay free.
    ("<Meta-Left>", "pane-ratio -"),
    ("<Meta-Right>", "pane-ratio +"),
    ("<Meta-z>", "pane-zoom"),
    ("<Meta-p>z", "pane-zoom"),
    ("<Meta-p>f", "pane-fullscreen"),
    ("<Meta-p>0", "pane-reset"),
    ("<Meta-Return>", "pane-promote"),
    ("<Meta-p>p", "pane-promote"),
    ("<Meta-p>=", "pane-masters +"),
    ("<Meta-p>-", "pane-masters -"),
    ("<Meta-p>b", "pane-break"),
    ("<Meta-p>m", "pane-move"),
    // Ermine: the other way round, every pane of another tab into this one.
    ("<Meta-p>M", "tab-merge"),
    ("<Meta-p>t", "pane-layout toggle"),
    ("<Meta-r>", "pane-rename"),
    ("<Meta-p>c", "pane-rename"),
    // Tabs.
    ("<Meta-t>n", "open -t"),
    ("<Meta-t>x", "tab-close"),
    ("<Meta-x>", "tab-close"),
    ("<Meta-t>h", "tab-prev"),
    ("<Meta-t>l", "tab-next"),
    ("<Meta-[>", "tab-prev"),
    ("<Meta-]>", "tab-next"),
    ("<Meta-t>r", "tab-rename"),
    ("<Meta-t>H", "tab-move -"),
    ("<Meta-t>L", "tab-move +"),
    ("<Meta-t>1", "tab-focus 1"),
    ("<Meta-t>2", "tab-focus 2"),
    ("<Meta-t>3", "tab-focus 3"),
    ("<Meta-t>4", "tab-focus 4"),
    ("<Meta-t>5", "tab-focus 5"),
    ("<Meta-t>6", "tab-focus 6"),
    ("<Meta-t>7", "tab-focus 7"),
    ("<Meta-t>8", "tab-focus 8"),
    ("<Meta-t>9", "tab-focus -1"),
    ("<Meta-1>", "tab-focus 1"),
    ("<Meta-2>", "tab-focus 2"),
    ("<Meta-3>", "tab-focus 3"),
    ("<Meta-4>", "tab-focus 4"),
    ("<Meta-5>", "tab-focus 5"),
    ("<Meta-6>", "tab-focus 6"),
    ("<Meta-7>", "tab-focus 7"),
    ("<Meta-8>", "tab-focus 8"),
    ("<Meta-9>", "tab-focus -1"),
    // Standalone: help, the command line ("palette"), the macOS preferences shortcut.
    ("<Meta-?>", "keys"),
    ("<Meta-/>", "keys"),
    ("<Meta-:>", "cmd-set-text :"),
    ("<Meta-,>", "config-edit"),
    // Chrome's find keys: ⌘f opens the `/` search line, ⌘g and ⌘⇧g step through matches.
    ("<Meta-f>", "cmd-set-text /"),
    ("<Meta-g>", "search-next"),
    ("<Meta-Shift-g>", "search-prev"),
];

/// Chords a focused text field needs on macOS, so insert and passthrough mode leave them to
/// the page: cut, copy, paste, undo, select all, caret moves and selections by line and
/// document, and `⌘⏎`, which work sites (GitHub, Jira, Slack) use to submit a form.
pub const TEXT_FIELD_CHORDS: &[&str] = &[
    "<Meta-x>",
    "<Meta-c>",
    "<Meta-v>",
    "<Meta-z>",
    "<Meta-a>",
    "<Meta-Left>",
    "<Meta-Right>",
    "<Meta-Up>",
    "<Meta-Down>",
    "<Meta-Shift-Left>",
    "<Meta-Shift-Right>",
    "<Meta-Shift-Up>",
    "<Meta-Shift-Down>",
    "<Meta-Return>",
];

/// A `PANE_CHORDS` key with Alt in place of Meta (macOS's second form, Option).
fn alt(keys: &str) -> String {
    keys.replace("<Meta-", "<Alt-")
}

/// A `PANE_CHORDS` key in its Linux form (3.6.0): Ctrl+Alt in place of ⌘. Until 3.5.0 it
/// was Alt, which tiling window managers take for themselves (dwm's `MODKEY`: Alt+h/j/k/l,
/// Alt+d, Alt+p, Alt+Return, Alt+1..9 never reached Ermine). Super stays Meta and is bound
/// in normal mode as on macOS, but it is the global hotkeys' modifier (Pluck's Super+v,
/// Super+Space), so it is not the one insert mode relies on.
pub fn linux(keys: &str) -> String {
    keys.replace("<Meta-", "<Ctrl-Alt-")
}

/// [`PANE_CHORDS`] whose Linux form a window manager keeps: dwm's default config binds
/// `MODKEY|ControlMask` + 1..9 (toggleview), so with Alt as `MODKEY` Ctrl+Alt+1..9 never
/// reach a window. Linux leaves them unbound; `⌘t` then a digit (Ctrl+Alt+t, 1) and
/// Super+1..9 in normal mode go to a tab.
pub const LINUX_WM_CHORDS: &[&str] = &[
    "<Meta-1>", "<Meta-2>", "<Meta-3>", "<Meta-4>", "<Meta-5>", "<Meta-6>", "<Meta-7>", "<Meta-8>",
    "<Meta-9>",
];

/// [`DEFAULT_BINDINGS`] that Linux gives up to a Linux pane chord: qutebrowser's
/// `<Ctrl-Alt-p>` (print) is the `⌘p` group's Linux form. `:print` still prints.
pub const LINUX_YIELDED: &[(&str, &str)] = &[("normal", "<Ctrl-Alt-p>")];

/// Every default binding as `(mode, keys, command)`: [`DEFAULT_BINDINGS`] (on Linux without
/// [`LINUX_YIELDED`]), then [`PANE_CHORDS`] in normal mode with Meta and with Alt (macOS,
/// `mac`) or Ctrl+Alt (elsewhere), and in insert and passthrough mode with Meta (macOS) or
/// Ctrl+Alt, without [`TEXT_FIELD_CHORDS`]; Linux's Ctrl+Alt forms leave out
/// [`LINUX_WM_CHORDS`]. Without the insert-mode chords the pane keys would be dead whenever
/// a field has focus, which on work sites is most of the time.
pub fn default_bindings(mac: bool) -> Vec<(&'static str, String, &'static str)> {
    let mut out: Vec<(&'static str, String, &'static str)> = DEFAULT_BINDINGS
        .iter()
        .flat_map(|(mode, bindings)| bindings.iter().map(|(k, c)| (*mode, k.to_string(), *c)))
        .filter(|(mode, keys, _)| mac || !LINUX_YIELDED.contains(&(mode, keys.as_str())))
        .collect();
    let second = |keys: &str| -> Option<String> {
        if mac {
            Some(alt(keys))
        } else if LINUX_WM_CHORDS.contains(&keys) {
            None
        } else {
            Some(linux(keys))
        }
    };
    for (keys, command) in PANE_CHORDS {
        out.push(("normal", keys.to_string(), command));
        if let Some(k) = second(keys) {
            out.push(("normal", k, command));
        }
    }
    for mode in ["insert", "passthrough"] {
        for (keys, command) in PANE_CHORDS {
            if TEXT_FIELD_CHORDS.contains(keys) {
                continue;
            }
            let keys = if mac {
                Some(keys.to_string())
            } else {
                second(keys)
            };
            if let Some(keys) = keys {
                out.push((mode, keys, command));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeySequence;

    fn find<'a>(all: &'a [(&str, String, &str)], mode: &str, keys: &str) -> Option<&'a str> {
        let seq = KeySequence::parse(keys).unwrap();
        all.iter()
            .find(|(m, k, _)| *m == mode && KeySequence::parse(k).unwrap() == seq)
            .map(|(_, _, c)| *c)
    }

    /// The platform's second form of a `PANE_CHORDS` key: Alt on macOS, Ctrl+Alt on Linux.
    fn second(mac: bool, keys: &str) -> String {
        if mac { alt(keys) } else { linux(keys) }
    }

    /// Every key sequence maps to the command it mapped to when the key help moved to
    /// topics (3.16): the table as `(mode, keys, command)` per platform, against
    /// `testdata/default-bindings-{mac,linux}.tsv`. A deliberate change re-blesses it
    /// with `ERMINE_BLESS_DOCS=1`.
    #[test]
    fn the_table_matches_its_snapshot() {
        for (mac, name) in [(true, "mac"), (false, "linux")] {
            let text: String = default_bindings(mac)
                .iter()
                .map(|(m, k, c)| format!("{m}\t{k}\t{c}\n"))
                .collect();
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("src/testdata/default-bindings-{name}.tsv"));
            if std::env::var_os("ERMINE_BLESS_DOCS").is_some() {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &text).unwrap();
            }
            let want = std::fs::read_to_string(&path).unwrap();
            for (i, (a, b)) in text.lines().zip(want.lines()).enumerate() {
                assert_eq!(a, b, "{name} line {}", i + 1);
            }
            assert_eq!(text.lines().count(), want.lines().count(), "{name}");
        }
    }

    #[test]
    fn plyterm_keys_in_normal_mode_on_both_modifiers() {
        for mac in [true, false] {
            let all = default_bindings(mac);
            for (keys, command) in [
                ("<Meta-d>", "pane-new"),
                ("<Meta-p>n", "pane-new"),
                ("<Meta-Shift-p>", "pane-new"),
                ("<Meta-w>", "pane-close"),
                ("<Meta-l>", "pane-focus right"),
                ("<Meta-z>", "pane-zoom"),
                ("<Meta-p>b", "pane-break"),
                ("<Meta-p>m", "pane-move"),
                ("<Meta-x>", "tab-close"),
                ("<Meta-t>n", "open -t"),
                ("<Meta-t>9", "tab-focus -1"),
            ] {
                assert_eq!(find(&all, "normal", keys), Some(command), "{keys}");
                let k = second(mac, keys);
                assert_eq!(find(&all, "normal", &k), Some(command), "{k}");
            }
            assert_eq!(find(&all, "normal", "<Meta-9>"), Some("tab-focus -1"));
            // dwm has no per-row size: the vertical resize chords stay unbound.
            assert_eq!(find(&all, "normal", "<Meta-Up>"), None);
            assert_eq!(find(&all, "normal", "<Meta-Down>"), None);
        }
    }

    /// 3.6.0: Linux's pane chords are Ctrl+Alt, not Alt (dwm's `MODKEY`), in every mode;
    /// Ctrl+Alt+1..9 are left to the window manager, and `<Ctrl-Alt-p>` is the panes group,
    /// not qutebrowser's print. macOS keeps ⌘ and Alt.
    #[test]
    fn linux_pane_chords_are_ctrl_alt() {
        let all = default_bindings(false);
        // qutebrowser's own Alt keys (`<Alt-1>`..`<Alt-9>`, tab-focus) stay as they are.
        let qutebrowser = |mode: &str, keys: &str| {
            DEFAULT_BINDINGS
                .iter()
                .any(|(m, b)| *m == mode && b.iter().any(|(k, _)| *k == keys))
        };
        for (keys, _) in PANE_CHORDS {
            for mode in ["normal", "insert", "passthrough"] {
                let a = alt(keys);
                if !qutebrowser(mode, &a) {
                    assert_eq!(find(&all, mode, &a), None, "{mode} {a}");
                }
            }
        }
        for mode in ["normal", "insert", "passthrough"] {
            assert_eq!(find(&all, mode, "<Ctrl-Alt-d>"), Some("pane-new"), "{mode}");
            assert_eq!(find(&all, mode, "<Ctrl-Alt-h>"), Some("pane-focus left"));
            assert_eq!(find(&all, mode, "<Ctrl-Alt-p>b"), Some("pane-break"));
            assert_eq!(find(&all, mode, "<Ctrl-Alt-t>3"), Some("tab-focus 3"));
            assert_eq!(find(&all, mode, "<Ctrl-Alt-Shift-p>"), Some("pane-new"));
            for keys in LINUX_WM_CHORDS {
                assert_eq!(find(&all, mode, &linux(keys)), None, "{mode} {keys}");
            }
        }
        assert_eq!(find(&all, "normal", "<Ctrl-Alt-p>"), None);
        // The same keys on macOS: print, Alt chords, ⌘ in a text field.
        let mac = default_bindings(true);
        assert_eq!(find(&mac, "normal", "<Ctrl-Alt-p>"), Some("print"));
        assert_eq!(find(&mac, "normal", "<Alt-d>"), Some("pane-new"));
        assert_eq!(find(&mac, "normal", "<Alt-1>"), Some("tab-focus 1"));
        assert_eq!(find(&mac, "insert", "<Meta-d>"), Some("pane-new"));
        assert_eq!(find(&mac, "insert", "<Ctrl-Alt-d>"), None);
        // No Linux pane chord (every Ctrl+Alt binding on Linux) shadows, or waits for,
        // another binding of its mode.
        let bad: Vec<String> = collisions(&all)
            .into_iter()
            .filter(|c| c.contains("Ctrl-Alt"))
            .collect();
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// `(mode, keys, command)` pairs whose key sequences collide in one mode: equal, or one
    /// a prefix of the other (the shorter would shadow the longer, or wait for it).
    fn collisions(all: &[(&str, String, &str)]) -> Vec<String> {
        let mut out = Vec::new();
        for (i, (m1, k1, c1)) in all.iter().enumerate() {
            let s1 = KeySequence::parse(k1).unwrap();
            for (m2, k2, c2) in &all[i + 1..] {
                if m1 != m2 {
                    continue;
                }
                let s2 = KeySequence::parse(k2).unwrap();
                let n = s1.len().min(s2.len());
                if s1.slice(0..n) == s2.slice(0..n) {
                    out.push(format!("{m1}: {k1} ({c1}) and {k2} ({c2})"));
                }
            }
        }
        out
    }

    #[test]
    fn tab_merge_chord() {
        for (mac, m) in [(true, "<Meta-"), (false, "<Ctrl-Alt-")] {
            let all = default_bindings(mac);
            assert_eq!(find(&all, "normal", "<Meta-p>M"), Some("tab-merge"));
            let k = second(mac, "<Meta-p>M");
            assert_eq!(find(&all, "normal", &k), Some("tab-merge"), "{k}");
            let k = format!("{m}p>M");
            for mode in ["insert", "passthrough"] {
                assert_eq!(find(&all, mode, &k), Some("tab-merge"), "{mode} {k}");
            }
            // Shift makes it another key than `<Meta-p>m` (pane-move).
            assert_eq!(find(&all, "normal", "<Meta-p>m"), Some("pane-move"));
            let bad: Vec<String> = collisions(&all)
                .into_iter()
                .filter(|c| c.contains("tab-merge"))
                .collect();
            assert!(bad.is_empty(), "{bad:#?}");
        }
    }

    /// A key that does nothing reads as broken: every default binding names a command the
    /// shell runs. None is in the shell's `NOT_IMPLEMENTED` (crates/ermine-app/src/shell.rs,
    /// as `docs.rs` reads it) and each has an arm in its `execute` (the `rl-*` edits share
    /// one).
    #[test]
    fn default_bindings_run_implemented_commands() {
        let path =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ermine-app/src/shell.rs");
        let src = std::fs::read_to_string(&path).expect("read shell.rs");
        let section = |from: &str, to: &str| -> String {
            let start = src
                .find(from)
                .unwrap_or_else(|| panic!("{from} in shell.rs"));
            let len = src[start..]
                .find(to)
                .unwrap_or_else(|| panic!("{to} in shell.rs"));
            src[start..start + len].to_string()
        };
        let not_implemented = section("const NOT_IMPLEMENTED: &[&str] = &[", "];");
        let execute = section(
            "fn execute(&mut self, inv: Invocation)",
            "other => self.error(format!(\"{other}: not implemented yet\"))",
        );
        let registry = crate::commands::builtin_commands();
        let mut bad = Vec::new();
        for mac in [true, false] {
            for (mode, keys, line) in default_bindings(mac) {
                for part in line.split(";;") {
                    let name = part.split_whitespace().next().unwrap_or("");
                    let quoted = format!("\"{name}\"");
                    if registry.get(name).is_none() {
                        bad.push(format!("{mode} {keys}: {name} is no command"));
                    } else if not_implemented.contains(&quoted) {
                        bad.push(format!("{mode} {keys}: {name} is not implemented"));
                    } else if !name.starts_with("rl-") && !execute.contains(&quoted) {
                        bad.push(format!("{mode} {keys}: execute has no arm for {name}"));
                    }
                }
            }
        }
        bad.dedup();
        assert!(bad.is_empty(), "{bad:#?}");
        // Arguments that used to answer "not implemented yet".
        for gone in ["the tab stack is not implemented", "needs page link scan"] {
            assert!(!src.contains(gone), "shell.rs still says {gone:?}");
        }
    }

    #[test]
    fn x_toggles_tab_bar_and_pane_borders() {
        for mac in [true, false] {
            let all = default_bindings(mac);
            assert_eq!(
                find(&all, "normal", "xt"),
                Some("config-cycle tabs.show always never")
            );
            assert_eq!(
                find(&all, "normal", "xb"),
                Some("config-cycle panes.borders")
            );
            assert_eq!(find(&all, "normal", "xx"), Some("window-top-toggle"));
            assert_eq!(find(&all, "normal", "xd"), Some("download-bar-toggle"));
            assert_eq!(
                find(&all, "normal", "gn"),
                Some("cmd-set-text :tab-select name:")
            );
            assert_eq!(find(&all, "normal", "x"), None);
            // No other normal-mode binding is a prefix of them or starts with them, so
            // neither waits for a longer binding nor shadows one; no other mode binds them.
            for keys in ["xt", "xb", "xx", "xd", "gn"] {
                let seq = KeySequence::parse(keys).unwrap();
                for (mode, k, cmd) in &all {
                    let other = KeySequence::parse(k).unwrap();
                    if other == seq {
                        assert_eq!(*mode, "normal", "{keys} bound in {mode}: {cmd}");
                        continue;
                    }
                    let n = other.len().min(seq.len());
                    let collides = other.slice(0..n) == seq.slice(0..n);
                    assert!(
                        *mode != "normal" || !collides,
                        "{keys} collides with {mode} {k} ({cmd})"
                    );
                }
            }
        }
    }

    /// Escape in normal mode keeps every effect qutebrowser's line has (the key chain
    /// cleared, the search's highlights gone, a page's fullscreen left), in that order, and
    /// then hides the downloads bar; only hides, so a second Escape does not bring it back.
    #[test]
    fn escape_keeps_its_effects_and_hides_the_downloads_bar() {
        let registry = crate::commands::builtin_commands();
        for mac in [true, false] {
            let all = default_bindings(mac);
            let line = find(&all, "normal", "<Escape>").expect("normal <Escape>");
            let parts: Vec<&str> = line.split(";;").map(str::trim).collect();
            assert_eq!(
                parts,
                [
                    "clear-keychain",
                    "search",
                    "fullscreen --leave",
                    "download-bar-toggle --hide"
                ],
                "mac={mac}"
            );
            // Every part is a command that runs in normal mode.
            for part in &parts {
                let name = part.split_whitespace().next().unwrap();
                let spec = registry.get(name).unwrap_or_else(|| panic!("{name}"));
                assert!(
                    spec.modes
                        .as_ref()
                        .is_none_or(|m| m.contains(&crate::modeman::KeyMode::Normal)),
                    "{name} runs in normal mode"
                );
            }
        }
    }

    #[test]
    fn chrome_find_chords() {
        for (mac, m) in [(true, "<Meta-"), (false, "<Ctrl-Alt-")] {
            let all = default_bindings(mac);
            for (keys, command) in [
                ("<Meta-f>", "cmd-set-text /"),
                ("<Meta-g>", "search-next"),
                ("<Meta-Shift-g>", "search-prev"),
            ] {
                assert_eq!(find(&all, "normal", keys), Some(command), "{keys}");
                let k2 = second(mac, keys);
                assert_eq!(find(&all, "normal", &k2), Some(command), "{k2}");
                let k = keys.replace("<Meta-", m);
                for mode in ["insert", "passthrough"] {
                    assert_eq!(find(&all, mode, &k), Some(command), "{mode} {k}");
                }
                // Neither form is a prefix of, or prefixed by, another binding in the
                // modes it is bound in.
                for form in [keys.to_string(), k2] {
                    let seq = KeySequence::parse(&form).unwrap();
                    for (mode, other, cmd) in &all {
                        if !["normal", "insert", "passthrough"].contains(mode) {
                            continue;
                        }
                        let other = KeySequence::parse(other).unwrap();
                        let n = other.len().min(seq.len());
                        if other.slice(0..n) == seq.slice(0..n) {
                            assert_eq!(*cmd, command, "{form} collides in {mode}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn caret_arrows_do_what_hjkl_do() {
        for mac in [true, false] {
            let all = default_bindings(mac);
            for (arrow, letter) in [
                ("<Left>", "h"),
                ("<Down>", "j"),
                ("<Up>", "k"),
                ("<Right>", "l"),
            ] {
                let command = find(&all, "caret", letter).expect(letter);
                assert_eq!(find(&all, "caret", arrow), Some(command), "{arrow}");
                // Shift starts a selection, then moves the same way.
                let shifted = arrow.replace('<', "<Shift-");
                assert_eq!(
                    find(&all, "caret", &shifted),
                    Some(format!("selection-toggle --on ;; {command}").as_str()),
                    "{shifted}"
                );
            }
            // qutebrowser's caret keys are as they were.
            for (keys, command) in [
                ("h", "move-to-prev-char"),
                ("j", "move-to-next-line"),
                ("k", "move-to-prev-line"),
                ("l", "move-to-next-char"),
                ("v", "selection-toggle"),
                ("y", "yank selection"),
                ("<Escape>", "mode-leave"),
            ] {
                assert_eq!(find(&all, "caret", keys), Some(command), "{keys}");
            }
        }
    }

    /// Lynx's link keys in normal mode only, on both platforms; the plain arrows stay
    /// unbound (the page scrolls with them), Ctrl+Shift+arrows unbound, ⌘⇧arrows the pane
    /// chord, caret mode's Shift+arrows its selection, insert mode's the field's.
    #[test]
    fn lynx_link_keys() {
        for mac in [true, false] {
            let all = default_bindings(mac);
            for (keys, command, arrow) in [
                ("<Shift-Down>", "link-select next", "Down"),
                ("<Shift-Up>", "link-select prev", "Up"),
                ("<Shift-Right>", "link-follow", "Right"),
                ("<Shift-Left>", "back", "Left"),
            ] {
                assert_eq!(find(&all, "normal", keys), Some(command), "{keys}");
                assert_eq!(find(&all, "normal", &format!("<{arrow}>")), None);
                assert_eq!(find(&all, "normal", &format!("<Ctrl-Shift-{arrow}>")), None);
                let pane = find(&all, "normal", &format!("<Meta-Shift-{arrow}>"));
                assert!(
                    pane.is_some_and(|c| c.starts_with("pane-focus ")),
                    "{pane:?}"
                );
                let caret = find(&all, "caret", keys).unwrap_or_default();
                assert!(caret.starts_with("selection-toggle --on"), "{caret}");
                for mode in ["insert", "passthrough", "hint"] {
                    assert_eq!(find(&all, mode, keys), None, "{mode} {keys}");
                }
            }
            let bad: Vec<String> = collisions(&all)
                .into_iter()
                .filter(|c| c.contains("<Shift-"))
                .collect();
            assert!(bad.is_empty(), "{bad:#?}");
        }
    }

    #[test]
    fn caret_jump_keys() {
        for mac in [true, false] {
            let all = default_bindings(mac);
            assert_eq!(find(&all, "normal", ";c"), Some("hint text caret"));
            assert_eq!(find(&all, "caret", "f"), Some("hint text caret"));
            assert_eq!(find(&all, "caret", "/"), Some("cmd-set-text /"));
            assert_eq!(find(&all, "caret", "?"), Some("cmd-set-text ?"));
            let bad: Vec<String> = collisions(&all)
                .into_iter()
                .filter(|c| c.starts_with("caret:") || c.contains(";c "))
                .collect();
            assert!(bad.is_empty(), "{bad:#?}");
        }
    }

    #[test]
    fn shifted_letter_chords() {
        // ⌘⇧p is Meta+Shift+p; a bare uppercase letter is the same key without Shift
        // (Qt key codes do not distinguish case), so `<Meta-P>` would mean ⌘p.
        let shifted = KeySequence::parse("<Meta-Shift-p>").unwrap();
        assert_eq!(shifted, KeySequence::parse("<Meta-Shift-P>").unwrap());
        assert_ne!(shifted, KeySequence::parse("<Meta-p>").unwrap());
        assert_eq!(
            KeySequence::parse("<Meta-P>").unwrap(),
            KeySequence::parse("<Meta-p>").unwrap()
        );
    }

    #[test]
    fn insert_mode_keeps_text_field_chords() {
        for (mac, m) in [(true, "<Meta-"), (false, "<Ctrl-Alt-")] {
            let all = default_bindings(mac);
            for mode in ["insert", "passthrough"] {
                let k = |s: &str| s.replace("<Meta-", m);
                assert_eq!(find(&all, mode, &k("<Meta-l>")), Some("pane-focus right"));
                assert_eq!(find(&all, mode, &k("<Meta-p>b")), Some("pane-break"));
                for keys in TEXT_FIELD_CHORDS {
                    assert_eq!(find(&all, mode, &k(keys)), None, "{mode} {keys}");
                }
                // Only the platform's modifier: Option types characters on macOS; on
                // Linux Super is the global hotkeys' and Alt the window manager's.
                let others: &[&str] = if mac {
                    &["<Alt-l>", "<Ctrl-Alt-l>"]
                } else {
                    &["<Meta-l>", "<Alt-l>"]
                };
                for other in others {
                    assert_eq!(find(&all, mode, other), None, "{mode} {other}");
                }
            }
        }
    }
}
