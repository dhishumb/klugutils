---
name: add-tab
description: Use when adding a new tab to the kludge TUI app. Walks through creating the module, implementing the Tab trait, registering the tab with the app shell, wiring keybindings, and (optionally) hooking the chat agent's command dispatch.
---

# Adding a tab

Every tab is a self-contained module under `src/tabs/<name>/`. The app shell
holds a vector of `Box<dyn Tab>` and routes events to whichever one is
focused.

## Steps

### 1. Create the module

```
src/tabs/<name>/
├── mod.rs        # public Tab impl, re-exports
├── state.rs      # the tab's own state struct
├── view.rs       # render functions
└── input.rs      # event handling
```

Tabs that need persistence add a `store.rs` and use the shared `sled::Db`
handle passed in at construction. Use the `sled-db-expert` agent for the
schema.

### 2. Implement the `Tab` trait

In `src/tabs/mod.rs`:

```rust
pub trait Tab {
    fn name(&self) -> &str;
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn handle_event(&mut self, event: &Event) -> EventOutcome;
    fn handle_chat_command(&mut self, _cmd: &ChatCommand) -> Option<ChatReply> {
        None
    }
}
```

`EventOutcome` lets the tab tell the shell things like "I consumed this key"
or "switch to tab N" or "quit".

### 3. Register the tab

In `crates/kludge-core/src/app.rs::tab_slots`, push a lazy slot:
`TabSlot::lazy(TabSpec { key: "<name>", name: "<Tab::name>", role },
Box::new(|services, ctx, config| Box::new(YourTab::new(..)) as Box<dyn Tab>))`.
The constructor runs on the tab's first visit (tabs are built lazily);
capture any other per-session piece it needs. Add `<name>` to
`kludge_config::DEFAULT_TABS` - position in `[ui] tabs` = its digit.
See root `CLAUDE.md` "Adding a new tab" step 4 for the rules.

### 4. Add a keybinding (optional)

If the tab deserves a number key, the shell already handles `1`..`9` based
on tab index — nothing extra to do. For a letter in the tab group
(`<leader> <leader> <letter>`), add `(letter, "<name>")` to
`kludge_tab_api::TAB_LEADER_TREE`; the keymap's `tab.<name>` works for
any `DEFAULT_TABS` name. For tab-internal shortcuts, handle them
in `input.rs` and document them in `CLAUDE.md`'s keybindings table.

### 5. Wire the chat agent (optional)

If the chat agent should be able to drive your tab, define one or more
variants on `ChatCommand` and implement `handle_chat_command`. Keep the
command surface small and explicit — the chat agent's job is to translate
free-form user intent into one of these typed commands.

### 6. Update docs

- Append the tab to the goal list in `CLAUDE.md`.
- Add a node to the diagram in `docs/ARCHITECTURE.md`.
- If the tab has user-visible features, mention them in `README.md`.

### 7. Verify

- `cargo check` — types compile
- `cargo test` — any per-tab tests pass
- `cargo run` — the tab actually appears, can be focused, and renders
  without panicking on an empty terminal

## Don't

- Don't put rendering logic in `main.rs`.
- Don't call `.await` or block from inside `render` / `handle_event` —
  spawn a worker and return a channel.
- Don't open a second sled DB — share the one the shell owns.
- Don't add a top-level dependency just for one tab without flagging it in
  the PR.
