# Cookbook

Step-by-step recipes for the changes people make most often. Each names the files to
touch and points at an existing instance to copy. After any of them, run the gates
([TESTING.md](TESTING.md)) and add a `CHANGELOG.md` `[Unreleased]` entry
([CONTRIBUTING.md](CONTRIBUTING.md#versions-and-the-changelog)).

Paths: `core/` is `crates/ermine-core/src/`, `app/` is `crates/ermine-app/src/`.

## Add a command

Example to copy: `focus-input` (`gI`), an Ermine-only command with no arguments.

1. **Spec** in `core/commands.rs`, inside `builtin_commands()`:

   ```rust
   // Ermine-only: <why Ermine has this and qutebrowser does not>.
   r.register(
       CommandSpec::new("my-command", "What it does, in one sentence about Ermine.")
           .arg(ArgSpec::optional("target", "What to act on."))
           .arg(ArgSpec::flag("force", 'f', "Do it even if ..."))
           .count(),
   );
   // Ermine-only end.
   ```

   Arguments are `ArgSpec::positional`, `optional`, `vararg`, `flag` (with a short
   letter) and `option` (a flag with a value), optionally `.choices(&[..])`. On the spec:
   `.maxsplit(n)` (the rest of the line stays one argument, as for `:open`'s URL),
   `.count()` (takes a count), `.modes(&[..])` or `.not_modes(&[..])`,
   `.no_cmd_split()` (`;;` is not a separator), `.no_replace_variables()`.
   A qutebrowser command goes outside the `Ermine-only` markers; an Ermine-only flag on a
   qutebrowser command gets its own marked region inside that command's chain (see
   `open`'s `--pane`).
2. **Modes.** Commands run in every mode unless the spec restricts them, and the runner
   refuses a command outside its modes (`CommandSpec::validate_mode`). A command meant
   for a prompt must list the prompt modes, as `prompt-accept` does with
   `.modes(&[KeyMode::Prompt, KeyMode::Yesno])`.
3. **Arm** in `Shell::execute` (`app/shell.rs`), the `match inv.name.as_str()`:

   ```rust
   "my-command" => self.cmd_my_command(args.pos(0), args.flag("force"), count),
   ```

   Put the implementation in the `shell/*.rs` file of its topic as a
   `pub(super) fn cmd_...`. Read arguments with `args.pos(i)`, `args.flag(name)` and
   `args.value(name)`; report with `self.info(..)` / `self.error(..)` (statusbar, captured
   for RPC `command.run`). If it needs a value from the page, use `eval_js_result` and
   finish in the callback (`cmd_focus_input` in `shell/hints.rs`).
4. **`NOT_IMPLEMENTED`** (`app/shell.rs`) lists qutebrowser commands that have a spec but
   no arm: they stay known to `:help` and error messages but are hidden from completion. A
   command without an arm and not in the list falls through to "not implemented yet".
   When you implement one of them, remove it from the list; when you add a qutebrowser
   spec you do not implement, add it.
5. **Interface.** An Ermine-only command or flag must be named in `docs/INTERFACES.md`'s
   Commands section; `python3 -I tools/check-interfaces.py` fails until it is. Renaming
   or removing an existing command is a break (major release, `Upgrading` note); see
   [CONTRIBUTING.md](CONTRIBUTING.md#the-10-interface-freeze).
6. **Tests.** Argument parsing is tested in `core/command.rs`; if the command is bound by
   default, `commands::tests::registry_has_every_command_the_defaults_use` checks the
   binding parses. Behaviour that can be decided without a browser belongs in the core
   with a test; the rest gets a smoke check if it is reachable over RPC.

Completion, `:help` and `ermine://bindings` read the registry, so they pick the command
up without further work.

## Add a setting

Every qutebrowser setting already exists (all of `configdata.yml`), so "adding" one is
either acting on a qutebrowser setting Ermine ignored so far, or adding an Ermine-only
setting.

**Acting on an existing setting**: read it where it is used, at use time:

```rust
let on = self.core.config.get_bool("input.insert_mode.leave_on_load");
let pos = self.core.config.get_string("panes.new_position");
let sel = self.core.config.get_for("hints.selectors", Some(&url)); // [[pattern]] overrides
```

Do not cache it in the shell. The exceptions:

- settings the key or command parsers use go into `Core::apply_config`
  (`app/shell.rs`), which runs after every change;
- state another thread reads (CEF's IO thread) is pushed from `apply_config` into the
  subsystem's global (`auth::sync`, `entra::sync`, `cookies::configure`) or through
  `sync_blocking_config`;
- CEF `BrowserSettings` (`content.javascript.enabled`, `content.images`,
  `content.local_storage`) are fixed when a pane's browser is created
  (`browser_settings_for`, with the pane's first URL), so a change applies to new panes;
- settings that become Chromium switches can only be read before CEF starts: add them to
  `Early` and `early::switches` (`app/early.rs`), and say in the description that they
  need a restart;
- a qutebrowser value Ermine cannot honour (`tabs.position` `left`) is refused through
  `UNSUPPORTED_VALUES` in `core/config.rs`, and `docs/INTERFACES.md` must name it (the
  audit checks).

**An Ermine-only setting**:

1. Add it to `EXTRA` in `tools/gen-settings.py`, in configdata.yml's shape (`type`,
   `default`, `desc`, optionally `restart`), under an Ermine namespace (`panes.*`,
   `auth.*`):

   ```python
   "panes.new_position": {
       "type": {"name": "String", "valid_values": ["stack", "master"]}, "default": "stack",
       "desc": "Where `pane-new` puts a pane: ...",
   },
   ```
2. Regenerate `core/settings.rs` from qutebrowser's `configdata.yml`:

   ```sh
   uv run --no-project --with pyyaml python -I tools/gen-settings.py path/to/configdata.yml \
       > crates/ermine-core/src/settings.rs
   ```

   The diff should be your setting only: a `SettingSpec` at the end of `SETTINGS` and an
   arm in `default_value`. Without the YAML at hand you can add those two by hand in
   exactly the generator's form (copy the entry above it); the `EXTRA` entry is still
   required, so the audit and the next regeneration agree.
3. Add a row to the settings table in `docs/INTERFACES.md` (the audit compares it with
   `EXTRA`).
4. Read it at use time as above. `ermine://settings`, `:set` completion and validation
   come from the `SettingSpec`, and so does its line in the user's `config.example.toml`
   (`reference.rs`; the description's first sentence is the line, so make it stand alone).

## Add a default binding

1. Add `(keys, command line)` to the mode's list in `DEFAULT_BINDINGS`
   (`core/defaults.rs`), with an `// Ermine:` comment if it is Ermine's own:

   ```rust
   // Ermine: a link into a new pane of this tab.
   (";p", "hint links pane"),
   ```

   Keys use the `<Ctrl-x>` syntax (`core/keys.rs`). A pane or tab chord goes into
   `PANE_CHORDS` instead, written with `<Meta-...>`: `default_bindings()` binds it in
   normal mode with Meta and with Alt, and in insert and passthrough mode with the
   platform's modifier, except the `TEXT_FIELD_CHORDS` a text field needs on macOS.
2. `cargo test -p ermine-core`: `registry_has_every_command_the_defaults_use` parses
   every default binding against the registry on both platforms. For a chord, extend the
   tests in `defaults.rs`.
3. Check what it shadows: `ermine://bindings` and `:bind KEYS` show the current binding,
   and a new prefix (binding `,x` when `,` was a binding) changes how existing keys parse.
4. CHANGELOG: new default bindings may come in minor releases; a changed or removed
   default binding goes under `Upgrading` (`docs/INTERFACES.md`). User bindings always
   win.

The which-key sheet and `ermine://bindings` list the binding without further work.

## Add an RPC method

Example to copy: `window.raise` (synchronous), `js.eval` (asynchronous).

1. **Arm** in `rpc_dispatch` (`app/shell/rpc.rs`), the `match req.method.as_str()`. The
   pattern must be a string literal: the interface audit reads the method names from
   it. The namespace must be one `docs/INTERFACES.md` lists (`tab.*`, `pane.*`,
   `window.*`, ...).

   ```rust
   // A hypothetical method, in the shape of the real ones:
   "tab.mute" => {
       let idx = self.rpc_tab_param(&p, "id")?;            // `id` or `index`, else current
       let on = bool_of(&p, "muted");
       // ... the same shell functions the command uses ...
       Ok(self.rpc_tab(idx))
   }
   ```

   Parameters: `str_of`, `bool_of`, `list_of`, `rpc_tab_param`, `rpc_pane_param`,
   `rpc_page_target`; errors: `invalid(..)` (`-32602`) or `RpcError::new(ERR_.., ..)`.
   Methods that need CEF or a tab return `ERR_NOT_READY` while `!self.cef_ready`.
2. **Asynchronous** methods take the responder and answer later; returning
   `Ok(Json::Null)` after `responder.take()` sends nothing now:

   ```rust
   let r = responder.take();
   self.eval_js_result_in(id, &code, move |_, result| {
       if let Some(r) = r {
           match result {
               Ok(v) => r.ok(v),
               Err(e) => r.err(RpcError::new(ERR_INTERNAL, e)),
           }
       }
   });
   Ok(Json::Null)
   ```
3. **Document** it as a row of the methods table in `docs/RPC.md` (parameters, result).
   The audit fails until the table and the `match` agree.
4. **SDKs**: the Rust `Client::call` and the generic `call` of the Python and Node SDKs
   reach any method. Add a convenience method to `sdks/python/ermine.py` and
   `sdks/node/index.js` (with `index.d.ts`), and list it in their READMEs, which are
   part of the promise. `ermine-cli` gets a subcommand only when it is useful from a
   shell; if it does, update its `USAGE`, `docs/RPC.md`'s usage block and
   `docs/INTERFACES.md` (the audit checks all three).
5. A new method is a minor release. Changing or removing one is a major release and
   bumps `PROTOCOL_VERSION`.

## Add an RPC event

1. Call `rpc_emit` where the state changes, with the event type as a **literal**:

   ```rust
   self.rpc_emit("tab.title", serde_json::json!({"id": tab, "pane": id, "title": title}));
   ```

   The audit collects event types from the call sites and reports a non-literal one.
   Emit from the shell function that changes the list or the state (as `insert_tab`,
   `retire_pane` and `emit_pane_focused` do), not from CEF's created/closed callbacks,
   so the event matches what scripts see in `tab.list`.
2. Add a row to the events table in `docs/RPC.md` with the data's fields.
3. The SDKs need nothing: `e.on("type")` subscribes to any type. `rpc_emit` returns at
   once when no client is connected, so an event costs nothing unused.

## Add an `ermine://` page

Example to copy: `ermine://version` (`page_version` in `app/shell/pages.rs`).

1. Add an arm to `render_page`'s `match head` (`app/shell/pages.rs`) and a method that
   returns a `Page`:

   ```rust
   "mypage" => self.page_mypage(query),
   ```

   ```rust
   fn page_mypage(&self, query: &str) -> Page {
       let body = format!("<h1>My page</h1>{}", rows(items.into_iter()));
       page("My page", &body)
   }
   ```

   `page(title, body)` wraps the body with the shared stylesheet and the navigation bar;
   escape every value with `esc` and build links with `link`. `rows` renders a two-column
   table. Rendering runs on the main thread with the shell borrowed (`scheme.rs` asks
   for it with `call_on_main`), so it can read any shell state, but must not block.
2. Add the page name to the Pages section of `docs/INTERFACES.md`; the audit compares it
   with the `match head` arms. The name is promised, the content is not.
3. A page that changes state goes through the `page_action` mechanism
   (`ermine://<page>/do?token=..&cmd=..`, `app/shell/urlmarks.rs`), which refuses requests
   that do not come from an `ermine://` page of this run. Never act on a plain GET: any
   web page can link to `ermine://` URLs.
4. Optionally add it to the navigation bar in `page()`.

## Add a hint target

Example to copy: `pane` (`;p`), which opens a link's resolved URL in a new pane.

1. **Core** (`core/hints.rs`): add a variant to `HintTarget` (with a doc comment if it is
   Ermine's), add it to `HintTarget::ALL` (and bump the array's length), and give it a
   `name` (what `:hint` takes), a `text` (the statusbar text while hinting) and its
   answers in `needs_url`, `takes_args` and `allows_rapid`. Add a test next to the
   existing ones.
2. **Shell** (`app/shell/hints.rs`): handle it in `hint_fire`; the `match` is exhaustive,
   so the compiler points there. Use `url_for(&elem)` when the target needs a URL, and
   `hint_click`/`synth_mouse` (DevTools `Input.dispatchMouseEvent`) for anything that
   clicks. Never CEF's `send_mouse_click_event`
   ([ARCHITECTURE.md](ARCHITECTURE.md#hints)).
3. **Binding**: add one to `DEFAULT_BINDINGS` if it deserves a key
   (`(";p", "hint links pane")`).
4. **Interface**: an Ermine-only target is named in `docs/INTERFACES.md`'s Commands section
   (the audit does not check hint targets, so check it yourself).

## Add a page-side script

Decide first how it reaches the page ([ARCHITECTURE.md](ARCHITECTURE.md#javascript)).

**Called on demand** (like `hints.js`, `scroll.js`, `caret.js`, `editor.js`):

1. Create `app/js/foo.js` as an IIFE that installs one global and returns early when it is
   already there:

   ```js
   // Ermine foo, page side. What it does and which commands call it.
   (function () {
       if (window.__ermine_foo) {
           return;
       }
       window.__ermine_foo = {
           measure: function () { return {w: innerWidth, h: innerHeight}; },
       };
   })();
   ```
2. Include it in the shell file that uses it and prepend it to every call:

   ```rust
   const FOO_JS: &str = include_str!("../js/foo.js");

   let code = format!("{FOO_JS}\n__ermine_foo.measure()");
   self.eval_js_result(&code, |s, result| { /* serde_json::Value or error */ });
   ```

   `eval_js` / `eval_js_in` run without a result. Pass strings with `js_string(..)` or
   `serde_json::to_string(..)`, never by pasting them into the code. Results come back
   by value, so return plain JSON (no DOM nodes).

**In every document** (like `insert.js`): add the source to `page_script_sources` in
`app/shell/scripts.rs`. `install_page_scripts` sends `Page.enable` and
`Page.addScriptToEvaluateOnNewDocument` for each source when a pane is created, and
`reinstall_page_scripts` replaces them when the sources change.

**Signals back** to the browser: `console.log("__ermine:<signal>")`, handled in
`page_signal` (`app/shell/marks.rs`); `on_console_message` swallows every message with
that prefix. Prefer `eval_js_result` when the browser is the one asking.

The globals and the console protocol are internal (`docs/INTERFACES.md`, "Not
promised"). Add a fixture to `tools/testpages` when the behaviour depends on page
structure (menus, shadow roots, frames) and a smoke check that uses it.

## Add a smoke check

See [TESTING.md](TESTING.md#writing-a-smoke-check): put a `pass`/`fail` block in the
right section of `tests/smoke.sh`, drive the browser with `cli` (bounded by `timeout`),
wait with `retry` instead of `sleep`, and read any value a later check compares against
with a settling read like `settled_width`. Run it on Linux both ways
(`tests/smoke.sh` and `VK_DRIVER_FILES=/nonexistent tests/smoke.sh`).
