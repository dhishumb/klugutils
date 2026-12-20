# Commands

Generated from `crates/ermine-core/src/commands.rs` by `crates/ermine-core/src/docs.rs`; do not edit by hand.
Regenerate with `ERMINE_BLESS_DOCS=1 cargo test -p ermine-core docs`.

Every command Ermine knows. Type them on the command line after `:` (`o` and `:` open it), bind them to keys (`docs/CONFIG.md`), chain them with `;;`, or send them over RPC (`ermine-cli :COMMAND`). Names, arguments and flags are qutebrowser's; commands and arguments marked **Ermine** are Ermine's own. A command that takes a count accepts a number typed before its key (`3d`) or `:cmd-run-with-count`.

In arguments, the variables `{url}`, `{url:pretty}`, `{url:domain}`, `{url:auth}`, `{url:scheme}`, `{url:username}`, `{url:password}`, `{url:host}`, `{url:port}`, `{url:path}`, `{url:query}`, `{url:yank}`, `{title}`, `{clipboard}`, `{primary}` are replaced with the current page's values before the command runs (`{{url}}` gives a literal `{url}`); commands noted below pass them on unreplaced.

## Index

[`:adblock-update`](#adblock-update) · [`:back`](#back) · [`:bind`](#bind) · [`:bookmark-add`](#bookmark-add) · [`:bookmark-del`](#bookmark-del) · [`:bookmark-folder-del`](#bookmark-folder-del) · [`:bookmark-folder-new`](#bookmark-folder-new) · [`:bookmark-folder-rename`](#bookmark-folder-rename) · [`:bookmark-import`](#bookmark-import) · [`:bookmark-jump`](#bookmark-jump) · [`:bookmark-key`](#bookmark-key) · [`:bookmark-list`](#bookmark-list) · [`:bookmark-load`](#bookmark-load) · [`:bookmark-move`](#bookmark-move) · [`:bookmarks-reload`](#bookmarks-reload) · [`:clear-keychain`](#clear-keychain) · [`:clear-messages`](#clear-messages) · [`:click-element`](#click-element) · [`:close`](#close) · [`:cmd-edit`](#cmd-edit) · [`:cmd-later`](#cmd-later) · [`:cmd-repeat`](#cmd-repeat) · [`:cmd-repeat-last`](#cmd-repeat-last) · [`:cmd-run-with-count`](#cmd-run-with-count) · [`:cmd-set-text`](#cmd-set-text) · [`:command-accept`](#command-accept) · [`:command-history-next`](#command-history-next) · [`:command-history-prev`](#command-history-prev) · [`:completion-item-del`](#completion-item-del) · [`:completion-item-focus`](#completion-item-focus) · [`:completion-item-yank`](#completion-item-yank) · [`:config-clear`](#config-clear) · [`:config-cycle`](#config-cycle) · [`:config-dict-add`](#config-dict-add) · [`:config-dict-remove`](#config-dict-remove) · [`:config-diff`](#config-diff) · [`:config-edit`](#config-edit) · [`:config-list-add`](#config-list-add) · [`:config-list-remove`](#config-list-remove) · [`:config-source`](#config-source) · [`:config-unset`](#config-unset) · [`:devtools`](#devtools) · [`:devtools-focus`](#devtools-focus) · [`:download`](#download) · [`:download-bar-toggle`](#download-bar-toggle) · [`:download-cancel`](#download-cancel) · [`:download-clear`](#download-clear) · [`:download-delete`](#download-delete) · [`:download-open`](#download-open) · [`:download-remove`](#download-remove) · [`:download-retry`](#download-retry) · [`:edit-text`](#edit-text) · [`:edit-url`](#edit-url) · [`:fake-key`](#fake-key) · [`:focus-input`](#focus-input) · [`:forward`](#forward) · [`:frame-focus`](#frame-focus) · [`:fullscreen`](#fullscreen) · [`:greasemonkey-reload`](#greasemonkey-reload) · [`:help`](#help) · [`:hint`](#hint) · [`:hint-follow`](#hint-follow) · [`:history`](#history) · [`:history-clear`](#history-clear) · [`:home`](#home) · [`:insert-text`](#insert-text) · [`:jseval`](#jseval) · [`:jump-mark`](#jump-mark) · [`:keys`](#keys) · [`:later`](#later) · [`:link-follow`](#link-follow) · [`:link-select`](#link-select) · [`:macro-record`](#macro-record) · [`:macro-run`](#macro-run) · [`:message-error`](#message-error) · [`:message-info`](#message-info) · [`:message-warning`](#message-warning) · [`:messages`](#messages) · [`:mode-enter`](#mode-enter) · [`:mode-leave`](#mode-leave) · [`:move-to-end-of-document`](#move-to-end-of-document) · [`:move-to-end-of-line`](#move-to-end-of-line) · [`:move-to-end-of-next-block`](#move-to-end-of-next-block) · [`:move-to-end-of-prev-block`](#move-to-end-of-prev-block) · [`:move-to-end-of-word`](#move-to-end-of-word) · [`:move-to-next-char`](#move-to-next-char) · [`:move-to-next-line`](#move-to-next-line) · [`:move-to-next-word`](#move-to-next-word) · [`:move-to-prev-char`](#move-to-prev-char) · [`:move-to-prev-line`](#move-to-prev-line) · [`:move-to-prev-word`](#move-to-prev-word) · [`:move-to-start-of-document`](#move-to-start-of-document) · [`:move-to-start-of-line`](#move-to-start-of-line) · [`:move-to-start-of-next-block`](#move-to-start-of-next-block) · [`:move-to-start-of-prev-block`](#move-to-start-of-prev-block) · [`:navigate`](#navigate) · [`:nop`](#nop) · [`:open`](#open) · [`:pane-break`](#pane-break) · [`:pane-close`](#pane-close) · [`:pane-focus`](#pane-focus) · [`:pane-fullscreen`](#pane-fullscreen) · [`:pane-layout`](#pane-layout) · [`:pane-masters`](#pane-masters) · [`:pane-move`](#pane-move) · [`:pane-new`](#pane-new) · [`:pane-promote`](#pane-promote) · [`:pane-ratio`](#pane-ratio) · [`:pane-rename`](#pane-rename) · [`:pane-reset`](#pane-reset) · [`:pane-zoom`](#pane-zoom) · [`:password-delete`](#password-delete) · [`:password-fill`](#password-fill) · [`:password-never`](#password-never) · [`:password-save`](#password-save) · [`:print`](#print) · [`:prompt-accept`](#prompt-accept) · [`:prompt-fileselect-external`](#prompt-fileselect-external) · [`:prompt-item-focus`](#prompt-item-focus) · [`:prompt-open-download`](#prompt-open-download) · [`:prompt-yank`](#prompt-yank) · [`:quickmark-add`](#quickmark-add) · [`:quickmark-del`](#quickmark-del) · [`:quickmark-load`](#quickmark-load) · [`:quickmark-save`](#quickmark-save) · [`:quickmarks-reload`](#quickmarks-reload) · [`:quit`](#quit) · [`:reload`](#reload) · [`:report`](#report) · [`:restart`](#restart) · [`:retention-forget`](#retention-forget) · [`:rl-backward-char`](#rl-backward-char) · [`:rl-backward-delete-char`](#rl-backward-delete-char) · [`:rl-backward-kill-word`](#rl-backward-kill-word) · [`:rl-backward-word`](#rl-backward-word) · [`:rl-beginning-of-line`](#rl-beginning-of-line) · [`:rl-delete-char`](#rl-delete-char) · [`:rl-end-of-line`](#rl-end-of-line) · [`:rl-filename-rubout`](#rl-filename-rubout) · [`:rl-forward-char`](#rl-forward-char) · [`:rl-forward-word`](#rl-forward-word) · [`:rl-kill-line`](#rl-kill-line) · [`:rl-kill-word`](#rl-kill-word) · [`:rl-rubout`](#rl-rubout) · [`:rl-unix-line-discard`](#rl-unix-line-discard) · [`:rl-yank`](#rl-yank) · [`:save`](#save) · [`:screenshot`](#screenshot) · [`:scroll`](#scroll) · [`:scroll-page`](#scroll-page) · [`:scroll-px`](#scroll-px) · [`:scroll-to-anchor`](#scroll-to-anchor) · [`:scroll-to-perc`](#scroll-to-perc) · [`:search`](#search) · [`:search-next`](#search-next) · [`:search-prev`](#search-prev) · [`:selection-drop`](#selection-drop) · [`:selection-follow`](#selection-follow) · [`:selection-reverse`](#selection-reverse) · [`:selection-toggle`](#selection-toggle) · [`:session-delete`](#session-delete) · [`:session-load`](#session-load) · [`:session-save`](#session-save) · [`:set`](#set) · [`:set-mark`](#set-mark) · [`:spawn`](#spawn) · [`:stop`](#stop) · [`:tab-clone`](#tab-clone) · [`:tab-close`](#tab-close) · [`:tab-discard`](#tab-discard) · [`:tab-focus`](#tab-focus) · [`:tab-give`](#tab-give) · [`:tab-merge`](#tab-merge) · [`:tab-move`](#tab-move) · [`:tab-mute`](#tab-mute) · [`:tab-next`](#tab-next) · [`:tab-only`](#tab-only) · [`:tab-pin`](#tab-pin) · [`:tab-prev`](#tab-prev) · [`:tab-rename`](#tab-rename) · [`:tab-select`](#tab-select) · [`:tab-take`](#tab-take) · [`:unbind`](#unbind) · [`:undo`](#undo) · [`:version`](#version) · [`:view-source`](#view-source) · [`:window-only`](#window-only) · [`:window-top-toggle`](#window-top-toggle) · [`:yank`](#yank) · [`:zoom`](#zoom) · [`:zoom-in`](#zoom-in) · [`:zoom-out`](#zoom-out)

## Commands

### :adblock-update

Update block lists for both the host- and the Brave ad blocker.

    :adblock-update

### :back

Go back in the history of the current tab.

    :back [-t] [-b] [-w] [-q] [index]

| Argument | Description |
|---|---|
| `-t`, `--tab` | Go back in a new tab. |
| `-b`, `--bg` | Go back in a background tab. |
| `-w`, `--window` | Go back in a new window. |
| `-q`, `--quiet` | Don't show an error if already at the beginning of history. |
| `index` | Which page to go back to, count takes precedence. |

Takes a count.

### :bind

Bind a key to a command.

    :bind [-m MODE] [-d] [key] [command]

| Argument | Description |
|---|---|
| `-m MODE`, `--mode MODE` | The mode to bind the key in (default: `normal`). See `:help bindings.commands` for the available modes. |
| `-d`, `--default` | If given, restore a default binding. |
| `key` | The keychain to bind. Examples of valid keychains are `gC`, `<Ctrl-X>` or `<Ctrl-C>a`. |
| `command` | The command to execute, with optional args. |

`;;` is part of the arguments, not a separator. `{url}`-style variables are passed on unreplaced.

### :bookmark-add

Save the current page as a bookmark, or a specific url; into a folder with --folder, or asked for with --ask-folder (`gM`, which moves a page already bookmarked).

    :bookmark-add [-t] [-f FOLDER] [-F] [url] [title]

| Argument | Description |
|---|---|
| `-t`, `--toggle` | remove the bookmark instead of raising an error if it already exists. |
| `-f FOLDER`, `--folder FOLDER` | **Ermine** · The folder to put the bookmark in (a path like `Work/Jira`), created if it does not exist. Without it, the top level. |
| `-F`, `--ask-folder` | **Ermine** · Ask for the folder, with the existing folders as completion. |
| `url` | url to save as a bookmark. If not given, use url of current page. |
| `title` | title of the new bookmark. |

### :bookmark-del

Delete a bookmark.

    :bookmark-del [-a] [url]

| Argument | Description |
|---|---|
| `-a`, `--all` | If given, delete all bookmarks. |
| `url` | The url of the bookmark to delete. If not given, use the current page's url. |

### :bookmark-folder-del

**Ermine** · Delete a bookmark folder; its bookmarks and subfolders move to its parent. Asks first when it is not empty.

    :bookmark-folder-del [-f] folder

| Argument | Description |
|---|---|
| `-f`, `--force` | Don't ask, even when the folder is not empty. |
| `folder` | The folder to delete. |

### :bookmark-folder-new

**Ermine** · Create an empty bookmark folder (a path like `Work/Jira`) to file bookmarks into.

    :bookmark-folder-new folder

| Argument | Description |
|---|---|
| `folder` | The folder to create. |

### :bookmark-folder-rename

**Ermine** · Rename or move a bookmark folder, with its subfolders.

    :bookmark-folder-rename old new

| Argument | Description |
|---|---|
| `old` | The folder, a path like `Work/Jira`. |
| `new` | Its new path. |

### :bookmark-import

**Ermine** · Import bookmarks with their folders; URLs already bookmarked are skipped.

    :bookmark-import format [path]

| Argument | Description |
|---|---|
| `format` | `chrome` (its Bookmarks JSON), `firefox-html` (the bookmark HTML every browser exports) or `qutebrowser` (its bookmarks/urls). One of `chrome`, `firefox-html`, `qutebrowser`. |
| `path` | The file. Without it, the default profile's file for `chrome` and `qutebrowser`. |

### :bookmark-jump

**Ermine** · Pick a bookmark by its key: a panel lists the folders and bookmarks of the top level, each with a label (its own key from `:bookmark-key`, else one made from `hints.chars`). Typing a label opens that bookmark at once (with Shift in a new tab) or shows that folder; Backspace goes up a level. Other characters, or `/` first, filter every bookmark below by title and URL, and a match's number picks it. Escape closes.

    :bookmark-jump [-t] [-b] [-w]

| Argument | Description |
|---|---|
| `-t`, `--tab` | Open the bookmark in a new tab. |
| `-b`, `--bg` | Open the bookmark in a new background tab. |
| `-w`, `--window` | Open the bookmark in a new window. |

### :bookmark-key

**Ermine** · Set the key `:bookmark-jump` opens a bookmark with: unique in its folder (no key there may start with another), lowercase, without spaces or `/`, up to 8 characters. Without a key, asks for one; an empty answer removes it, and a generated label takes its place.

    :bookmark-key [-u URL] [key]

| Argument | Description |
|---|---|
| `-u URL`, `--url URL` | The url of the bookmark. If not given, the current page's bookmark. |
| `key` | The key, such as `j` or `jr`. |

### :bookmark-list

Show all bookmarks/quickmarks (ermine://bookmarks, where folders are organized).

    :bookmark-list [-j] [-t] [-b] [-w]

| Argument | Description |
|---|---|
| `-j`, `--jump` | Jump to the "bookmarks" header. |
| `-t`, `--tab` | Open in a new tab. |
| `-b`, `--bg` | Open in a background tab. |
| `-w`, `--window` | Open in a new window. |

### :bookmark-load

Load a bookmark.

    :bookmark-load [-t] [-b] [-w] [-d] url

| Argument | Description |
|---|---|
| `-t`, `--tab` | Load the bookmark in a new tab. |
| `-b`, `--bg` | Load the bookmark in a new background tab. |
| `-w`, `--window` | Load the bookmark in a new window. |
| `-d`, `--delete` | Whether to delete the bookmark afterwards. |
| `url` | The url of the bookmark to load. |

### :bookmark-move

**Ermine** · Move a bookmark into another folder; asks for the folder when none is given.

    :bookmark-move url [folder]

| Argument | Description |
|---|---|
| `url` | The url of the bookmark. |
| `folder` | The folder to move it to (`/` for the top level), created if it does not exist. Without it, a prompt asks, listing the folders. |

### :bookmarks-reload

Reload bookmarks from disk.

    :bookmarks-reload

### :clear-keychain

Clear the currently entered key chain.

    :clear-keychain

### :clear-messages

Clear all message notifications.

    :clear-messages

### :click-element

Click the element matching the given filter.

    :click-element [-t] [-f] [-s] filter [value]

| Argument | Description |
|---|---|
| `-t`, `--target` | How to open the clicked element (normal/tab/tab-bg/window). |
| `-f`, `--force-event` | Force generating a fake click event. |
| `-s`, `--select-first` | Select first matching element if there are multiple. |
| `filter` | How to filter the elements. |
| `value` | The value to filter for. Optional for 'focused' filter. |

### :close

Close the current window.

    :close

### :cmd-edit

Open an editor to modify the current command.

    :cmd-edit [-r]

| Argument | Description |
|---|---|
| `-r`, `--run` | Run the command if the editor exits successfully. |

### :cmd-later

Execute a command after some time.

    :cmd-later duration command

| Argument | Description |
|---|---|
| `duration` | Duration to wait in format XhYmZs or a number for milliseconds. |
| `command` | The command to run, with optional args. |

### :cmd-repeat

Repeat a given command.

    :cmd-repeat times command

| Argument | Description |
|---|---|
| `times` | How many times to repeat. |
| `command` | The command to run, with optional args. |

Takes a count.

### :cmd-repeat-last

Repeat the last executed command.

    :cmd-repeat-last

Takes a count.

### :cmd-run-with-count

Run a command with the given count.

    :cmd-run-with-count count-arg command

| Argument | Description |
|---|---|
| `count-arg` | The count to pass to the command. |
| `command` | The command to run, with optional args. |

Takes a count.

### :cmd-set-text

Preset the statusbar to some text.

    :cmd-set-text [-s] [-a] [-r] text

| Argument | Description |
|---|---|
| `-s`, `--space` | If given, a space is added to the end. |
| `-a`, `--append` | If given, the text is appended to the current text. |
| `-r`, `--run-on-count` | If given with a count, the command is run with the given count rather than setting the command text. |
| `text` | The commandline to set. |

Takes a count.

### :command-accept

Execute the command currently in the commandline.

    :command-accept [-r]

| Argument | Description |
|---|---|
| `-r`, `--rapid` | Run the command without closing or clearing the command bar. |

Modes: `command`.

### :command-history-next

Go forward in the commandline history.

    :command-history-next

Modes: `command`.

### :command-history-prev

Go back in the commandline history.

    :command-history-prev

Modes: `command`.

### :completion-item-del

Delete the current completion item.

    :completion-item-del

Modes: `command`.

### :completion-item-focus

Shift the focus of the completion menu to another item.

    :completion-item-focus [-H] which

| Argument | Description |
|---|---|
| `-H`, `--history` | Navigate through command history if no text was typed. |
| `which` | 'next', 'prev', 'next-category', 'prev-category', |

Modes: `command`.

### :completion-item-yank

Yank the current completion item into the clipboard.

    :completion-item-yank [-s]

| Argument | Description |
|---|---|
| `-s`, `--sel` | Use the primary selection instead of the clipboard. |

Modes: `command`.

### :config-clear

Set all settings back to their default.

    :config-clear [-s]

| Argument | Description |
|---|---|
| `-s`, `--save` | If given, all configuration in autoconfig.toml is also removed. |

### :config-cycle

Cycle an option between multiple values.

    :config-cycle [-u PATTERN] [-t] [-p] option [values ...]

| Argument | Description |
|---|---|
| `-u PATTERN`, `--pattern PATTERN` | The link:configuring{outfilesuffix}#patterns[URL pattern] to use. |
| `-t`, `--temp` | Set value temporarily until Ermine is closed. |
| `-p`, `--print` | Print the value after setting. |
| `option` | The name of the option. |
| `values` | The values to cycle through. |

### :config-dict-add

Add a key/value pair to a dictionary option.

    :config-dict-add [-t] [-r] option key value

| Argument | Description |
|---|---|
| `-t`, `--temp` | Add value temporarily until Ermine is closed. |
| `-r`, `--replace` | Replace existing values. By default, existing values are not overwritten. |
| `option` | The name of the option. |
| `key` | The key to use. |
| `value` | The value to place in the dictionary. |

### :config-dict-remove

Remove a key from a dict.

    :config-dict-remove [-t] option key

| Argument | Description |
|---|---|
| `-t`, `--temp` | Remove value temporarily until Ermine is closed. |
| `option` | The name of the option. |
| `key` | The key to remove from the dict. |

### :config-diff

Show all customized options.

    :config-diff [-i]

| Argument | Description |
|---|---|
| `-i`, `--include-hidden` | Also include internal Ermine settings. |

### :config-edit

Open the config.toml file in the editor.

    :config-edit [-n]

| Argument | Description |
|---|---|
| `-n`, `--no-source` | Don't re-source the config file after editing. |

### :config-list-add

Append a value to a config option that is a list.

    :config-list-add [-t] option value

| Argument | Description |
|---|---|
| `-t`, `--temp` | Add value temporarily until Ermine is closed. |
| `option` | The name of the option. |
| `value` | The value to append to the end of the list. |

### :config-list-remove

Remove a value from a list.

    :config-list-remove [-t] option value

| Argument | Description |
|---|---|
| `-t`, `--temp` | Remove value temporarily until Ermine is closed. |
| `option` | The name of the option. |
| `value` | The value to remove from the list. |

### :config-source

Read a config file.

    :config-source [-c] [filename]

| Argument | Description |
|---|---|
| `-c`, `--clear` | Clear current settings first. |
| `filename` | The file to load. If not given, loads the default config.toml. |

### :config-unset

Unset an option.

    :config-unset [-u PATTERN] [-t] option

| Argument | Description |
|---|---|
| `-u PATTERN`, `--pattern PATTERN` | The link:configuring{outfilesuffix}#patterns[URL pattern] to use. |
| `-t`, `--temp` | Set value temporarily until Ermine is closed. |
| `option` | The name of the option. |

### :devtools

Toggle the developer tools (web inspector).

    :devtools [position]

| Argument | Description |
|---|---|
| `position` | Where to open the devtools (right/left/top/bottom/window). |

### :devtools-focus

Toggle focus between the devtools/tab.

    :devtools-focus

### :download

Download a given URL, or current page if no URL given.

    :download [-m] [-d DEST] [url]

| Argument | Description |
|---|---|
| `-m`, `--mhtml` | Download the current page and all assets as mhtml file. |
| `-d DEST`, `--dest DEST` | The file path to write the download to, or not given to ask. |
| `url` | The URL to download. If not given, download the current page. |

### :download-bar-toggle

**Ermine** · Hide the downloads bar, or show the running downloads' rows again; hidden downloads go on in the background and the statusbar counts them.

    :download-bar-toggle [-h]

| Argument | Description |
|---|---|
| `-h`, `--hide` | Only hide: does nothing while the bar is hidden (Escape in normal mode). |

### :download-cancel

Cancel the last/[count]th download.

    :download-cancel [-a]

| Argument | Description |
|---|---|
| `-a`, `--all` | Cancel all running downloads |

Takes a count.

### :download-clear

Remove all finished downloads from the list.

    :download-clear

### :download-delete

Delete the last/[count]th download from disk.

    :download-delete

Takes a count.

### :download-open

Open the last/[count]th download.

    :download-open [-d] [cmdline]

| Argument | Description |
|---|---|
| `-d`, `--dir` | Whether to open the file's directory instead. |
| `cmdline` | The command which should be used to open the file. A `{}` is expanded to the temporary file name. If no `{}` is |

Takes a count.

### :download-remove

Remove the last/[count]th download from the list.

    :download-remove [-a]

| Argument | Description |
|---|---|
| `-a`, `--all` | Remove all finished downloads. |

Takes a count.

### :download-retry

Retry the first failed/[count]th download.

    :download-retry

Takes a count.

### :edit-text

Open an external editor with the currently selected form field.

    :edit-text

### :edit-url

Navigate to a url formed in an external editor.

    :edit-url [-b] [-t] [-w] [-p] [-r] [url]

| Argument | Description |
|---|---|
| `-b`, `--bg` | Open in a new background tab. |
| `-t`, `--tab` | Open in a new tab. |
| `-w`, `--window` | Open in a new window. |
| `-p`, `--private` | Open in a new private tab (with `--window`: in a new window). |
| `-r`, `--related` | If opening a new tab, position the tab as related to the current one (like clicking on a link). |
| `url` | URL to edit; defaults to the current page url. |

### :fake-key

Send a fake keypress or key string to the website or Ermine.

    :fake-key [-g] keystring

| Argument | Description |
|---|---|
| `-g`, `--global` | If given, the keys are sent to the Ermine UI. |
| `keystring` | The keystring to send. |

### :focus-input

**Ermine** · Focus the first text field of the topmost open dialog, popover, menu or dropdown (else of the page) and enter insert mode.

    :focus-input

### :forward

Go forward in the history of the current tab.

    :forward [-t] [-b] [-w] [-q] [index]

| Argument | Description |
|---|---|
| `-t`, `--tab` | Go forward in a new tab. |
| `-b`, `--bg` | Go forward in a background tab. |
| `-w`, `--window` | Go forward in a new window. |
| `-q`, `--quiet` | Don't show an error if already at the end of history. |
| `index` | Which page to go forward to, count takes precedence. |

Takes a count.

### :frame-focus

**Ermine** · Move the keyboard focus into the next or previous frame on screen (frames of other sites and nested frames included, in document order; past the last back to the page) or back to the page's own document; scrolling, gi, gI, insert-text and yank selection then act in that frame.

    :frame-focus [which]

| Argument | Description |
|---|---|
| `which` | next (the default), prev, or main: the page's own document. One of `next`, `prev`, `main`. |

Takes a count.

### :fullscreen

Toggle fullscreen mode.

    :fullscreen [-l] [-e]

| Argument | Description |
|---|---|
| `-l`, `--leave` | Only leave fullscreen if it was entered by the page. |
| `-e`, `--enter` | Activate fullscreen and do not toggle if it is already active. |

### :greasemonkey-reload

Re-read Greasemonkey scripts from disk.

    :greasemonkey-reload [-f] [-q]

| Argument | Description |
|---|---|
| `-f`, `--force` | For any scripts that have required dependencies, re-download them. |
| `-q`, `--quiet` | Suppress message after loading scripts. |

### :help

Show help about a command or setting.

    :help [-t] [-b] [-w] [topic]

| Argument | Description |
|---|---|
| `-t`, `--tab` | Open in a new tab. |
| `-b`, `--bg` | Open in a background tab. |
| `-w`, `--window` | Open in a new window. |
| `topic` | The topic to show help for. |

### :hint

Start hinting: label the links (or other elements) to follow, open or copy one by typing its label.

    :hint [-m MODE] [-a] [-r] [-f] [group] [target] [args ...]

| Argument | Description |
|---|---|
| `-m MODE`, `--mode MODE` | The hinting mode to use. |
| `-a`, `--add-history` | Whether to add the spawned or yanked link to the browsing history. |
| `-r`, `--rapid` | Whether to do rapid hinting. With rapid hinting, the hint mode isn't left after a hint is followed, so you can easily |
| `-f`, `--first` | Click the first hinted element without prompting. |
| `group` | The element types to hint: a `hints.selectors` group; `text` (Ermine) hints blocks of text when `hints.selectors` does not define it. |
| `target` | What to do with the selected element. Ermine adds `pane` (open the link in a new pane) and `caret` (put the caret at the start of its text and enter caret mode). |
| `args` | Arguments for spawn/userscript/run/fill. |

### :hint-follow

Follow a hint.

    :hint-follow [-s] [keystring]

| Argument | Description |
|---|---|
| `-s`, `--select` | Only select the given hint, don't necessarily follow it. |
| `keystring` | The hint to follow. |

Modes: `hint`.

### :history

Show browsing history.

    :history [-t] [-b] [-w]

| Argument | Description |
|---|---|
| `-t`, `--tab` | Open in a new tab. |
| `-b`, `--bg` | Open in a background tab. |
| `-w`, `--window` | Open in a new window. |

### :history-clear

Clear all browsing history.

    :history-clear [-f]

| Argument | Description |
|---|---|
| `-f`, `--force` | Don't ask for confirmation. |

### :home

Open main startpage in current tab.

    :home

### :insert-text

Insert text at cursor position.

    :insert-text text

| Argument | Description |
|---|---|
| `text` | The text to insert. |

### :jseval

Evaluate a JavaScript string.

    :jseval [-f] [-u] [-q] [-w] js-code

| Argument | Description |
|---|---|
| `-f`, `--file` | Interpret js-code as a path to a file. If the path is relative, the file is searched in a js/ subdir |
| `-u`, `--url` | Interpret js-code as a `javascript:...` URL. |
| `-q`, `--quiet` | Don't show resulting JS object. |
| `-w`, `--world` | Ignored on QtWebKit. On QtWebEngine, a world ID or name to run the snippet in. Predefined world names are: |
| `js-code` | The string/file to evaluate. |

`;;` is part of the arguments, not a separator.

### :jump-mark

Jump to the mark named by `key`.

    :jump-mark key

| Argument | Description |
|---|---|
| `key` | mark identifier; capital indicates a global mark |

### :keys

**Ermine** · Show every key binding in a searchable list; type to filter, Enter runs the selected binding's command.

    :keys [key]

| Argument | Description |
|---|---|
| `key` | A key sequence to run the binding of. |

### :later

Execute a command after some time.

    :later duration command

| Argument | Description |
|---|---|
| `duration` | Duration in milliseconds. |
| `command` | The command to run, with optional args. |

### :link-follow

**Ermine** · Follow the highlighted link (`link-select`): click it as `f` does, or focus it and enter insert mode if it is a text field. Nothing without a highlight.

    :link-follow

### :link-select

**Ermine** · Highlight the next or previous link or control of the page (the elements `f` labels, without images and frames, in document order; hidden and disabled ones skipped) and scroll it into view. Without a highlight on screen it starts at the first one in or below the viewport (next) or the last one in or above it (prev); at the last or first one it stays. Escape removes the highlight.

    :link-select [which]

| Argument | Description |
|---|---|
| `which` | next (the default) or prev. One of `next`, `prev`. |

Takes a count.

### :macro-record

Start or stop recording a macro.

    :macro-record [register]

| Argument | Description |
|---|---|
| `register` | Which register to store the macro in. |

### :macro-run

Run a recorded macro.

    :macro-run [register]

| Argument | Description |
|---|---|
| `register` | Which macro to run. |

Takes a count.

### :message-error

Show an error message in the statusbar.

    :message-error [-r] text

| Argument | Description |
|---|---|
| `-r`, `--rich` | Render the given text as https://doc.qt.io/qt-6/richtext-html-subset.html[Qt Rich Text]. |
| `text` | The text to show. |

### :message-info

Show an info message in the statusbar.

    :message-info [-r] text

| Argument | Description |
|---|---|
| `-r`, `--rich` | Render the given text as https://doc.qt.io/qt-6/richtext-html-subset.html[Qt Rich Text]. |
| `text` | The text to show. |

Takes a count.

### :message-warning

Show a warning message in the statusbar.

    :message-warning [-r] text

| Argument | Description |
|---|---|
| `-r`, `--rich` | Render the given text as https://doc.qt.io/qt-6/richtext-html-subset.html[Qt Rich Text]. |
| `text` | The text to show. |

### :messages

Show a log of past messages.

    :messages [-p] [-t] [-b] [-w] [-f] [level]

| Argument | Description |
|---|---|
| `-p`, `--plain` | Whether to show plaintext (as opposed to html). |
| `-t`, `--tab` | Open in a new tab. |
| `-b`, `--bg` | Open in a background tab. |
| `-w`, `--window` | Open in a new window. |
| `-f`, `--logfilter` | A comma-separated filter string of logging categories. If the filter string starts with an exclamation mark, it |
| `level` | Include messages with `level` or higher severity. Valid values: vdebug, debug, info, warning, error, critical. |

### :mode-enter

Enter a key mode (caret: select text to copy; insert: type into the page; passthrough: every key to the page).

    :mode-enter mode

| Argument | Description |
|---|---|
| `mode` | The mode to enter. See `:help bindings.commands` for the available modes, but note that hint/command/yesno/prompt mode |

### :mode-leave

Leave the mode we're currently in.

    :mode-leave

Modes: `hint`, `command`, `yesno`, `prompt`, `insert`, `passthrough`, `caret`, `set_mark`, `jump_mark`, `record_macro`, `run_macro`.

### :move-to-end-of-document

Move the cursor or selection to the end of the document.

    :move-to-end-of-document

Modes: `caret`.

### :move-to-end-of-line

Move the cursor or selection to the end of line.

    :move-to-end-of-line

Modes: `caret`.

### :move-to-end-of-next-block

Move the cursor or selection to the end of next block.

    :move-to-end-of-next-block

Takes a count. Modes: `caret`.

### :move-to-end-of-prev-block

Move the cursor or selection to the end of previous block.

    :move-to-end-of-prev-block

Takes a count. Modes: `caret`.

### :move-to-end-of-word

Move the cursor or selection to the end of the word.

    :move-to-end-of-word

Takes a count. Modes: `caret`.

### :move-to-next-char

Move the cursor or selection to the next char.

    :move-to-next-char

Takes a count. Modes: `caret`.

### :move-to-next-line

Move the cursor or selection to the next line.

    :move-to-next-line

Takes a count. Modes: `caret`.

### :move-to-next-word

Move the cursor or selection to the next word.

    :move-to-next-word

Takes a count. Modes: `caret`.

### :move-to-prev-char

Move the cursor or selection to the previous char.

    :move-to-prev-char

Takes a count. Modes: `caret`.

### :move-to-prev-line

Move the cursor or selection to the prev line.

    :move-to-prev-line

Takes a count. Modes: `caret`.

### :move-to-prev-word

Move the cursor or selection to the previous word.

    :move-to-prev-word

Takes a count. Modes: `caret`.

### :move-to-start-of-document

Move the cursor or selection to the start of the document.

    :move-to-start-of-document

Modes: `caret`.

### :move-to-start-of-line

Move the cursor or selection to the start of the line.

    :move-to-start-of-line

Modes: `caret`.

### :move-to-start-of-next-block

Move the cursor or selection to the start of next block.

    :move-to-start-of-next-block

Takes a count. Modes: `caret`.

### :move-to-start-of-prev-block

Move the cursor or selection to the start of previous block.

    :move-to-start-of-prev-block

Takes a count. Modes: `caret`.

### :navigate

Open typical prev/next links or navigate using the URL path.

    :navigate [-t] [-b] [-w] where

| Argument | Description |
|---|---|
| `-t`, `--tab` | Open in a new tab. |
| `-b`, `--bg` | Open in a background tab. |
| `-w`, `--window` | Open in a new window. |
| `where` | What to open. |

Takes a count.

### :nop

Do nothing.

    :nop

### :open

Open a URL in the current/[count]th tab.

    :open [-r] [-b] [-t] [-w] [-s] [-p] [-P] [url]

| Argument | Description |
|---|---|
| `-r`, `--related` | If opening a new tab, position the tab as related to the current one (like clicking on a link). |
| `-b`, `--bg` | Open in a new background tab. |
| `-t`, `--tab` | Open in a new tab. |
| `-w`, `--window` | Open in a new window. |
| `-s`, `--secure` | Force HTTPS. |
| `-p`, `--private` | Open in a new private tab (with `--window`: in a new window). |
| `-P`, `--pane` | **Ermine** · Open in a new pane of the current tab. |
| `url` | The URL to open. |

Takes a count.

### :pane-break

**Ermine** · Move the focused pane into a new tab right after the current one.

    :pane-break

### :pane-close

**Ermine** · Close the focused pane; closing the last pane closes the tab.

    :pane-close [-f]

| Argument | Description |
|---|---|
| `-f`, `--force` | Close the tab even if it is pinned (when this is its last pane). |

### :pane-focus

**Ermine** · Focus another pane of the current tab: left, right, up, down, next (default), prev or master.

    :pane-focus [which]

| Argument | Description |
|---|---|
| `which` | left, right, up, down, next, prev or master. One of `left`, `right`, `up`, `down`, `next`, `prev`, `master`. |

Takes a count.

### :pane-fullscreen

**Ermine** · Show the focused pane alone on the whole screen, without the bars; again to go back.

    :pane-fullscreen

### :pane-layout

**Ermine** · Set how the current tab shows its panes.

    :pane-layout layout

| Argument | Description |
|---|---|
| `layout` | tile, monocle or toggle. One of `tile`, `monocle`, `toggle`. |

### :pane-masters

**Ermine** · Set how many panes share the master column of the current tab (dwm's nmaster): a number, + or -.

    :pane-masters [count]

| Argument | Description |
|---|---|
| `count` | A number, + or - (with a count prefix: the step). |

Takes a count.

### :pane-move

**Ermine** · Move the focused pane to the bottom of another tab's stack; asks which tab without an index.

    :pane-move [index]

| Argument | Description |
|---|---|
| `index` | The 1-based tab index, or `new` for a new tab (the same as pane-break). |

Takes a count.

### :pane-new

**Ermine** · Open a pane in the current tab (at `url.default_page` without URL) and focus it; `panes.new_position` says where.

    :pane-new [url]

| Argument | Description |
|---|---|
| `url` | The URL to open. |

### :pane-promote

**Ermine** · Swap the focused pane with the master (dwm's zoom); the master swaps with the next pane.

    :pane-promote

### :pane-ratio

**Ermine** · Set the master column's share of the current tab's width: a number, + or -.

    :pane-ratio [ratio]

| Argument | Description |
|---|---|
| `ratio` | 0.1 to 0.9, + or - (steps of 0.05; a count multiplies the step). |

Takes a count.

### :pane-rename

**Ermine** · Name the focused pane; asks without a name, an empty name clears it.

    :pane-rename [name]

| Argument | Description |
|---|---|
| `name` | The new name. |

### :pane-reset

**Ermine** · Put the current tab's layout back to the default (panes.layout, panes.ratio, panes.masters).

    :pane-reset

### :pane-zoom

**Ermine** · Show the focused pane alone (monocle) or all panes again (tile).

    :pane-zoom

### :password-delete

**Ermine** · Delete a saved login from the secret store. Without arguments, asks which login of the current page's origin.

    :password-delete [origin] [username]

| Argument | Description |
|---|---|
| `origin` | The login's origin (`https://example.com`, `http://localhost:8080`). |
| `username` | The login's username; may be left out when the origin has one login. |

### :password-fill

**Ermine** · Fill the login form of the focused frame (else the page's first) with a saved login of that frame's exact origin; with several, asks which. Never runs by itself: a page gets a password only when you ask.

    :password-fill [-u]

| Argument | Description |
|---|---|
| `-u`, `--username-only` | Fill the username only. |

### :password-never

**Ermine** · Never offer to save a login on a site (the current page's origin, or ORIGIN), as `N` at the save prompt does; with --remove, offer again.

    :password-never [-r] [origin]

| Argument | Description |
|---|---|
| `origin` | The site's origin. |
| `-r`, `--remove` | Take the site off the never list. |

### :password-save

**Ermine** · Save the login in the focused frame's form (else the page's first) now, asking first as after a sign-in; also where `passwords.save` is false or the site is on the never list.

    :password-save

### :print

Print the current/[count]th tab.

    :print [-p] [-f]

| Argument | Description |
|---|---|
| `-p`, `--preview` | Show preview instead of printing. |
| `-f`, `--pdf` | The file path to write the PDF to. |

Takes a count.

### :prompt-accept

Accept the current prompt.

    :prompt-accept [-s] [value]

| Argument | Description |
|---|---|
| `-s`, `--save` | Save the value to the config. |
| `value` | If given, uses this value instead of the entered one. For boolean prompts, "yes"/"no" are accepted as value. |

Modes: `prompt`, `yesno`.

### :prompt-fileselect-external

Choose a location using a configured external picker.

    :prompt-fileselect-external

Modes: `prompt`.

### :prompt-item-focus

Shift the focus of the prompt file completion menu to another item.

    :prompt-item-focus which

| Argument | Description |
|---|---|
| `which` | 'next', 'prev' |

Modes: `prompt`.

### :prompt-open-download

Immediately open a download.

    :prompt-open-download [-p] [cmdline]

| Argument | Description |
|---|---|
| `-p`, `--pdfjs` | Show the download in a new tab, in Chromium's PDF viewer (Ermine has no PDF.js). |
| `cmdline` | The command which should be used to open the file. A `{}` is expanded to the temporary file name. If no `{}` is |

Modes: `prompt`.

### :prompt-yank

Yank URL to clipboard or primary selection.

    :prompt-yank [-s]

| Argument | Description |
|---|---|
| `-s`, `--sel` | Use the primary selection instead of the clipboard. |

Modes: `prompt`.

### :quickmark-add

Add a new quickmark.

    :quickmark-add url name

| Argument | Description |
|---|---|
| `url` | The url to add as quickmark. |
| `name` | The name for the new quickmark. |

### :quickmark-del

Delete a quickmark.

    :quickmark-del [-a] [name]

| Argument | Description |
|---|---|
| `-a`, `--all` | Delete all quickmarks. |
| `name` | The name of the quickmark to delete. If not given, delete the quickmark for the current page (choosing one arbitrarily |

### :quickmark-load

Load a quickmark.

    :quickmark-load [-t] [-b] [-w] name

| Argument | Description |
|---|---|
| `-t`, `--tab` | Load the quickmark in a new tab. |
| `-b`, `--bg` | Load the quickmark in a new background tab. |
| `-w`, `--window` | Load the quickmark in a new window. |
| `name` | The name of the quickmark to load. |

### :quickmark-save

Save the current page as a quickmark.

    :quickmark-save

### :quickmarks-reload

Reload quickmarks from disk.

    :quickmarks-reload

### :quit

Quit Ermine.

    :quit [-s] [session]

| Argument | Description |
|---|---|
| `-s`, `--save` | When given, save the open windows even if auto_save.session is turned off. |
| `session` | The name of the session to save. |

### :reload

Reload the current/[count]th tab.

    :reload [-f]

| Argument | Description |
|---|---|
| `-f`, `--force` | Bypass the page cache. |

Takes a count.

### :report

Report a bug in Ermine.

    :report [info] [contact]

| Argument | Description |
|---|---|
| `info` | Information about the bug report. If given, no report dialog shows up. |
| `contact` | Contact information for the report. |

### :restart

Restart Ermine while keeping existing tabs open.

    :restart

### :retention-forget

**Ermine** · Forget a site's cookies, site storage and history now, as Ermine does `content.retention.forget_after` minutes after its last page closed. Without a domain, every site that is neither kept (`content.retention.keep`) nor open.

    :retention-forget [domain]

| Argument | Description |
|---|---|
| `domain` | The site to forget (a host stands for its registrable domain: `mail.example.com` forgets `example.com`); hosts on the keep list are spared. Forgotten even while a page of it is open. |

### :rl-backward-char

Move back a character.

    :rl-backward-char

### :rl-backward-delete-char

Delete the character before the cursor.

    :rl-backward-delete-char

### :rl-backward-kill-word

Remove chars from the cursor to the beginning of the word.

    :rl-backward-kill-word

### :rl-backward-word

Move back to the start of the current or previous word.

    :rl-backward-word

### :rl-beginning-of-line

Move to the start of the line.

    :rl-beginning-of-line

### :rl-delete-char

Delete the character after the cursor.

    :rl-delete-char

### :rl-end-of-line

Move to the end of the line.

    :rl-end-of-line

### :rl-filename-rubout

Delete backwards using the OS path separator as boundary.

    :rl-filename-rubout

### :rl-forward-char

Move forward a character.

    :rl-forward-char

### :rl-forward-word

Move forward to the end of the next word.

    :rl-forward-word

### :rl-kill-line

Remove chars from the cursor to the end of the line.

    :rl-kill-line

### :rl-kill-word

Remove chars from the cursor to the end of the current word.

    :rl-kill-word

### :rl-rubout

Delete backwards using the given characters as boundaries.

    :rl-rubout delim

| Argument | Description |
|---|---|
| `delim` | A string of characters (or a single character) until which text will be deleted. |

### :rl-unix-line-discard

Remove chars backward from the cursor to the beginning of the line.

    :rl-unix-line-discard

### :rl-yank

Paste the most recently deleted text.

    :rl-yank

### :save

Save configs and state.

    :save [what ...]

| Argument | Description |
|---|---|
| `what` | What to save (`config`/`key-config`/`cookies`/...). If not given, everything is saved. |

### :screenshot

Take a screenshot of the currently shown part of the page.

    :screenshot [-r] [-f] filename

| Argument | Description |
|---|---|
| `-r`, `--rect` | The rectangle to save, as a string like WxH+X+Y. |
| `-f`, `--force` | Overwrite existing files. |
| `filename` | The file to save the screenshot to (~ gets expanded). |

### :scroll

Scroll the current tab in the given direction.

    :scroll direction

| Argument | Description |
|---|---|
| `direction` | In which direction to scroll (up/down/left/right/top/bottom). |

Takes a count.

### :scroll-page

Scroll the frame page-wise.

    :scroll-page [-t] [-b] x y

| Argument | Description |
|---|---|
| `-t`, `--top-navigate` | :navigate action (prev, decrement) to run when scrolling up at the top of the page. |
| `-b`, `--bottom-navigate` | :navigate action (next, increment) to run when scrolling down at the bottom of the page. |
| `x` | How many pages to scroll to the right. |
| `y` | How many pages to scroll down. |

Takes a count.

### :scroll-px

Scroll the current tab by 'count * dx/dy' pixels.

    :scroll-px dx dy

| Argument | Description |
|---|---|
| `dx` | How much to scroll in x-direction. |
| `dy` | How much to scroll in y-direction. |

Takes a count.

### :scroll-to-anchor

Scroll to the given anchor in the document.

    :scroll-to-anchor name

| Argument | Description |
|---|---|
| `name` | The anchor to scroll to. |

### :scroll-to-perc

Scroll to a specific percentage of the page.

    :scroll-to-perc [-x] [perc]

| Argument | Description |
|---|---|
| `-x`, `--horizontal` | Scroll horizontally instead of vertically. |
| `perc` | Percentage to scroll. |

Takes a count.

### :search

Search for (find) a text on the current page. With no text, clear results.

    :search [-r] [text]

| Argument | Description |
|---|---|
| `-r`, `--reverse` | Reverse search direction. |
| `text` | The text to search for. |

### :search-next

Continue the search to the ([count]th) next term (find next).

    :search-next

Takes a count.

### :search-prev

Continue the search to the ([count]th) previous term (find previous).

    :search-prev

Takes a count.

### :selection-drop

Drop selection and keep selection mode enabled.

    :selection-drop

Modes: `caret`.

### :selection-follow

Follow the selected text.

    :selection-follow [-t]

| Argument | Description |
|---|---|
| `-t`, `--tab` | Load the selected link in a new tab. |

### :selection-reverse

Swap the stationary and moving end of the current selection.

    :selection-reverse

Modes: `caret`.

### :selection-toggle

Toggle caret selection mode.

    :selection-toggle [-l] [-o]

| Argument | Description |
|---|---|
| `-l`, `--line` | Enables line-selection. |
| `-o`, `--on` | **Ermine** · Only start selecting: does nothing while a selection is being made. |

Modes: `caret`.

### :session-delete

Delete a session.

    :session-delete [-f] name

| Argument | Description |
|---|---|
| `-f`, `--force` | Force deleting internal sessions (starting with an underline). |
| `name` | The name of the session. |

### :session-load

Load a session.

    :session-load [-c] [-t] [-f] [-d] name

| Argument | Description |
|---|---|
| `-c`, `--clear` | Close all existing windows. |
| `-t`, `--temp` | Don't set the current session for :session-save. |
| `-f`, `--force` | Force loading internal sessions (starting with an underline). |
| `-d`, `--delete` | Delete the saved session once it has loaded. |
| `name` | The name of the session. |

### :session-save

Save a session.

    :session-save [-c] [-q] [-f] [-o] [-p] [-n] [name]

| Argument | Description |
|---|---|
| `-c`, `--current` | Save the current session instead of the default. |
| `-q`, `--quiet` | Don't show confirmation message. |
| `-f`, `--force` | Force saving internal sessions (starting with an underline). |
| `-o`, `--only-active-window` | Saves only tabs of the currently active window. |
| `-p`, `--with-private` | Ignored: private tabs are never saved. |
| `-n`, `--no-history` | Don't store tab history. |
| `name` | The name of the session. If not given, the session configured in session.default_name is saved. |

### :set

Set an option.

    :set [-t] [-p] [-u PATTERN] [option] [value]

| Argument | Description |
|---|---|
| `-t`, `--temp` | Set value temporarily until Ermine is closed. |
| `-p`, `--print` | Print the value after setting. |
| `-u PATTERN`, `--pattern PATTERN` | The link:configuring{outfilesuffix}#patterns[URL pattern] to use. |
| `option` | The name of the option. |
| `value` | The value to set. |

### :set-mark

Set a mark at the current scroll position in the current tab.

    :set-mark key

| Argument | Description |
|---|---|
| `key` | mark identifier; capital indicates a global mark |

### :spawn

Spawn an external command.

    :spawn [-u] [-v] [-o] [-m] [-d] cmdline

| Argument | Description |
|---|---|
| `-u`, `--userscript` | Run the command as a userscript. You can use an absolute path, or store the userscript in one of those |
| `-v`, `--verbose` | Show notifications when the command started/exited. |
| `-o`, `--output` | Show the output in a new tab. |
| `-m`, `--output-messages` | Show the output as messages. |
| `-d`, `--detach` | Detach the command from Ermine so that it continues running when Ermine quits. |
| `cmdline` | The commandline to execute. |

Takes a count. `{url}`-style variables are passed on unreplaced.

### :stop

Stop loading in the current/[count]th tab.

    :stop

Takes a count.

### :tab-clone

Duplicate the current tab.

    :tab-clone [-b] [-w] [-p]

| Argument | Description |
|---|---|
| `-b`, `--bg` | Open in a background tab. |
| `-w`, `--window` | Open in a new window. |
| `-p`, `--private` | Open the copy as a private tab. |

### :tab-close

Close the current/[count]th tab.

    :tab-close [-p] [-n] [-o] [-f]

| Argument | Description |
|---|---|
| `-p`, `--prev` | Force selecting the tab before the current tab. |
| `-n`, `--next` | Force selecting the tab after the current tab. |
| `-o`, `--opposite` | Force selecting the tab in the opposite direction of what's configured in 'tabs.select_on_remove'. |
| `-f`, `--force` | Avoid confirmation for pinned tabs. |

Takes a count.

### :tab-discard

**Ermine** · Discard a background tab now: its pages close and give their memory back, and selecting the tab loads them again. Without an index, the least recently used tab the discard rules allow.

    :tab-discard [-a] [index]

| Argument | Description |
|---|---|
| `index` | The 1-based tab index (count takes precedence); discarded even if the rules would keep it, unless it is the current tab. |
| `-a`, `--all` | Every background tab the discard rules allow. |

Takes a count.

### :tab-focus

Select the tab given as argument/[count].

    :tab-focus [-n] [index]

| Argument | Description |
|---|---|
| `-n`, `--no-last` | Whether to avoid focusing last tab if already focused. |
| `index` | The tab index to focus, starting with 1. The special value `last` focuses the last focused tab (regardless of count), |

Takes a count.

### :tab-give

Give the current tab to a new or existing window if win_id given.

    :tab-give [-k] [-p] [win-id]

| Argument | Description |
|---|---|
| `-k`, `--keep` | If given, keep the old tab around. |
| `-p`, `--private` | Make the tab a private tab where it goes. |
| `win-id` | The window ID of the window to give the current tab to. |

Takes a count.

### :tab-merge

**Ermine** · Bring every pane of another tab into the current tab, which closes the other tab.

    :tab-merge [index]

| Argument | Description |
|---|---|
| `index` | The 1-based index of the tab to merge in (count takes precedence). |

Takes a count.

### :tab-move

Move the current tab according to the argument and [count].

    :tab-move [index]

| Argument | Description |
|---|---|
| `index` | `+` or `-` to move relative to the current tab by count, or a default of 1 space. |

Takes a count.

### :tab-mute

Mute/Unmute the current/[count]th tab.

    :tab-mute

Takes a count.

### :tab-next

Switch to the next tab, or switch [count] tabs forward.

    :tab-next

Takes a count.

### :tab-only

Close all tabs except for the current one.

    :tab-only [-p] [-n] [-P] [-f]

| Argument | Description |
|---|---|
| `-p`, `--prev` | Keep tabs before the current. |
| `-n`, `--next` | Keep tabs after the current. |
| `-P`, `--pinned` | What to do with pinned tabs. Valid values: prompt, close, keep. |
| `-f`, `--force` | Avoid confirmation for pinned tabs. |

### :tab-pin

Pin/Unpin the current/[count]th tab.

    :tab-pin

Takes a count.

### :tab-prev

Switch to the previous tab, or switch [count] tabs back.

    :tab-prev

Takes a count.

### :tab-rename

**Ermine** · Name the current tab (shown in the tab bar instead of the title); asks without a name, an empty name clears it.

    :tab-rename [name]

| Argument | Description |
|---|---|
| `name` | The new name. |

### :tab-select

Select tab by index or url/title best match.

    :tab-select [index]

| Argument | Description |
|---|---|
| `index` | The [win_id/]index of the tab to focus. Or a substring in which case the closest match will be focused. Ermine: `name:LABEL` picks a tab by its name (tab-rename) only; a plain substring tries tab names before titles and URLs. |

Takes a count.

### :tab-take

Take a tab from another window.

    :tab-take [-k] index

| Argument | Description |
|---|---|
| `-k`, `--keep` | If given, keep the old tab around. |
| `index` | The [win_id/]index of the tab to take. Or a substring in which case the closest match will be taken. |

### :unbind

Unbind a keychain.

    :unbind [-m MODE] key

| Argument | Description |
|---|---|
| `-m MODE`, `--mode MODE` | The mode to unbind the key in (default: `normal`). See `:help bindings.commands` for the available modes. |
| `key` | The keychain to unbind. See the help for `:bind` for the correct syntax for keychains. |

### :undo

Re-open the last closed tab(s) or window.

    :undo [-w] [depth]

| Argument | Description |
|---|---|
| `-w`, `--window` | Re-open the last closed window (and its tabs). |
| `depth` | Same as `count` but as argument for completion, `count` takes precedence. |

Takes a count.

### :version

Show version information.

    :version [-p]

| Argument | Description |
|---|---|
| `-p`, `--paste` | Paste to pastebin. |

### :view-source

Show the source of the current page in a new tab.

    :view-source [-e] [-p]

| Argument | Description |
|---|---|
| `-e`, `--edit` | Edit the source in the editor instead of opening a tab. |
| `-p`, `--pygments` | Use pygments to generate the view. This is always the case for QtWebKit. For QtWebEngine it may display |

### :window-only

Close all windows except for the current one.

    :window-only

### :window-top-toggle

**Ermine** · Hide the title bar and the tab bar of every window together, or show them again as they were; for this run only (window.hide_decoration and tabs.show are the settings).

    :window-top-toggle

### :yank

Yank (copy) something to the clipboard or primary selection.

    :yank [-s] [-k] [-q] [what] [inline]

| Argument | Description |
|---|---|
| `-s`, `--sel` | Use the primary selection instead of the clipboard. |
| `-k`, `--keep` | Stay in visual mode after yanking the selection. |
| `-q`, `--quiet` | Don't show an information message. |
| `what` | What to yank. |
| `inline` | A block of text, to be yanked if 'what' is inline and ignored otherwise. |

### :zoom

Set the zoom level for the current tab.

    :zoom [-q] [level]

| Argument | Description |
|---|---|
| `-q`, `--quiet` | Don't show a zoom level message. |
| `level` | The zoom percentage to set. |

Takes a count.

### :zoom-in

Increase the zoom level for the current tab.

    :zoom-in [-q]

| Argument | Description |
|---|---|
| `-q`, `--quiet` | Don't show a zoom level message. |

Takes a count.

### :zoom-out

Decrease the zoom level for the current tab.

    :zoom-out [-q]

| Argument | Description |
|---|---|
| `-q`, `--quiet` | Don't show a zoom level message. |

Takes a count.

## Debug and not implemented

Known to the parser so `:help` and error messages name them, but hidden from completion. Commands marked *not implemented* report that when run; the debug commands are qutebrowser's developer tools.

### :config-write-py

*not implemented* · Write the current configuration to a config.py file.

    :config-write-py [-f] [-d] [filename]

| Argument | Description |
|---|---|
| `-f`, `--force` | Force overwriting existing files. |
| `-d`, `--defaults` | Write the defaults instead of values configured via :set. |
| `filename` | The file to write to, or not given for the default config.py. |

### :debug-all-objects

*not implemented* · *debug* · Print a list of  all objects to the debug log.

    :debug-all-objects

### :debug-cache-stats

*not implemented* · *debug* · Print LRU cache stats.

    :debug-cache-stats

### :debug-clear-ssl-errors

*not implemented* · *debug* · Clear remembered SSL error answers.

    :debug-clear-ssl-errors

### :debug-console

*not implemented* · *debug* · Show the debugging console.

    :debug-console

### :debug-crash

*not implemented* · *debug* · Crash for debugging purposes.

    :debug-crash [typ]

| Argument | Description |
|---|---|
| `typ` | either 'exception' or 'segfault'. |

### :debug-dump-history

*not implemented* · *debug* · Dump the history to a file in the old pre-SQL format.

    :debug-dump-history dest

| Argument | Description |
|---|---|
| `dest` | Where to write the file to. |

### :debug-dump-page

*not implemented* · *debug* · Dump the current page's content to a file.

    :debug-dump-page [-p] dest

| Argument | Description |
|---|---|
| `-p`, `--plain` | Write plain text instead of HTML. |
| `dest` | Where to write the file to. |

### :debug-keytester

*not implemented* · *debug* · Show a keytester widget.

    :debug-keytester

### :debug-log-capacity

*not implemented* · *debug* · Change the number of log lines to be stored in RAM.

    :debug-log-capacity capacity

| Argument | Description |
|---|---|
| `capacity` | Number of lines for the log. |

### :debug-log-filter

*not implemented* · *debug* · Change the log filter for console logging.

    :debug-log-filter filters

| Argument | Description |
|---|---|
| `filters` | A comma separated list of logger names. Can also be "none" to clear any existing filters. |

### :debug-pyeval

*not implemented* · *debug* · Evaluate a python string and display the results as a web page.

    :debug-pyeval [-f] [-q] s

| Argument | Description |
|---|---|
| `-f`, `--file` | Interpret s as a path to file, also implies --quiet. |
| `-q`, `--quiet` | Don't show the output in a new tab. |
| `s` | The string to evaluate. |

`;;` is part of the arguments, not a separator.

### :debug-set-fake-clipboard

*not implemented* · *debug* · Put data into the fake clipboard and enable logging, used for tests.

    :debug-set-fake-clipboard [s]

| Argument | Description |
|---|---|
| `s` | The text to put into the fake clipboard, or unset to enable logging. |

### :debug-trace

*not implemented* · *debug* · Trace executed code via hunter.

    :debug-trace [expr]

| Argument | Description |
|---|---|
| `expr` | What to trace, passed to hunter. |

`;;` is part of the arguments, not a separator.

### :debug-webaction

*not implemented* · *debug* · Execute a webaction.

    :debug-webaction action

| Argument | Description |
|---|---|
| `action` | The action to execute, e.g. MoveToNextChar. |

Takes a count.

### :process

*not implemented* · Manage processes spawned by Ermine.

    :process [pid] [action]

| Argument | Description |
|---|---|
| `pid` | The process ID of the process to manage. |
| `action` | What to do with the given process: |
