//! qutebrowser's command table (generated from `doc/help/commands.asciidoc` and the
//! `@cmdutils.register` options in the source). Specs only: the shell dispatches by name.

use crate::command::{ArgSpec, CommandRegistry, CommandSpec};
use crate::modeman::KeyMode;

/// Every qutebrowser command, with its arguments, flags and parsing rules.
///
/// Ermine's own commands and arguments sit between a `// Ermine-only: <why>` comment and
/// the next `// Ermine-only end.`; everything outside those regions is qutebrowser's.
/// `tools/check-interfaces.py` reads the markers to require that `docs/INTERFACES.md`
/// names every Ermine-only command and flag.
pub fn builtin_commands() -> CommandRegistry {
    let mut r = CommandRegistry::new();
    // `later` lives in qutebrowser's misc commands, outside the generated table.
    r.register(
        CommandSpec::new("later", "Execute a command after some time.")
            .arg(ArgSpec::positional("duration", "Duration in milliseconds."))
            .arg(ArgSpec::positional(
                "command",
                "The command to run, with optional args.",
            ))
            .maxsplit(1),
    );
    r.register(CommandSpec::new(
        "adblock-update",
        "Update block lists for both the host- and the Brave ad blocker.",
    ));
    // Ermine-only: panes inside tabs (plyterm's model, dwm layout). A tab has one or more
    // panes; commands that act on "the page" act on the focused pane of the current tab.
    r.register(
        CommandSpec::new(
            "pane-new",
            "Open a pane in the current tab (at `url.default_page` without URL) and focus it; `panes.new_position` says where.",
        )
        .arg(ArgSpec::optional("url", "The URL to open."))
        .maxsplit(0),
    );
    r.register(
        CommandSpec::new(
            "pane-close",
            "Close the focused pane; closing the last pane closes the tab.",
        )
        .arg(ArgSpec::flag(
            "force",
            'f',
            "Close the tab even if it is pinned (when this is its last pane).",
        )),
    );
    r.register(
        CommandSpec::new(
            "pane-focus",
            "Focus another pane of the current tab: left, right, up, down, next (default), prev or master.",
        )
        .arg(
            ArgSpec::optional("which", "left, right, up, down, next, prev or master.")
                .choices(&["left", "right", "up", "down", "next", "prev", "master"]),
        )
        .count(),
    );
    r.register(CommandSpec::new(
        "pane-zoom",
        "Show the focused pane alone (monocle) or all panes again (tile).",
    ));
    r.register(CommandSpec::new(
        "pane-fullscreen",
        "Show the focused pane alone on the whole screen, without the bars; again to go back.",
    ));
    r.register(CommandSpec::new(
        "pane-reset",
        "Put the current tab's layout back to the default (panes.layout, panes.ratio, panes.masters).",
    ));
    r.register(
        CommandSpec::new("pane-layout", "Set how the current tab shows its panes.").arg(
            ArgSpec::positional("layout", "tile, monocle or toggle.")
                .choices(&["tile", "monocle", "toggle"]),
        ),
    );
    r.register(CommandSpec::new(
        "pane-promote",
        "Swap the focused pane with the master (dwm's zoom); the master swaps with the next pane.",
    ));
    r.register(
        CommandSpec::new(
            "pane-ratio",
            "Set the master column's share of the current tab's width: a number, + or -.",
        )
        .arg(ArgSpec::optional(
            "ratio",
            "0.1 to 0.9, + or - (steps of 0.05; a count multiplies the step).",
        ))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "pane-masters",
            "Set how many panes share the master column of the current tab (dwm's nmaster): a number, + or -.",
        )
        .arg(ArgSpec::optional(
            "count",
            "A number, + or - (with a count prefix: the step).",
        ))
        .count(),
    );
    r.register(CommandSpec::new(
        "pane-break",
        "Move the focused pane into a new tab right after the current one.",
    ));
    r.register(
        CommandSpec::new(
            "pane-move",
            "Move the focused pane to the bottom of another tab's stack; asks which tab without an index.",
        )
        .arg(ArgSpec::optional(
            "index",
            "The 1-based tab index, or `new` for a new tab (the same as pane-break).",
        ))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "tab-merge",
            "Bring every pane of another tab into the current tab, which closes the other tab.",
        )
        .arg(ArgSpec::optional(
            "index",
            "The 1-based index of the tab to merge in (count takes precedence).",
        ))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "pane-rename",
            "Name the focused pane; asks without a name, an empty name clears it.",
        )
        .arg(ArgSpec::optional("name", "The new name."))
        .maxsplit(0),
    );
    r.register(
        CommandSpec::new(
            "tab-rename",
            "Name the current tab (shown in the tab bar instead of the title); asks without a name, an empty name clears it.",
        )
        .arg(ArgSpec::optional("name", "The new name."))
        .maxsplit(0),
    );
    // Ermine-only end.
    // Ermine-only: the window's top without the title bar and the tab bar (`xx`), for
    // tiling window managers and small screens; `window.hide_decoration` is the setting.
    r.register(CommandSpec::new(
        "window-top-toggle",
        "Hide the title bar and the tab bar of every window together, or show them again as they were; for this run only (window.hide_decoration and tabs.show are the settings).",
    ));
    // Ermine-only end.
    // Ermine-only: the searchable bindings list (`<Space>?`, `F1`).
    r.register(
        CommandSpec::new(
            "keys",
            "Show every key binding in a searchable list; type to filter, Enter runs the selected binding's command.",
        )
        .arg(ArgSpec::optional("key", "A key sequence to run the binding of."))
        .maxsplit(0),
    );
    // Ermine-only end.
    // Ermine-only: keyboard access to the text field of an open menu or dropdown (`gI`).
    r.register(CommandSpec::new(
        "focus-input",
        "Focus the first text field of the topmost open dialog, popover, menu or dropdown (else of the page) and enter insert mode.",
    ));
    // Ermine-only end.
    // Ermine-only: keyboard access to frames (`]f`, `[f`, `gF`); Tab is often bound to
    // tab switching, and qutebrowser has no frame command.
    r.register(
        CommandSpec::new(
            "frame-focus",
            "Move the keyboard focus into the next or previous frame on screen (frames of other sites and nested frames included, in document order; past the last back to the page) or back to the page's own document; scrolling, gi, gI, insert-text and yank selection then act in that frame.",
        )
        .arg(
            ArgSpec::optional(
                "which",
                "next (the default), prev, or main: the page's own document.",
            )
            .choices(&["next", "prev", "main"]),
        )
        .count(),
    );
    // Ermine-only end.
    // Ermine-only: lynx's link keys (`<Shift-Down>`, `<Shift-Up>`, `<Shift-Right>`): a
    // highlight to move through the page's links and controls and to follow, beside `f`.
    r.register(
        CommandSpec::new(
            "link-select",
            "Highlight the next or previous link or control of the page (the elements `f` labels, without images and frames, in document order; hidden and disabled ones skipped) and scroll it into view. Without a highlight on screen it starts at the first one in or below the viewport (next) or the last one in or above it (prev); at the last or first one it stays. Escape removes the highlight.",
        )
        .arg(
            ArgSpec::optional("which", "next (the default) or prev.")
                .choices(&["next", "prev"]),
        )
        .count(),
    );
    r.register(CommandSpec::new(
        "link-follow",
        "Follow the highlighted link (`link-select`): click it as `f` does, or focus it and enter insert mode if it is a text field. Nothing without a highlight.",
    ));
    // Ermine-only end.
    // Ermine-only: tab discarding (`tabs.discard.after`).
    r.register(
        CommandSpec::new(
            "tab-discard",
            "Discard a background tab now: its pages close and give their memory back, and selecting the tab loads them again. Without an index, the least recently used tab the discard rules allow.",
        )
        .arg(ArgSpec::optional(
            "index",
            "The 1-based tab index (count takes precedence); discarded even if the rules would keep it, unless it is the current tab.",
        ))
        .arg(ArgSpec::flag(
            "all",
            'a',
            "Every background tab the discard rules allow.",
        ))
        .count(),
    );
    // Ermine-only end.
    // Ermine-only: data retention (`content.retention.*`).
    r.register(
        CommandSpec::new(
            "retention-forget",
            "Forget a site's cookies, site storage and history now, as Ermine does `content.retention.forget_after` minutes after its last page closed. Without a domain, every site that is neither kept (`content.retention.keep`) nor open.",
        )
        .arg(ArgSpec::optional(
            "domain",
            "The site to forget (a host stands for its registrable domain: `mail.example.com` forgets `example.com`); hosts on the keep list are spared. Forgotten even while a page of it is open.",
        )),
    );
    // Ermine-only end.
    // Ermine-only: saved logins in the OS secret store (`passwords.save`, `ermine://passwords`).
    r.register(
        CommandSpec::new(
            "password-fill",
            "Fill the login form of the focused frame (else the page's first) with a saved login of that frame's exact origin; with several, asks which. Never runs by itself: a page gets a password only when you ask.",
        )
        .arg(ArgSpec::flag(
            "username-only",
            'u',
            "Fill the username only.",
        )),
    );
    r.register(CommandSpec::new(
        "password-save",
        "Save the login in the focused frame's form (else the page's first) now, asking first as after a sign-in; also where `passwords.save` is false or the site is on the never list.",
    ));
    r.register(
        CommandSpec::new(
            "password-delete",
            "Delete a saved login from the secret store. Without arguments, asks which login of the current page's origin.",
        )
        .arg(ArgSpec::optional(
            "origin",
            "The login's origin (`https://example.com`, `http://localhost:8080`).",
        ))
        .arg(ArgSpec::optional(
            "username",
            "The login's username; may be left out when the origin has one login.",
        )),
    );
    r.register(
        CommandSpec::new(
            "password-never",
            "Never offer to save a login on a site (the current page's origin, or ORIGIN), as `N` at the save prompt does; with --remove, offer again.",
        )
        .arg(ArgSpec::optional("origin", "The site's origin."))
        .arg(ArgSpec::flag(
            "remove",
            'r',
            "Take the site off the never list.",
        )),
    );
    // Ermine-only end.
    r.register(
        CommandSpec::new("back", "Go back in the history of the current tab.")
            .arg(ArgSpec::flag("tab", 't', "Go back in a new tab."))
            .arg(ArgSpec::flag("bg", 'b', "Go back in a background tab."))
            .arg(ArgSpec::flag("window", 'w', "Go back in a new window."))
            .arg(ArgSpec::flag(
                "quiet",
                'q',
                "Don't show an error if already at the beginning of history.",
            ))
            .arg(ArgSpec::optional(
                "index",
                "Which page to go back to, count takes precedence.",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new("bind", "Bind a key to a command.")
            .arg(ArgSpec::option("mode", Some('m'), "The mode to bind the key in (default: `normal`). See `:help bindings.commands` for the available modes."))
            .arg(ArgSpec::flag("default", 'd', "If given, restore a default binding."))
            .arg(ArgSpec::optional("key", "The keychain to bind. Examples of valid keychains are `gC`, `<Ctrl-X>` or `<Ctrl-C>a`."))
            .arg(ArgSpec::optional("command", "The command to execute, with optional args."))
            .maxsplit(1)
            .no_cmd_split()
            .no_replace_variables(),
    );
    r.register(
        CommandSpec::new(
            "bookmark-add",
            "Save the current page as a bookmark, or a specific url; into a folder with --folder, or asked for with --ask-folder (`gM`, which moves a page already bookmarked).",
        )
        .arg(ArgSpec::flag(
            "toggle",
            't',
            "remove the bookmark instead of raising an error if it already exists.",
        ))
        // Ermine-only: bookmark folders.
        .arg(ArgSpec::option(
            "folder",
            Some('f'),
            "The folder to put the bookmark in (a path like `Work/Jira`), created if it does not exist. Without it, the top level.",
        ))
        .arg(ArgSpec::flag(
            "ask-folder",
            'F',
            "Ask for the folder, with the existing folders as completion.",
        ))
        // Ermine-only end.
        .arg(ArgSpec::optional(
            "url",
            "url to save as a bookmark. If not given, use url of current page.",
        ))
        .arg(ArgSpec::optional("title", "title of the new bookmark.")),
    );
    // Ermine-only: bookmark folders and imports.
    r.register(
        CommandSpec::new("bookmark-move", "Move a bookmark into another folder; asks for the folder when none is given.")
            .arg(ArgSpec::positional("url", "The url of the bookmark."))
            .arg(ArgSpec::optional(
                "folder",
                "The folder to move it to (`/` for the top level), created if it does not exist. Without it, a prompt asks, listing the folders.",
            ))
            .maxsplit(1),
    );
    r.register(
        CommandSpec::new(
            "bookmark-folder-new",
            "Create an empty bookmark folder (a path like `Work/Jira`) to file bookmarks into.",
        )
        .arg(ArgSpec::positional("folder", "The folder to create."))
        .maxsplit(0),
    );
    r.register(
        CommandSpec::new(
            "bookmark-folder-rename",
            "Rename or move a bookmark folder, with its subfolders.",
        )
        .arg(ArgSpec::positional(
            "old",
            "The folder, a path like `Work/Jira`.",
        ))
        .arg(ArgSpec::positional("new", "Its new path.")), // No maxsplit: folder names with spaces are quoted, as completion inserts them.
    );
    r.register(
        CommandSpec::new(
            "bookmark-folder-del",
            "Delete a bookmark folder; its bookmarks and subfolders move to its parent. Asks first when it is not empty.",
        )
        .arg(ArgSpec::flag(
            "force",
            'f',
            "Don't ask, even when the folder is not empty.",
        ))
        .arg(ArgSpec::positional("folder", "The folder to delete."))
        .maxsplit(0),
    );
    r.register(
        CommandSpec::new(
            "bookmark-import",
            "Import bookmarks with their folders; URLs already bookmarked are skipped.",
        )
        .arg(
            ArgSpec::positional(
                "format",
                "`chrome` (its Bookmarks JSON), `firefox-html` (the bookmark HTML every browser exports) or `qutebrowser` (its bookmarks/urls).",
            )
            .choices(&["chrome", "firefox-html", "qutebrowser"]),
        )
        .arg(ArgSpec::optional(
            "path",
            "The file. Without it, the default profile's file for `chrome` and `qutebrowser`.",
        ))
        .maxsplit(1),
    );
    // Ermine-only end.
    // Ermine-only: the bookmark picker (`<Space>b`) and the bookmarks' own keys.
    r.register(
        CommandSpec::new(
            "bookmark-jump",
            "Pick a bookmark by its key: a panel lists the folders and bookmarks of the top level, each with a label (its own key from `:bookmark-key`, else one made from `hints.chars`). Typing a label opens that bookmark at once (with Shift in a new tab) or shows that folder; Backspace goes up a level. Other characters, or `/` first, filter every bookmark below by title and URL, and a match's number picks it. Escape closes.",
        )
        .arg(ArgSpec::flag("tab", 't', "Open the bookmark in a new tab."))
        .arg(ArgSpec::flag(
            "bg",
            'b',
            "Open the bookmark in a new background tab.",
        ))
        .arg(ArgSpec::flag(
            "window",
            'w',
            "Open the bookmark in a new window.",
        )),
    );
    r.register(
        CommandSpec::new(
            "bookmark-key",
            "Set the key `:bookmark-jump` opens a bookmark with: unique in its folder (no key there may start with another), lowercase, without spaces or `/`, up to 8 characters. Without a key, asks for one; an empty answer removes it, and a generated label takes its place.",
        )
        .arg(ArgSpec::option(
            "url",
            Some('u'),
            "The url of the bookmark. If not given, the current page's bookmark.",
        ))
        .arg(ArgSpec::optional("key", "The key, such as `j` or `jr`.")),
    );
    // Ermine-only end.
    r.register(
        CommandSpec::new("bookmark-del", "Delete a bookmark.")
            .arg(ArgSpec::flag("all", 'a', "If given, delete all bookmarks."))
            .arg(ArgSpec::optional(
                "url",
                "The url of the bookmark to delete. If not given, use the current page's url.",
            ))
            .maxsplit(0),
    );
    r.register(
        CommandSpec::new(
            "bookmark-list",
            "Show all bookmarks/quickmarks (ermine://bookmarks, where folders are organized).",
        )
        .arg(ArgSpec::flag(
            "jump",
            'j',
            "Jump to the \"bookmarks\" header.",
        ))
        .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
        .arg(ArgSpec::flag("bg", 'b', "Open in a background tab."))
        .arg(ArgSpec::flag("window", 'w', "Open in a new window.")),
    );
    r.register(
        CommandSpec::new("bookmark-load", "Load a bookmark.")
            .arg(ArgSpec::flag("tab", 't', "Load the bookmark in a new tab."))
            .arg(ArgSpec::flag(
                "bg",
                'b',
                "Load the bookmark in a new background tab.",
            ))
            .arg(ArgSpec::flag(
                "window",
                'w',
                "Load the bookmark in a new window.",
            ))
            .arg(ArgSpec::flag(
                "delete",
                'd',
                "Whether to delete the bookmark afterwards.",
            ))
            .arg(ArgSpec::positional(
                "url",
                "The url of the bookmark to load.",
            ))
            .maxsplit(0),
    );
    r.register(CommandSpec::new(
        "bookmarks-reload",
        "Reload bookmarks from disk.",
    ));
    r.register(CommandSpec::new(
        "clear-keychain",
        "Clear the currently entered key chain.",
    ));
    r.register(CommandSpec::new(
        "clear-messages",
        "Clear all message notifications.",
    ));
    r.register(
        CommandSpec::new(
            "click-element",
            "Click the element matching the given filter.",
        )
        .arg(ArgSpec::flag(
            "target",
            't',
            "How to open the clicked element (normal/tab/tab-bg/window).",
        ))
        .arg(ArgSpec::flag(
            "force-event",
            'f',
            "Force generating a fake click event.",
        ))
        .arg(ArgSpec::flag(
            "select-first",
            's',
            "Select first matching element if there are multiple.",
        ))
        .arg(ArgSpec::positional(
            "filter",
            "How to filter the elements. ",
        ))
        .arg(ArgSpec::optional(
            "value",
            "The value to filter for. Optional for 'focused' filter.",
        )),
    );
    r.register(CommandSpec::new("close", "Close the current window."));
    r.register(
        CommandSpec::new("cmd-edit", "Open an editor to modify the current command.").arg(
            ArgSpec::flag(
                "run",
                'r',
                "Run the command if the editor exits successfully.",
            ),
        ),
    );
    r.register(
        CommandSpec::new("cmd-later", "Execute a command after some time.")
            .arg(ArgSpec::positional(
                "duration",
                "Duration to wait in format XhYmZs or a number for milliseconds.",
            ))
            .arg(ArgSpec::positional(
                "command",
                "The command to run, with optional args.",
            ))
            .maxsplit(1),
    );
    r.register(
        CommandSpec::new("cmd-repeat", "Repeat a given command.")
            .arg(ArgSpec::positional("times", "How many times to repeat."))
            .arg(ArgSpec::positional(
                "command",
                "The command to run, with optional args.",
            ))
            .count()
            .maxsplit(1),
    );
    r.register(CommandSpec::new("cmd-repeat-last", "Repeat the last executed command.").count());
    r.register(
        CommandSpec::new("cmd-run-with-count", "Run a command with the given count.")
            .arg(ArgSpec::positional(
                "count-arg",
                "The count to pass to the command.",
            ))
            .arg(ArgSpec::positional(
                "command",
                "The command to run, with optional args.",
            ))
            .count()
            .maxsplit(1),
    );
    r.register(
        CommandSpec::new("cmd-set-text", "Preset the statusbar to some text.")
            .arg(ArgSpec::flag("space", 's', "If given, a space is added to the end."))
            .arg(ArgSpec::flag("append", 'a', "If given, the text is appended to the current text."))
            .arg(ArgSpec::flag("run-on-count", 'r', "If given with a count, the command is run with the given count rather than setting the command text."))
            .arg(ArgSpec::positional("text", "The commandline to set."))
            .maxsplit(0)
            .count(),
    );
    r.register(
        CommandSpec::new("config-clear", "Set all settings back to their default.").arg(
            ArgSpec::flag(
                "save",
                's',
                "If given, all configuration in autoconfig.toml is also removed.",
            ),
        ),
    );
    r.register(
        CommandSpec::new("config-cycle", "Cycle an option between multiple values.")
            .arg(ArgSpec::option(
                "pattern",
                Some('u'),
                "The link:configuring{outfilesuffix}#patterns[URL pattern] to use.",
            ))
            .arg(ArgSpec::flag(
                "temp",
                't',
                "Set value temporarily until Ermine is closed.",
            ))
            .arg(ArgSpec::flag(
                "print",
                'p',
                "Print the value after setting.",
            ))
            .arg(ArgSpec::positional("option", "The name of the option."))
            .arg(ArgSpec::vararg(
                "values",
                "The values to cycle through.",
                true,
            )),
    );
    r.register(
        CommandSpec::new(
            "config-dict-add",
            "Add a key/value pair to a dictionary option.",
        )
        .arg(ArgSpec::flag(
            "temp",
            't',
            "Add value temporarily until Ermine is closed.",
        ))
        .arg(ArgSpec::flag(
            "replace",
            'r',
            "Replace existing values. By default, existing values are not overwritten.",
        ))
        .arg(ArgSpec::positional("option", "The name of the option."))
        .arg(ArgSpec::positional("key", "The key to use."))
        .arg(ArgSpec::positional(
            "value",
            "The value to place in the dictionary.",
        )),
    );
    r.register(
        CommandSpec::new("config-dict-remove", "Remove a key from a dict.")
            .arg(ArgSpec::flag(
                "temp",
                't',
                "Remove value temporarily until Ermine is closed.",
            ))
            .arg(ArgSpec::positional("option", "The name of the option."))
            .arg(ArgSpec::positional(
                "key",
                "The key to remove from the dict.",
            )),
    );
    r.register(
        CommandSpec::new("config-diff", "Show all customized options.").arg(ArgSpec::flag(
            "include-hidden",
            'i',
            "Also include internal Ermine settings.",
        )),
    );
    r.register(
        CommandSpec::new("config-edit", "Open the config.toml file in the editor.").arg(
            ArgSpec::flag(
                "no-source",
                'n',
                "Don't re-source the config file after editing.",
            ),
        ),
    );
    r.register(
        CommandSpec::new(
            "config-list-add",
            "Append a value to a config option that is a list.",
        )
        .arg(ArgSpec::flag(
            "temp",
            't',
            "Add value temporarily until Ermine is closed.",
        ))
        .arg(ArgSpec::positional("option", "The name of the option."))
        .arg(ArgSpec::positional(
            "value",
            "The value to append to the end of the list.",
        )),
    );
    r.register(
        CommandSpec::new("config-list-remove", "Remove a value from a list.")
            .arg(ArgSpec::flag(
                "temp",
                't',
                "Remove value temporarily until Ermine is closed.",
            ))
            .arg(ArgSpec::positional("option", "The name of the option."))
            .arg(ArgSpec::positional(
                "value",
                "The value to remove from the list.",
            )),
    );
    r.register(
        CommandSpec::new("config-source", "Read a config file.")
            .arg(ArgSpec::flag("clear", 'c', "Clear current settings first."))
            .arg(ArgSpec::optional(
                "filename",
                "The file to load. If not given, loads the default config.toml.",
            )),
    );
    r.register(
        CommandSpec::new("config-unset", "Unset an option.")
            .arg(ArgSpec::option(
                "pattern",
                Some('u'),
                "The link:configuring{outfilesuffix}#patterns[URL pattern] to use.",
            ))
            .arg(ArgSpec::flag(
                "temp",
                't',
                "Set value temporarily until Ermine is closed.",
            ))
            .arg(ArgSpec::positional("option", "The name of the option.")),
    );
    r.register(
        CommandSpec::new(
            "config-write-py",
            "Write the current configuration to a config.py file.",
        )
        .arg(ArgSpec::flag(
            "force",
            'f',
            "Force overwriting existing files.",
        ))
        .arg(ArgSpec::flag(
            "defaults",
            'd',
            "Write the defaults instead of values configured via :set.",
        ))
        .arg(ArgSpec::optional(
            "filename",
            "The file to write to, or not given for the default config.py.",
        )),
    );
    r.register(
        CommandSpec::new("devtools", "Toggle the developer tools (web inspector).").arg(
            ArgSpec::optional(
                "position",
                "Where to open the devtools (right/left/top/bottom/window).",
            ),
        ),
    );
    r.register(CommandSpec::new(
        "devtools-focus",
        "Toggle focus between the devtools/tab.",
    ));
    r.register(
        CommandSpec::new(
            "download",
            "Download a given URL, or current page if no URL given.",
        )
        .arg(ArgSpec::flag(
            "mhtml",
            'm',
            "Download the current page and all assets as mhtml file.",
        ))
        .arg(ArgSpec::option(
            "dest",
            Some('d'),
            "The file path to write the download to, or not given to ask.",
        ))
        .arg(ArgSpec::optional(
            "url",
            "The URL to download. If not given, download the current page.",
        )),
    );
    r.register(
        CommandSpec::new("download-cancel", "Cancel the last/[count]th download.")
            .arg(ArgSpec::flag("all", 'a', "Cancel all running downloads"))
            .count(),
    );
    r.register(CommandSpec::new(
        "download-clear",
        "Remove all finished downloads from the list.",
    ));
    r.register(
        CommandSpec::new(
            "download-delete",
            "Delete the last/[count]th download from disk.",
        )
        .count(),
    );
    r.register(
        CommandSpec::new("download-open", "Open the last/[count]th download.")
            .arg(ArgSpec::flag("dir", 'd', "Whether to open the file's directory instead."))
            .arg(ArgSpec::optional("cmdline", "The command which should be used to open the file. A `{}` is expanded to the temporary file name. If no `{}` is"))
            .maxsplit(0)
            .count(),
    );
    r.register(
        CommandSpec::new(
            "download-remove",
            "Remove the last/[count]th download from the list.",
        )
        .arg(ArgSpec::flag("all", 'a', "Remove all finished downloads."))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "download-retry",
            "Retry the first failed/[count]th download.",
        )
        .count(),
    );
    // Ermine-only: the downloads bar out of the way (`xd`, Escape, the bar's ✕).
    r.register(
        CommandSpec::new(
            "download-bar-toggle",
            "Hide the downloads bar, or show the running downloads' rows again; hidden downloads go on in the background and the statusbar counts them.",
        )
        .arg(ArgSpec::flag(
            "hide",
            'h',
            "Only hide: does nothing while the bar is hidden (Escape in normal mode).",
        )),
    );
    // Ermine-only end.
    r.register(CommandSpec::new(
        "edit-text",
        "Open an external editor with the currently selected form field.",
    ));
    r.register(
        CommandSpec::new("edit-url", "Navigate to a url formed in an external editor.")
            .arg(ArgSpec::flag("bg", 'b', "Open in a new background tab."))
            .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
            .arg(ArgSpec::flag("window", 'w', "Open in a new window."))
            .arg(ArgSpec::flag("private", 'p', "Open in a new private tab (with `--window`: in a new window)."))
            .arg(ArgSpec::flag("related", 'r', "If opening a new tab, position the tab as related to the current one (like clicking on a link)."))
            .arg(ArgSpec::optional("url", "URL to edit; defaults to the current page url.")),
    );
    r.register(
        CommandSpec::new(
            "fake-key",
            "Send a fake keypress or key string to the website or Ermine.",
        )
        .arg(ArgSpec::flag(
            "global",
            'g',
            "If given, the keys are sent to the Ermine UI.",
        ))
        .arg(ArgSpec::positional("keystring", "The keystring to send.")),
    );
    r.register(
        CommandSpec::new("forward", "Go forward in the history of the current tab.")
            .arg(ArgSpec::flag("tab", 't', "Go forward in a new tab."))
            .arg(ArgSpec::flag("bg", 'b', "Go forward in a background tab."))
            .arg(ArgSpec::flag("window", 'w', "Go forward in a new window."))
            .arg(ArgSpec::flag(
                "quiet",
                'q',
                "Don't show an error if already at the end of history.",
            ))
            .arg(ArgSpec::optional(
                "index",
                "Which page to go forward to, count takes precedence.",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new("fullscreen", "Toggle fullscreen mode.")
            .arg(ArgSpec::flag(
                "leave",
                'l',
                "Only leave fullscreen if it was entered by the page.",
            ))
            .arg(ArgSpec::flag(
                "enter",
                'e',
                "Activate fullscreen and do not toggle if it is already active.",
            )),
    );
    r.register(
        CommandSpec::new(
            "greasemonkey-reload",
            "Re-read Greasemonkey scripts from disk.",
        )
        .arg(ArgSpec::flag(
            "force",
            'f',
            "For any scripts that have required dependencies, re-download them.",
        ))
        .arg(ArgSpec::flag(
            "quiet",
            'q',
            "Suppress message after loading scripts.",
        )),
    );
    r.register(
        CommandSpec::new("help", "Show help about a command or setting.")
            .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
            .arg(ArgSpec::flag("bg", 'b', "Open in a background tab."))
            .arg(ArgSpec::flag("window", 'w', "Open in a new window."))
            .arg(ArgSpec::optional("topic", "The topic to show help for. ")),
    );
    r.register(
        CommandSpec::new("hint", "Start hinting: label the links (or other elements) to follow, open or copy one by typing its label.")
            .arg(ArgSpec::option("mode", Some('m'), "The hinting mode to use. "))
            .arg(ArgSpec::flag("add-history", 'a', "Whether to add the spawned or yanked link to the browsing history."))
            .arg(ArgSpec::flag("rapid", 'r', "Whether to do rapid hinting. With rapid hinting, the hint mode isn't left after a hint is followed, so you can easily"))
            .arg(ArgSpec::flag("first", 'f', "Click the first hinted element without prompting."))
            .arg(ArgSpec::optional("group", "The element types to hint: a `hints.selectors` group; `text` (Ermine) hints blocks of text when `hints.selectors` does not define it."))
            .arg(ArgSpec::optional("target", "What to do with the selected element. Ermine adds `pane` (open the link in a new pane) and `caret` (put the caret at the start of its text and enter caret mode)."))
            .arg(ArgSpec::vararg("args", "Arguments for spawn/userscript/run/fill. ", true))
            .maxsplit(2),
    );
    r.register(
        CommandSpec::new("history", "Show browsing history.")
            .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
            .arg(ArgSpec::flag("bg", 'b', "Open in a background tab."))
            .arg(ArgSpec::flag("window", 'w', "Open in a new window.")),
    );
    r.register(
        CommandSpec::new("history-clear", "Clear all browsing history.").arg(ArgSpec::flag(
            "force",
            'f',
            "Don't ask for confirmation.",
        )),
    );
    r.register(CommandSpec::new(
        "home",
        "Open main startpage in current tab.",
    ));
    r.register(
        CommandSpec::new("insert-text", "Insert text at cursor position.")
            .arg(ArgSpec::positional("text", "The text to insert."))
            .maxsplit(0),
    );
    r.register(
        CommandSpec::new("jseval", "Evaluate a JavaScript string.")
            .arg(ArgSpec::flag("file", 'f', "Interpret js-code as a path to a file. If the path is relative, the file is searched in a js/ subdir"))
            .arg(ArgSpec::flag("url", 'u', "Interpret js-code as a `javascript:...` URL."))
            .arg(ArgSpec::flag("quiet", 'q', "Don't show resulting JS object."))
            .arg(ArgSpec::flag("world", 'w', "Ignored on QtWebKit. On QtWebEngine, a world ID or name to run the snippet in. Predefined world names are:"))
            .arg(ArgSpec::positional("js-code", "The string/file to evaluate."))
            .maxsplit(0)
            .no_cmd_split(),
    );
    r.register(
        CommandSpec::new("jump-mark", "Jump to the mark named by `key`.").arg(ArgSpec::positional(
            "key",
            "mark identifier; capital indicates a global mark",
        )),
    );
    r.register(
        CommandSpec::new("macro-record", "Start or stop recording a macro.").arg(
            ArgSpec::optional("register", "Which register to store the macro in."),
        ),
    );
    r.register(
        CommandSpec::new("macro-run", "Run a recorded macro.")
            .arg(ArgSpec::optional("register", "Which macro to run."))
            .count(),
    );
    r.register(
        CommandSpec::new("message-error", "Show an error message in the statusbar.")
            .arg(ArgSpec::flag("rich", 'r', "Render the given text as https://doc.qt.io/qt-6/richtext-html-subset.html[Qt Rich Text]."))
            .arg(ArgSpec::positional("text", "The text to show.")),
    );
    r.register(
        CommandSpec::new("message-info", "Show an info message in the statusbar.")
            .arg(ArgSpec::flag("rich", 'r', "Render the given text as https://doc.qt.io/qt-6/richtext-html-subset.html[Qt Rich Text]."))
            .arg(ArgSpec::positional("text", "The text to show."))
            .count(),
    );
    r.register(
        CommandSpec::new("message-warning", "Show a warning message in the statusbar.")
            .arg(ArgSpec::flag("rich", 'r', "Render the given text as https://doc.qt.io/qt-6/richtext-html-subset.html[Qt Rich Text]."))
            .arg(ArgSpec::positional("text", "The text to show.")),
    );
    r.register(
        CommandSpec::new("messages", "Show a log of past messages.")
            .arg(ArgSpec::flag("plain", 'p', "Whether to show plaintext (as opposed to html)."))
            .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
            .arg(ArgSpec::flag("bg", 'b', "Open in a background tab."))
            .arg(ArgSpec::flag("window", 'w', "Open in a new window."))
            .arg(ArgSpec::flag("logfilter", 'f', "A comma-separated filter string of logging categories. If the filter string starts with an exclamation mark, it"))
            .arg(ArgSpec::optional("level", "Include messages with `level` or higher severity. Valid values: vdebug, debug, info, warning, error, critical.")),
    );
    r.register(
        CommandSpec::new("mode-enter", "Enter a key mode (caret: select text to copy; insert: type into the page; passthrough: every key to the page).")
            .arg(ArgSpec::positional("mode", "The mode to enter. See `:help bindings.commands` for the available modes, but note that hint/command/yesno/prompt mode")),
    );
    r.register(
        CommandSpec::new(
            "navigate",
            "Open typical prev/next links or navigate using the URL path.",
        )
        .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
        .arg(ArgSpec::flag("bg", 'b', "Open in a background tab."))
        .arg(ArgSpec::flag("window", 'w', "Open in a new window."))
        .arg(ArgSpec::positional("where", "What to open. "))
        .count(),
    );
    r.register(CommandSpec::new("nop", "Do nothing."));
    r.register(
        CommandSpec::new("open", "Open a URL in the current/[count]th tab.")
            .arg(ArgSpec::flag("related", 'r', "If opening a new tab, position the tab as related to the current one (like clicking on a link)."))
            .arg(ArgSpec::flag("bg", 'b', "Open in a new background tab."))
            .arg(ArgSpec::flag("tab", 't', "Open in a new tab."))
            .arg(ArgSpec::flag("window", 'w', "Open in a new window."))
            .arg(ArgSpec::flag("secure", 's', "Force HTTPS."))
            .arg(ArgSpec::flag("private", 'p', "Open in a new private tab (with `--window`: in a new window)."))
            // Ermine-only: panes inside tabs.
            .arg(ArgSpec::flag("pane", 'P', "Open in a new pane of the current tab."))
            // Ermine-only end.
            .arg(ArgSpec::optional("url", "The URL to open."))
            .maxsplit(0)
            .count(),
    );
    r.register(
        CommandSpec::new("print", "Print the current/[count]th tab.")
            .arg(ArgSpec::flag(
                "preview",
                'p',
                "Show preview instead of printing.",
            ))
            .arg(ArgSpec::flag(
                "pdf",
                'f',
                "The file path to write the PDF to.",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new("process", "Manage processes spawned by Ermine.")
            .arg(ArgSpec::optional(
                "pid",
                "The process ID of the process to manage.",
            ))
            .arg(ArgSpec::optional(
                "action",
                "What to do with the given process: ",
            )),
    );
    r.register(
        CommandSpec::new("quickmark-add", "Add a new quickmark.")
            .arg(ArgSpec::positional("url", "The url to add as quickmark."))
            .arg(ArgSpec::positional(
                "name",
                "The name for the new quickmark.",
            )),
    );
    r.register(
        CommandSpec::new("quickmark-del", "Delete a quickmark.")
            .arg(ArgSpec::flag("all", 'a', "Delete all quickmarks."))
            .arg(ArgSpec::optional("name", "The name of the quickmark to delete. If not given, delete the quickmark for the current page (choosing one arbitrarily"))
            .maxsplit(0),
    );
    r.register(
        CommandSpec::new("quickmark-load", "Load a quickmark.")
            .arg(ArgSpec::flag(
                "tab",
                't',
                "Load the quickmark in a new tab.",
            ))
            .arg(ArgSpec::flag(
                "bg",
                'b',
                "Load the quickmark in a new background tab.",
            ))
            .arg(ArgSpec::flag(
                "window",
                'w',
                "Load the quickmark in a new window.",
            ))
            .arg(ArgSpec::positional(
                "name",
                "The name of the quickmark to load.",
            ))
            .maxsplit(0),
    );
    r.register(CommandSpec::new(
        "quickmark-save",
        "Save the current page as a quickmark.",
    ));
    r.register(CommandSpec::new(
        "quickmarks-reload",
        "Reload quickmarks from disk.",
    ));
    r.register(
        CommandSpec::new("quit", "Quit Ermine.")
            .arg(ArgSpec::flag(
                "save",
                's',
                "When given, save the open windows even if auto_save.session is turned off.",
            ))
            .arg(ArgSpec::optional(
                "session",
                "The name of the session to save.",
            )),
    );
    r.register(
        CommandSpec::new("reload", "Reload the current/[count]th tab.")
            .arg(ArgSpec::flag("force", 'f', "Bypass the page cache."))
            .count(),
    );
    r.register(
        CommandSpec::new("report", "Report a bug in Ermine.")
            .arg(ArgSpec::optional(
                "info",
                "Information about the bug report. If given, no report dialog shows up.",
            ))
            .arg(ArgSpec::optional(
                "contact",
                "Contact information for the report.",
            )),
    );
    r.register(CommandSpec::new(
        "restart",
        "Restart Ermine while keeping existing tabs open.",
    ));
    r.register(
        CommandSpec::new("save", "Save configs and state.")
            .arg(ArgSpec::vararg("what", "What to save (`config`/`key-config`/`cookies`/...). If not given, everything is saved.", true)),
    );
    r.register(
        CommandSpec::new(
            "screenshot",
            "Take a screenshot of the currently shown part of the page.",
        )
        .arg(ArgSpec::flag(
            "rect",
            'r',
            "The rectangle to save, as a string like WxH+X+Y.",
        ))
        .arg(ArgSpec::flag("force", 'f', "Overwrite existing files."))
        .arg(ArgSpec::positional(
            "filename",
            "The file to save the screenshot to (~ gets expanded).",
        )),
    );
    r.register(
        CommandSpec::new("scroll", "Scroll the current tab in the given direction.")
            .arg(ArgSpec::positional(
                "direction",
                "In which direction to scroll (up/down/left/right/top/bottom).",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new("scroll-page", "Scroll the frame page-wise.")
            .arg(ArgSpec::flag("top-navigate", 't', ":navigate action (prev, decrement) to run when scrolling up at the top of the page."))
            .arg(ArgSpec::flag("bottom-navigate", 'b', ":navigate action (next, increment) to run when scrolling down at the bottom of the page."))
            .arg(ArgSpec::positional("x", "How many pages to scroll to the right."))
            .arg(ArgSpec::positional("y", "How many pages to scroll down."))
            .count(),
    );
    r.register(
        CommandSpec::new(
            "scroll-px",
            "Scroll the current tab by 'count * dx/dy' pixels.",
        )
        .arg(ArgSpec::positional(
            "dx",
            "How much to scroll in x-direction.",
        ))
        .arg(ArgSpec::positional(
            "dy",
            "How much to scroll in y-direction.",
        ))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "scroll-to-anchor",
            "Scroll to the given anchor in the document.",
        )
        .arg(ArgSpec::positional("name", "The anchor to scroll to.")),
    );
    r.register(
        CommandSpec::new(
            "scroll-to-perc",
            "Scroll to a specific percentage of the page.",
        )
        .arg(ArgSpec::flag(
            "horizontal",
            'x',
            "Scroll horizontally instead of vertically.",
        ))
        .arg(ArgSpec::optional("perc", "Percentage to scroll."))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "search",
            "Search for (find) a text on the current page. With no text, clear results.",
        )
        .arg(ArgSpec::flag("reverse", 'r', "Reverse search direction."))
        .arg(ArgSpec::optional("text", "The text to search for."))
        .maxsplit(0),
    );
    r.register(
        CommandSpec::new(
            "search-next",
            "Continue the search to the ([count]th) next term (find next).",
        )
        .count(),
    );
    r.register(
        CommandSpec::new(
            "search-prev",
            "Continue the search to the ([count]th) previous term (find previous).",
        )
        .count(),
    );
    r.register(
        CommandSpec::new("selection-follow", "Follow the selected text.").arg(ArgSpec::flag(
            "tab",
            't',
            "Load the selected link in a new tab.",
        )),
    );
    r.register(
        CommandSpec::new("session-delete", "Delete a session.")
            .arg(ArgSpec::flag(
                "force",
                'f',
                "Force deleting internal sessions (starting with an underline).",
            ))
            .arg(ArgSpec::positional("name", "The name of the session.")),
    );
    r.register(
        CommandSpec::new("session-load", "Load a session.")
            .arg(ArgSpec::flag("clear", 'c', "Close all existing windows."))
            .arg(ArgSpec::flag(
                "temp",
                't',
                "Don't set the current session for :session-save.",
            ))
            .arg(ArgSpec::flag(
                "force",
                'f',
                "Force loading internal sessions (starting with an underline).",
            ))
            .arg(ArgSpec::flag(
                "delete",
                'd',
                "Delete the saved session once it has loaded.",
            ))
            .arg(ArgSpec::positional("name", "The name of the session.")),
    );
    r.register(
        CommandSpec::new("session-save", "Save a session.")
            .arg(ArgSpec::flag("current", 'c', "Save the current session instead of the default."))
            .arg(ArgSpec::flag("quiet", 'q', "Don't show confirmation message."))
            .arg(ArgSpec::flag("force", 'f', "Force saving internal sessions (starting with an underline)."))
            .arg(ArgSpec::flag("only-active-window", 'o', "Saves only tabs of the currently active window."))
            .arg(ArgSpec::flag("with-private", 'p', "Ignored: private tabs are never saved."))
            .arg(ArgSpec::flag("no-history", 'n', "Don't store tab history."))
            .arg(ArgSpec::optional("name", "The name of the session. If not given, the session configured in session.default_name is saved.")),
    );
    r.register(
        CommandSpec::new("set", "Set an option.")
            .arg(ArgSpec::flag(
                "temp",
                't',
                "Set value temporarily until Ermine is closed.",
            ))
            .arg(ArgSpec::flag(
                "print",
                'p',
                "Print the value after setting.",
            ))
            .arg(ArgSpec::option(
                "pattern",
                Some('u'),
                "The link:configuring{outfilesuffix}#patterns[URL pattern] to use.",
            ))
            .arg(ArgSpec::optional("option", "The name of the option."))
            .arg(ArgSpec::optional("value", "The value to set.")),
    );
    r.register(
        CommandSpec::new(
            "set-mark",
            "Set a mark at the current scroll position in the current tab.",
        )
        .arg(ArgSpec::positional(
            "key",
            "mark identifier; capital indicates a global mark",
        )),
    );
    r.register(
        CommandSpec::new("spawn", "Spawn an external command.")
            .arg(ArgSpec::flag("userscript", 'u', "Run the command as a userscript. You can use an absolute path, or store the userscript in one of those"))
            .arg(ArgSpec::flag("verbose", 'v', "Show notifications when the command started/exited."))
            .arg(ArgSpec::flag("output", 'o', "Show the output in a new tab."))
            .arg(ArgSpec::flag("output-messages", 'm', "Show the output as messages."))
            .arg(ArgSpec::flag("detach", 'd', "Detach the command from Ermine so that it continues running when Ermine quits."))
            .arg(ArgSpec::positional("cmdline", "The commandline to execute."))
            .maxsplit(0)
            .no_replace_variables()
            .count(),
    );
    r.register(CommandSpec::new("stop", "Stop loading in the current/[count]th tab.").count());
    r.register(
        CommandSpec::new("tab-clone", "Duplicate the current tab.")
            .arg(ArgSpec::flag("bg", 'b', "Open in a background tab."))
            .arg(ArgSpec::flag("window", 'w', "Open in a new window."))
            .arg(ArgSpec::flag(
                "private",
                'p',
                "Open the copy as a private tab.",
            )),
    );
    r.register(
        CommandSpec::new("tab-close", "Close the current/[count]th tab.")
            .arg(ArgSpec::flag("prev", 'p', "Force selecting the tab before the current tab."))
            .arg(ArgSpec::flag("next", 'n', "Force selecting the tab after the current tab."))
            .arg(ArgSpec::flag("opposite", 'o', "Force selecting the tab in the opposite direction of what's configured in 'tabs.select_on_remove'."))
            .arg(ArgSpec::flag("force", 'f', "Avoid confirmation for pinned tabs."))
            .count(),
    );
    r.register(
        CommandSpec::new("tab-focus", "Select the tab given as argument/[count].")
            .arg(ArgSpec::flag("no-last", 'n', "Whether to avoid focusing last tab if already focused."))
            .arg(ArgSpec::optional("index", "The tab index to focus, starting with 1. The special value `last` focuses the last focused tab (regardless of count),"))
            .count(),
    );
    r.register(
        CommandSpec::new(
            "tab-give",
            "Give the current tab to a new or existing window if win_id given.",
        )
        .arg(ArgSpec::flag(
            "keep",
            'k',
            "If given, keep the old tab around.",
        ))
        .arg(ArgSpec::flag(
            "private",
            'p',
            "Make the tab a private tab where it goes.",
        ))
        .arg(ArgSpec::optional(
            "win-id",
            "The window ID of the window to give the current tab to.",
        ))
        .count(),
    );
    r.register(
        CommandSpec::new(
            "tab-move",
            "Move the current tab according to the argument and [count].",
        )
        .arg(ArgSpec::optional(
            "index",
            "`+` or `-` to move relative to the current tab by count, or a default of 1 space.",
        ))
        .count(),
    );
    r.register(CommandSpec::new("tab-mute", "Mute/Unmute the current/[count]th tab.").count());
    r.register(
        CommandSpec::new(
            "tab-next",
            "Switch to the next tab, or switch [count] tabs forward.",
        )
        .count(),
    );
    r.register(
        CommandSpec::new("tab-only", "Close all tabs except for the current one.")
            .arg(ArgSpec::flag("prev", 'p', "Keep tabs before the current."))
            .arg(ArgSpec::flag("next", 'n', "Keep tabs after the current."))
            .arg(ArgSpec::flag(
                "pinned",
                'P',
                "What to do with pinned tabs. Valid values: prompt, close, keep.",
            ))
            .arg(ArgSpec::flag(
                "force",
                'f',
                "Avoid confirmation for pinned tabs.",
            )),
    );
    r.register(CommandSpec::new("tab-pin", "Pin/Unpin the current/[count]th tab.").count());
    r.register(
        CommandSpec::new(
            "tab-prev",
            "Switch to the previous tab, or switch [count] tabs back.",
        )
        .count(),
    );
    r.register(
        CommandSpec::new("tab-select", "Select tab by index or url/title best match.")
            .arg(ArgSpec::optional("index", "The [win_id/]index of the tab to focus. Or a substring in which case the closest match will be focused. Ermine: `name:LABEL` picks a tab by its name (tab-rename) only; a plain substring tries tab names before titles and URLs."))
            .maxsplit(0)
            .count(),
    );
    r.register(
        CommandSpec::new("tab-take", "Take a tab from another window.")
            .arg(ArgSpec::flag("keep", 'k', "If given, keep the old tab around."))
            .arg(ArgSpec::positional("index", "The [win_id/]index of the tab to take. Or a substring in which case the closest match will be taken."))
            .maxsplit(0),
    );
    r.register(
        CommandSpec::new("unbind", "Unbind a keychain.")
            .arg(ArgSpec::option("mode", Some('m'), "The mode to unbind the key in (default: `normal`). See `:help bindings.commands` for the available modes."))
            .arg(ArgSpec::positional("key", "The keychain to unbind. See the help for `:bind` for the correct syntax for keychains.")),
    );
    r.register(
        CommandSpec::new("undo", "Re-open the last closed tab(s) or window.")
            .arg(ArgSpec::flag(
                "window",
                'w',
                "Re-open the last closed window (and its tabs).",
            ))
            .arg(ArgSpec::optional(
                "depth",
                "Same as `count` but as argument for completion, `count` takes precedence.",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new("version", "Show version information.").arg(ArgSpec::flag(
            "paste",
            'p',
            "Paste to pastebin.",
        )),
    );
    r.register(
        CommandSpec::new("view-source", "Show the source of the current page in a new tab.")
            .arg(ArgSpec::flag("edit", 'e', "Edit the source in the editor instead of opening a tab."))
            .arg(ArgSpec::flag("pygments", 'p', "Use pygments to generate the view. This is always the case for QtWebKit. For QtWebEngine it may display")),
    );
    r.register(CommandSpec::new(
        "window-only",
        "Close all windows except for the current one.",
    ));
    r.register(
        CommandSpec::new(
            "yank",
            "Yank (copy) something to the clipboard or primary selection.",
        )
        .arg(ArgSpec::flag(
            "sel",
            's',
            "Use the primary selection instead of the clipboard.",
        ))
        .arg(ArgSpec::flag(
            "keep",
            'k',
            "Stay in visual mode after yanking the selection.",
        ))
        .arg(ArgSpec::flag(
            "quiet",
            'q',
            "Don't show an information message.",
        ))
        .arg(ArgSpec::optional("what", "What to yank. "))
        .arg(ArgSpec::optional(
            "inline",
            "A block of text, to be yanked if 'what' is inline and ignored otherwise.",
        )),
    );
    r.register(
        CommandSpec::new("zoom", "Set the zoom level for the current tab.")
            .arg(ArgSpec::flag(
                "quiet",
                'q',
                "Don't show a zoom level message.",
            ))
            .arg(ArgSpec::optional("level", "The zoom percentage to set."))
            .count(),
    );
    r.register(
        CommandSpec::new("zoom-in", "Increase the zoom level for the current tab.")
            .arg(ArgSpec::flag(
                "quiet",
                'q',
                "Don't show a zoom level message.",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new("zoom-out", "Decrease the zoom level for the current tab.")
            .arg(ArgSpec::flag(
                "quiet",
                'q',
                "Don't show a zoom level message.",
            ))
            .count(),
    );
    r.register(
        CommandSpec::new(
            "command-accept",
            "Execute the command currently in the commandline.",
        )
        .arg(ArgSpec::flag(
            "rapid",
            'r',
            "Run the command without closing or clearing the command bar.",
        ))
        .modes(&[KeyMode::Command]),
    );
    r.register(
        CommandSpec::new(
            "command-history-next",
            "Go forward in the commandline history.",
        )
        .modes(&[KeyMode::Command]),
    );
    r.register(
        CommandSpec::new(
            "command-history-prev",
            "Go back in the commandline history.",
        )
        .modes(&[KeyMode::Command]),
    );
    r.register(
        CommandSpec::new("completion-item-del", "Delete the current completion item.")
            .modes(&[KeyMode::Command]),
    );
    r.register(
        CommandSpec::new(
            "completion-item-focus",
            "Shift the focus of the completion menu to another item.",
        )
        .arg(ArgSpec::flag(
            "history",
            'H',
            "Navigate through command history if no text was typed.",
        ))
        .arg(ArgSpec::positional(
            "which",
            "'next', 'prev', 'next-category', 'prev-category',",
        ))
        .modes(&[KeyMode::Command]),
    );
    r.register(
        CommandSpec::new(
            "completion-item-yank",
            "Yank the current completion item into the clipboard.",
        )
        .arg(ArgSpec::flag(
            "sel",
            's',
            "Use the primary selection instead of the clipboard.",
        ))
        .modes(&[KeyMode::Command]),
    );
    r.register(
        CommandSpec::new("hint-follow", "Follow a hint.")
            .arg(ArgSpec::flag(
                "select",
                's',
                "Only select the given hint, don't necessarily follow it.",
            ))
            .arg(ArgSpec::optional("keystring", "The hint to follow."))
            .modes(&[KeyMode::Hint]),
    );
    r.register(
        CommandSpec::new("mode-leave", "Leave the mode we're currently in.")
            .not_modes(&[KeyMode::Normal]),
    );
    r.register(
        CommandSpec::new(
            "move-to-end-of-document",
            "Move the cursor or selection to the end of the document.",
        )
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-end-of-line",
            "Move the cursor or selection to the end of line.",
        )
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-end-of-next-block",
            "Move the cursor or selection to the end of next block.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-end-of-prev-block",
            "Move the cursor or selection to the end of previous block.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-end-of-word",
            "Move the cursor or selection to the end of the word.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-next-char",
            "Move the cursor or selection to the next char.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-next-line",
            "Move the cursor or selection to the next line.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-next-word",
            "Move the cursor or selection to the next word.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-prev-char",
            "Move the cursor or selection to the previous char.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-prev-line",
            "Move the cursor or selection to the prev line.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-prev-word",
            "Move the cursor or selection to the previous word.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-start-of-document",
            "Move the cursor or selection to the start of the document.",
        )
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-start-of-line",
            "Move the cursor or selection to the start of the line.",
        )
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-start-of-next-block",
            "Move the cursor or selection to the start of next block.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "move-to-start-of-prev-block",
            "Move the cursor or selection to the start of previous block.",
        )
        .count()
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new("prompt-accept", "Accept the current prompt.")
            .modes(&[KeyMode::Prompt, KeyMode::Yesno])
            .arg(ArgSpec::flag("save", 's', "Save the value to the config."))
            .arg(ArgSpec::optional("value", "If given, uses this value instead of the entered one. For boolean prompts, \"yes\"/\"no\" are accepted as value."))
            ,
    );
    r.register(
        CommandSpec::new(
            "prompt-fileselect-external",
            "Choose a location using a configured external picker.",
        )
        .modes(&[KeyMode::Prompt]),
    );
    r.register(
        CommandSpec::new(
            "prompt-item-focus",
            "Shift the focus of the prompt file completion menu to another item.",
        )
        .arg(ArgSpec::positional("which", "'next', 'prev'"))
        .modes(&[KeyMode::Prompt]),
    );
    r.register(
        CommandSpec::new("prompt-open-download", "Immediately open a download.")
            .arg(ArgSpec::flag("pdfjs", 'p', "Show the download in a new tab, in Chromium's PDF viewer (Ermine has no PDF.js)."))
            .arg(ArgSpec::optional("cmdline", "The command which should be used to open the file. A `{}` is expanded to the temporary file name. If no `{}` is"))
            .maxsplit(0)
            .modes(&[KeyMode::Prompt]),
    );
    r.register(
        CommandSpec::new("prompt-yank", "Yank URL to clipboard or primary selection.")
            .arg(ArgSpec::flag(
                "sel",
                's',
                "Use the primary selection instead of the clipboard.",
            ))
            .modes(&[KeyMode::Prompt]),
    );
    r.register(CommandSpec::new(
        "rl-backward-char",
        "Move back a character.",
    ));
    r.register(CommandSpec::new(
        "rl-backward-delete-char",
        "Delete the character before the cursor.",
    ));
    r.register(CommandSpec::new(
        "rl-backward-kill-word",
        "Remove chars from the cursor to the beginning of the word.",
    ));
    r.register(CommandSpec::new(
        "rl-backward-word",
        "Move back to the start of the current or previous word.",
    ));
    r.register(CommandSpec::new(
        "rl-beginning-of-line",
        "Move to the start of the line.",
    ));
    r.register(CommandSpec::new(
        "rl-delete-char",
        "Delete the character after the cursor.",
    ));
    r.register(CommandSpec::new(
        "rl-end-of-line",
        "Move to the end of the line.",
    ));
    r.register(CommandSpec::new(
        "rl-filename-rubout",
        "Delete backwards using the OS path separator as boundary.",
    ));
    r.register(CommandSpec::new(
        "rl-forward-char",
        "Move forward a character.",
    ));
    r.register(CommandSpec::new(
        "rl-forward-word",
        "Move forward to the end of the next word.",
    ));
    r.register(CommandSpec::new(
        "rl-kill-line",
        "Remove chars from the cursor to the end of the line.",
    ));
    r.register(CommandSpec::new(
        "rl-kill-word",
        "Remove chars from the cursor to the end of the current word.",
    ));
    r.register(
        CommandSpec::new(
            "rl-rubout",
            "Delete backwards using the given characters as boundaries.",
        )
        .arg(ArgSpec::positional(
            "delim",
            "A string of characters (or a single character) until which text will be deleted.",
        )),
    );
    r.register(CommandSpec::new(
        "rl-unix-line-discard",
        "Remove chars backward from the cursor to the beginning of the line.",
    ));
    r.register(CommandSpec::new(
        "rl-yank",
        "Paste the most recently deleted text.",
    ));
    r.register(
        CommandSpec::new(
            "selection-drop",
            "Drop selection and keep selection mode enabled.",
        )
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "selection-reverse",
            "Swap the stationary and moving end of the current selection.",
        )
        .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new("selection-toggle", "Toggle caret selection mode.")
            .arg(ArgSpec::flag("line", 'l', "Enables line-selection."))
            // Ermine-only: Shift-arrows start a selection and never stop one.
            .arg(ArgSpec::flag(
                "on",
                'o',
                "Only start selecting: does nothing while a selection is being made.",
            ))
            // Ermine-only end.
            .modes(&[KeyMode::Caret]),
    );
    r.register(
        CommandSpec::new(
            "debug-all-objects",
            "Print a list of  all objects to the debug log.",
        )
        .debug(),
    );
    r.register(CommandSpec::new("debug-cache-stats", "Print LRU cache stats.").debug());
    r.register(
        CommandSpec::new(
            "debug-clear-ssl-errors",
            "Clear remembered SSL error answers.",
        )
        .debug(),
    );
    r.register(CommandSpec::new("debug-console", "Show the debugging console.").debug());
    r.register(
        CommandSpec::new("debug-crash", "Crash for debugging purposes.")
            .arg(ArgSpec::optional(
                "typ",
                "either 'exception' or 'segfault'.",
            ))
            .debug(),
    );
    r.register(
        CommandSpec::new(
            "debug-dump-history",
            "Dump the history to a file in the old pre-SQL format.",
        )
        .arg(ArgSpec::positional("dest", "Where to write the file to."))
        .debug(),
    );
    r.register(
        CommandSpec::new(
            "debug-dump-page",
            "Dump the current page's content to a file.",
        )
        .arg(ArgSpec::flag(
            "plain",
            'p',
            "Write plain text instead of HTML.",
        ))
        .arg(ArgSpec::positional("dest", "Where to write the file to."))
        .debug(),
    );
    r.register(CommandSpec::new("debug-keytester", "Show a keytester widget.").debug());
    r.register(
        CommandSpec::new(
            "debug-log-capacity",
            "Change the number of log lines to be stored in RAM.",
        )
        .arg(ArgSpec::positional(
            "capacity",
            "Number of lines for the log.",
        ))
        .debug(),
    );
    r.register(
        CommandSpec::new("debug-log-filter", "Change the log filter for console logging.")
            .arg(ArgSpec::positional("filters", "A comma separated list of logger names. Can also be \"none\" to clear any existing filters."))
            .debug(),
    );
    r.register(
        CommandSpec::new(
            "debug-pyeval",
            "Evaluate a python string and display the results as a web page.",
        )
        .arg(ArgSpec::flag(
            "file",
            'f',
            "Interpret s as a path to file, also implies --quiet.",
        ))
        .arg(ArgSpec::flag(
            "quiet",
            'q',
            "Don't show the output in a new tab.",
        ))
        .arg(ArgSpec::positional("s", "The string to evaluate."))
        .maxsplit(0)
        .no_cmd_split()
        .debug(),
    );
    r.register(
        CommandSpec::new(
            "debug-set-fake-clipboard",
            "Put data into the fake clipboard and enable logging, used for tests.",
        )
        .arg(ArgSpec::optional(
            "s",
            "The text to put into the fake clipboard, or unset to enable logging.",
        ))
        .debug(),
    );
    r.register(
        CommandSpec::new("debug-trace", "Trace executed code via hunter.")
            .arg(ArgSpec::optional(
                "expr",
                "What to trace, passed to hunter.",
            ))
            .maxsplit(0)
            .no_cmd_split()
            .debug(),
    );
    r.register(
        CommandSpec::new("debug-webaction", "Execute a webaction.")
            .arg(ArgSpec::positional(
                "action",
                "The action to execute, e.g. MoveToNextChar.",
            ))
            .count()
            .debug(),
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{CommandError, CommandParser, ParserConfig};
    use crate::defaults::default_bindings;
    use crate::keys::KeySequence;

    #[test]
    fn registry_has_every_command_the_defaults_use() {
        let reg = builtin_commands();
        let parser = CommandParser::new(false, true);
        let cfg = ParserConfig::default();
        let mut problems = Vec::new();
        for mac in [true, false] {
            for (mode, keys, cmdline) in default_bindings(mac) {
                let keys = keys.as_str();
                if let Err(e) = KeySequence::parse(keys) {
                    problems.push(format!("{mode} {keys:?}: {e}"));
                }
                match parser.parse_all(cmdline, &reg, &cfg, false, false) {
                    Ok(results) => {
                        for r in results {
                            let spec = reg.get(&r.name).unwrap();
                            if let Err(e) = spec.parse_args(&r.args) {
                                problems.push(format!("{mode} {keys:?} -> {cmdline:?}: {e}"));
                            }
                        }
                    }
                    Err(CommandError::Empty) => {}
                    Err(e) => problems.push(format!("{mode} {keys:?} -> {cmdline:?}: {e}")),
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// Descriptions that may name qutebrowser, because they mean qutebrowser itself and not
    /// the running app: (command or setting, why).
    const QUTEBROWSER_ALLOWED: &[(&str, &str)] = &[
        (
            "backend",
            "says the setting exists so qutebrowser configs load, and that Ermine ignores it",
        ),
        (
            "bookmark-import",
            "names qutebrowser as a source to import bookmarks from, not the running app",
        ),
    ];

    /// Help texts mean Ermine when they say "the browser": "Quit qutebrowser." on `:help`
    /// was the 0.22 complaint. Settings get the same rewrite in tools/gen-settings.py.
    #[test]
    fn descriptions_say_ermine() {
        let allowed = |name: &str| QUTEBROWSER_ALLOWED.iter().any(|(n, _)| *n == name);
        let mut found = vec![];
        for spec in builtin_commands().specs() {
            let texts = std::iter::once(&spec.desc).chain(spec.args.iter().map(|a| &a.desc));
            for text in texts {
                if text.to_lowercase().contains("qutebrowser") && !allowed(&spec.name) {
                    found.push(format!(":{} {text:?}", spec.name));
                }
            }
        }
        for setting in crate::settings::SETTINGS {
            if setting.desc.to_lowercase().contains("qutebrowser") && !allowed(setting.name) {
                found.push(format!("{} {:?}", setting.name, setting.desc));
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
        for (name, _) in QUTEBROWSER_ALLOWED {
            let still_needed = builtin_commands().get(name).is_some_and(|c| {
                std::iter::once(&c.desc)
                    .chain(c.args.iter().map(|a| &a.desc))
                    .any(|t| t.contains("qutebrowser"))
            }) || crate::settings::SETTINGS
                .iter()
                .any(|s| s.name == *name && s.desc.contains("qutebrowser"));
            assert!(
                still_needed,
                "{name} is allowlisted but no longer says qutebrowser"
            );
        }
    }

    #[test]
    fn config_edit_on_cmd_comma() {
        let all = default_bindings(true);
        for keys in ["<Meta-,>", "<Alt-,>"] {
            let seq = KeySequence::parse(keys).unwrap();
            // A comma inside `<...>` is the key, not a separator; shown Qt-style.
            assert_eq!(seq.to_string(), keys.replace('-', "+"));
            assert!(
                all.iter()
                    .any(|(m, k, c)| *m == "normal" && k == keys && *c == "config-edit"),
                "{keys}"
            );
        }
    }

    #[test]
    fn spot_checks() {
        let reg = builtin_commands();
        let open = reg.get("open").unwrap();
        assert_eq!(open.maxsplit, Some(0));
        assert!(open.takes_count);
        assert!(reg.get("bind").unwrap().no_cmd_split);
        assert!(reg.get("spawn").unwrap().no_replace_variables);
        assert_eq!(reg.get("hint").unwrap().maxsplit, Some(2));
        assert!(
            reg.get("command-accept").unwrap().modes.as_deref() == Some(&[KeyMode::Command][..])
        );
        assert!(
            reg.get("mode-leave")
                .unwrap()
                .validate_mode(KeyMode::Normal)
                .is_err()
        );
        assert!(reg.get("debug-crash").unwrap().debug);
        assert!(reg.len() > 150, "{}", reg.len());
    }
}
