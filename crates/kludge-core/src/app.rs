use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyModifiers};
use kludge_ipc::ClientOp;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Tabs, Wrap},
};

use ratatui_image::picker::Picker;

use kludge_agents::index::Index;
use kludge_config::Config;
use kludge_dap::{DapManager, load_config as load_debug_config};
use kludge_lsp::LspManager;
use kludge_storage::{KvStore, VectorStore};
use kludge_tab_editor::EditorTab;
use kludge_tab_explorer::ExplorerTab;
use kludge_tab_api::{HelpSection, SessionCtx, Tab, TabAction, TabRole};
use kludge_tab_git::GitTab;
#[cfg(feature = "tab-db")]
use kludge_tab_db::DbTab;
#[cfg(feature = "tab-http")]
use kludge_tab_http::HttpTab;
#[cfg(feature = "tab-notes")]
use kludge_tab_notes::NotesTab;

use crate::{
    chat::{ChatPane, ChatView},
    frontend::Frontend,
    keymaps::{Action, KeyMap},
    palette::{self, PaletteKind, PaletteState},
    process_view::{ProcessOutcome, ProcessView},
    session::{self, Session},
    sysmon::SysMonitor,
    term::TerminalPane,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const GOAL: &str =
    "kludge — a terminal workbench of slightly-hacked-together tools. Tabs hold independent utilities; the chat pane below \
     can drive any tab. Tab 1: yazi-style file explorer. Tab 2: Bruno-style HTTP client \
     backed by sled. Press Tab/Shift-Tab or 1..9 to switch tabs, i to focus chat, \
     Esc to return, q to quit.";

/// The displayed wordmark — a fork-bomb-shaped sigil that spells the
/// project name. Used on the right of the tab bar, in `--help`, and in
/// the README header. Looks like `:(){...};:` but the inner `:k`/`:l`/…
/// calls reference undefined functions, so it isn't a working bomb.
pub(crate) const WORDMARK: &str = ":(){:k|:l|:u|:d|:g|:e&};:";

pub struct App {
    tabs: Vec<Box<dyn Tab>>,
    active: usize,
    /// Cached `TabRole → tabs[]` index. Built once at construction by
    /// walking `Tab::role()` for every registered tab. `TabAction`s like
    /// `OpenInEditorTab` look up the destination here instead of pinning
    /// a hardcoded slot — so disabling an addon tab via cargo features
    /// just drops the key, and reordering the registration block stays
    /// safe.
    roles: HashMap<TabRole, usize>,
    /// The shared conversation (see [`Services::chat`]).
    chat: Arc<Mutex<ChatPane>>,
    /// This session's own view of it.
    chat_view: ChatView,
    chat_focused: bool,
    chat_state: ChatState,
    terminal: Option<TerminalPane>,
    terminal_state: TerminalState,
    term_focused: bool,
    quit: bool,
    help_open: bool,
    /// Case-insensitive filter applied to the help overlay's
    /// bindings. Empty = show everything. `/` enters input mode;
    /// typed chars extend; Backspace truncates; Esc clears (then
    /// closes the overlay on a second Esc).
    help_filter: String,
    /// Filter input mode — true while the cursor is in the
    /// inline `/<query>` prompt; navigation keys (j/k) are taken
    /// as plain chars then. Toggled off by Esc / Enter.
    help_filter_active: bool,
    /// Scroll offset (in lines) into the filtered help body.
    help_scroll: u16,
    pending_shell: bool,
    sysmon: Arc<SysMonitor>,
    process_view: ProcessView,
    process_open: bool,
    /// User keymap loaded from `~/.kludge/keymaps.toml`. Looked up only
    /// after every built-in arm in `handle_event` has had a chance — so
    /// kludge defaults always win, the user file just adds aliases.
    keymap: KeyMap,
    /// Cross-app command palette. `Some(state)` while the overlay is
    /// open; opening with `Alt+P` builds a fresh state each time so
    /// new tabs / commands appear immediately.
    palette: Option<PaletteState>,
    /// KV handle kept for the cross-restart session checkpoint
    /// written on quit. Tabs already hold their own clones; this
    /// one is just the App's tail-end persistence path.
    kv: Arc<dyn KvStore>,
    /// Directory / shell this session was launched from. Seeded from
    /// the process environment in standalone mode; under the daemon
    /// each attached client supplies its own.
    ctx: SessionCtx,
    /// The global chord prefix, from `[editor] leader`. Shared with the
    /// editor's own leader so there's one key to learn.
    leader: char,
    /// True between the leader key and the key it modifies. Only ever
    /// set for tabs that don't capture input — inside an editor buffer
    /// the editor owns the chord and posts a `TabAction` instead.
    leader_pending: bool,
}

/// Chat-pane visibility. `\` cycles Collapsed → Normal → Maximized.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChatState {
    Collapsed,
    Normal,
    Maximized,
}

/// Inline-terminal visibility. `` ` `` cycles Hidden → Normal → Maximized.
/// The underlying [`TerminalPane`] stays alive across Hidden so the inner
/// shell keeps its scrollback / cwd / state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalState {
    Hidden,
    Normal,
    Maximized,
}

/// Everything one kludge process shares across every session it runs.
///
/// Built once — at server start, or at launch in standalone mode — and
/// handed to each session by `Arc`. This is the whole point of the
/// daemon: ten terminals share one LanceDB handle, one `rust-analyzer`
/// per project, one in-process embedding model, one set of agent child
/// processes, instead of ten of each.
pub struct Services {
    pub kv: Arc<dyn KvStore>,
    pub vec: Arc<dyn VectorStore>,
    pub rt: tokio::runtime::Handle,
    pub lsp: Arc<LspManager>,
    pub config: Arc<Config>,
    pub index: Arc<Index>,
    pub embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    pub sysmon: Arc<SysMonitor>,
    /// Parsed `~/.kludge/debug.toml`. Shared, but each session builds
    /// its own `DapManager` from it — a debug session is
    /// single-controller, so two clients launching one would collide.
    pub debug_config: kludge_dap::DebugConfig,
    pub keymap: KeyMap,
    /// Shared document text, keyed by path. A file open in several
    /// sessions has one text behind it, so edits in one terminal show
    /// up in the others; each view keeps its own cursor and mode.
    pub docs: kludge_buffer::shared::SharedDocs,
    /// The chat conversation, shared by every session on this server.
    ///
    /// One transcript, one set of agent sessions, one set of in-flight
    /// turns — so a turn started in one terminal streams into all of
    /// them. Each session keeps its own [`ChatView`] (input line,
    /// scroll position, queued context) alongside this.
    pub chat: Arc<Mutex<ChatPane>>,
}

impl Services {
    /// Open the shared layers. Expensive — the embedding model and the
    /// LanceDB handle both live here — so exactly one of these exists
    /// per process.
    pub fn new(
        lsp: Arc<LspManager>,
        kv: Arc<dyn KvStore>,
        vec: Arc<dyn VectorStore>,
        rt: tokio::runtime::Handle,
        config: Arc<Config>,
        config_warning: Option<String>,
        keymap: KeyMap,
        keymap_warnings: Vec<String>,
    ) -> color_eyre::Result<Self> {
        // The coder index is shared between the chat pane (which writes
        // it via !index and reads it for !search / !agent) and the DB
        // tab (read-only browser + vector search UI).
        let embed = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
            config.router.embeddings.clone(),
        ));
        let index = Arc::new(
            Index::open(
                kv.clone(),
                vec.clone(),
                embed.clone(),
                rt.clone(),
                config.coder.index.clone(),
            )
            .map_err(|e| color_eyre::eyre::eyre!("open coder index: {e}"))?,
        );
        let (debug_config, debug_warning) = load_debug_config();
        let sysmon = SysMonitor::spawn(&rt);
        let docs = kludge_buffer::new_shared_docs();

        // Built here rather than per session so the transcript, the
        // agent sessions and the startup warnings exist exactly once.
        let mut chat = ChatPane::new(
            GOAL,
            config.clone(),
            config_warning.clone(),
            rt.clone(),
            kv.clone(),
            sysmon.clone(),
            index.clone(),
            embed.clone(),
            SessionCtx::from_process_env(),
        );
        for w in &keymap_warnings {
            chat.push_startup_warning(format!("keymaps: {w}"));
        }
        if let Some(w) = &debug_warning {
            chat.push_startup_warning(format!("debug: {w}"));
        }
        let chat = Arc::new(Mutex::new(chat));

        Ok(Self {
            kv,
            vec,
            rt,
            lsp,
            config,
            index,
            embed,
            sysmon,
            debug_config,
            keymap,
            docs,
            chat,
        })
    }
}

impl App {
    /// Build one session's view over the shared [`Services`].
    ///
    /// `picker` and `ctx` are the per-session bits: the image
    /// capabilities and launch directory of the terminal this session
    /// belongs to. Under the daemon they come from the attaching
    /// client, not from this process's environment.
    pub fn new_session(services: Arc<Services>, picker: Picker, ctx: SessionCtx) -> Self {
        // Config warnings, keymap warnings and the debug-config warning
        // are pushed onto the shared transcript once, by `Services::new`
        // — not here, or every attaching client would append another
        // copy of them to the same conversation.
        let Services {
            kv,
            vec,
            rt,
            lsp,
            config,
            index,
            embed,
            sysmon,
            debug_config,
            keymap,
            docs,
            ..
        } = &*services;
        let (kv, vec, rt) = (kv.clone(), vec.clone(), rt.clone());
        let (lsp, config, index) = (lsp.clone(), config.clone(), index.clone());
        let leader = config.editor.leader_char();
        let (embed_client, sysmon) = (embed.clone(), sysmon.clone());
        let keymap = keymap.clone();

        // DAP manager — per session on purpose (see `Services`). The
        // parsed config it's built from is shared.
        let dap = Arc::new(DapManager::new(rt.clone(), debug_config.clone()));

        let mut tabs: Vec<Box<dyn Tab>> = Vec::new();
        // Notes tab also needs the picker for image attachments. Clone
        // is cheap — Picker is just a capability snapshot, not a live
        // protocol stream.
        let notes_picker = picker.clone();
        tabs.push(Box::new(ExplorerTab::new(picker, lsp.clone(), ctx.clone())));
        #[cfg(feature = "tab-http")]
        tabs.push(Box::new(HttpTab::new(kv.clone(), rt.clone())));
        tabs.push(Box::new(EditorTab::new(
            lsp,
            config.clone(),
            kv.clone(),
            Some(dap.clone()),
            ctx.clone(),
            docs.clone(),
        )));
        tabs.push(Box::new(GitTab::new(
            rt.clone(),
            config.clone(),
            ctx.clone(),
        )));
        #[cfg(feature = "tab-db")]
        tabs.push(Box::new(DbTab::new(kv.clone(), index.clone(), rt.clone())));
        #[cfg(feature = "tab-notes")]
        tabs.push(Box::new(NotesTab::new(
            kv.clone(),
            vec.clone(),
            embed_client.clone(),
            rt.clone(),
            notes_picker,
        )));
        // Silence unused-when-feature-off lints for inputs that only
        // some tabs consume.
        let _ = (&kv, &vec, &embed_client, &index);
        let mut roles: HashMap<TabRole, usize> = HashMap::new();
        for (i, tab) in tabs.iter().enumerate() {
            let r = tab.role();
            if r != TabRole::Other {
                roles.entry(r).or_insert(i);
            }
        }
        let help_text = Arc::new(build_help_text(&tabs));
        let chat = services.chat.clone();
        // Idempotent: every session computes the same help text from the
        // same tab set, so the last writer wins harmlessly.
        chat.lock().unwrap().set_help_text(help_text);
        let mut chat_view = ChatView::new(ctx.clone());
        // Cross-restart session state: persisted as a single JSON
        // blob in `session/v1`. Read once here, then re-applied to
        // the constructed tabs / chat below.
        let saved = session::load(&*kv);

        // Restore the editor's last project root via the existing
        // auto-workspace machinery. We do this through the cached
        // role lookup so addon-tab disable / reordering doesn't
        // break the restore.
        if let Some(root_str) = saved.editor_last_project_root.as_deref() {
            let root = std::path::PathBuf::from(root_str);
            if root.is_dir() {
                if let Some(&idx) = roles.get(&TabRole::Editor) {
                    if let Some(ed) = tabs[idx]
                        .as_any_mut()
                        .and_then(|a| a.downcast_mut::<EditorTab>())
                    {
                        ed.restore_project(root);
                    }
                }
            }
        }
        ChatPane::restore_viewport(
            &mut chat_view,
            saved.chat_viewport_top,
            saved.chat_auto_follow,
        );
        let active = (saved.active_tab as usize).min(tabs.len().saturating_sub(1));

        Self {
            tabs,
            active,
            roles,
            chat,
            chat_view,
            chat_focused: false,
            // Chat starts out of the way; `<leader> c` (or `\`) opens
            // it. The inline terminal is likewise hidden until asked
            // for, so a fresh session is all tab.
            chat_state: ChatState::Collapsed,
            terminal: None,
            terminal_state: TerminalState::Hidden,
            term_focused: false,
            quit: false,
            help_open: false,
            help_filter: String::new(),
            help_filter_active: false,
            help_scroll: 0,
            pending_shell: false,
            sysmon,
            process_view: ProcessView::new(),
            process_open: false,
            keymap,
            palette: None,
            kv,
            leader,
            leader_pending: false,
            ctx,
        }
    }

    /// Walk the live state, build a [`Session`], and persist it.
    /// Called once on quit so the next launch's `App::new` sees the
    /// latest snapshot. Errors are swallowed inside `session::save`
    /// — a failed write shouldn't keep the user from quitting.
    fn checkpoint_session(&mut self) {
        // Editor first — it needs to flush its current auto-workspace
        // before we capture the project root, otherwise the workspace
        // blob misses any post-switch buffer edits.
        let mut editor_root: Option<String> = None;
        if let Some(&idx) = self.roles.get(&TabRole::Editor) {
            if let Some(ed) = self.tabs[idx]
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<EditorTab>())
            {
                ed.checkpoint();
                editor_root = ed
                    .current_project_root_path()
                    .map(|p| p.display().to_string());
            }
        }
        let (chat_top, chat_follow) = ChatPane::viewport_state(&self.chat_view);
        let s = Session {
            active_tab: u8::try_from(self.active).unwrap_or(u8::MAX),
            chat_viewport_top: chat_top,
            chat_auto_follow: chat_follow,
            editor_last_project_root: editor_root,
        };
        session::save(&*self.kv, &s);
    }

    /// Open the cross-app command palette. Rebuilds the entry list
    /// each time so any addon tab disabled at compile time is
    /// auto-excluded.
    fn open_palette(&mut self) {
        let tab_names: Vec<&str> = self.tabs.iter().map(|t| t.name()).collect();
        let entries = palette::build_entries(&tab_names, ChatPane::commands());
        self.palette = Some(PaletteState::new(entries));
    }

    fn close_palette(&mut self) {
        self.palette = None;
    }

    /// Dispatch the selected palette entry. Always closes the
    /// palette first so any side-effect (like focus_chat) lands on a
    /// clean state.
    fn dispatch_palette(&mut self) {
        let Some(state) = self.palette.as_ref() else { return };
        let Some(entry) = state.selected().cloned() else { return };
        self.close_palette();
        match entry.kind {
            PaletteKind::App(action) => self.dispatch_action(action),
            PaletteKind::Tab(idx) => {
                if idx < self.tabs.len() {
                    self.active = idx;
                }
            }
            PaletteKind::Chat(cmd) => {
                self.focus_chat();
                self.chat
                    .lock()
                    .unwrap()
                    .prefill_input(&format!("!{cmd} "), &mut self.chat_view);
            }
        }
    }

    /// Key handling while the palette is open. Type to filter, j/k
    /// (or arrows) to navigate, Enter to dispatch, Esc to close.
    fn handle_palette_key(&mut self, key: crossterm::event::KeyEvent) {
        let Some(state) = self.palette.as_mut() else { return };
        match key.code {
            KeyCode::Esc => self.close_palette(),
            KeyCode::Enter => self.dispatch_palette(),
            KeyCode::Down => state.move_cursor(1),
            KeyCode::Up => state.move_cursor(-1),
            KeyCode::PageDown => state.move_cursor(10),
            KeyCode::PageUp => state.move_cursor(-10),
            KeyCode::Home => state.jump_first(),
            KeyCode::End => state.jump_last(),
            // Vim-style j/k navigation is only safe when the modifier
            // matrix shows no Shift — bare 'j'/'k' would otherwise
            // collide with the user typing those letters into the
            // filter. We special-case the empty-query state so j/k
            // navigate then; once typing starts, only arrows move.
            KeyCode::Char('j') if state.query.is_empty() => state.move_cursor(1),
            KeyCode::Char('k') if state.query.is_empty() => state.move_cursor(-1),
            KeyCode::Char(c) => {
                state.query.push(c);
                state.update_filter();
            }
            KeyCode::Backspace => {
                state.query.pop();
                state.update_filter();
            }
            _ => {}
        }
    }

    /// The session loop.
    ///
    /// Written against [`Frontend`] rather than a concrete terminal so
    /// standalone mode and a daemon-attached session run the exact same
    /// code — the only difference is where frames go and where
    /// tty-bound work runs.
    pub fn run(&mut self, fe: &mut dyn Frontend) -> std::io::Result<()> {
        fe.enter()?;
        while !self.quit && !fe.finished() {
            if let Some(term) = self.terminal.as_mut()
                && term.pump()
            {
                self.terminal = None;
                self.term_focused = false;
            }
            // Advance the chat state machine once per loop iteration.
            // This used to live inside `ChatPane::render`, which meant
            // background results stalled whenever the pane wasn't
            // drawn (chat collapsed, or terminal maximized).
            self.chat.lock().unwrap().tick(&mut self.chat_view);
            // A detached session keeps ticking but has nowhere to
            // paint, so skip the render rather than diff against a
            // screen nobody is looking at.
            if fe.attached() {
                fe.draw(self)?;
            }
            if let Some(evt) = fe.next_event(Duration::from_millis(100))? {
                self.handle_event(&evt);
                if std::mem::take(&mut self.pending_shell) {
                    fe.run_op(ClientOp::ShellSuspend {
                        shell: self.ctx.shell().to_string(),
                        cwd: self.ctx.cwd_buf(),
                    })?;
                }
            }
            // Pending tab actions get drained every tick, NOT just
            // after a keystroke. Some are queued async — most
            // notably `DapEvent::AdapterMissing` schedules a
            // `SuspendAndRun` for the installer. If we only checked
            // inside the event branch, the install would never fire
            // until the user pressed a key.
            if let Some(action) = self.tabs[self.active].take_pending_action() {
                match action {
                    TabAction::SuspendAndRun { program, args, cwd } => {
                        let out = fe.run_op(ClientOp::SuspendAndRun { program, args, cwd })?;
                        self.tabs[self.active].after_resume(out.success);
                    }
                    TabAction::FzfSelect {
                        producer,
                        fzf_args,
                        cwd,
                    } => {
                        let out = fe.run_op(ClientOp::FzfSelect {
                            producer,
                            fzf_args,
                            cwd,
                        })?;
                        self.tabs[self.active].fzf_selected(out.stdout);
                    }
                    TabAction::OpenInEditorTab(path) => {
                        if let Some(&idx) = self.roles.get(&TabRole::Editor) {
                            self.tabs[idx].open_path(&path);
                            self.active = idx;
                        }
                    }
                    TabAction::OpenHelp => {
                        self.help_open = true;
                    }
                    TabAction::SwitchTab(idx) => {
                        if idx < self.tabs.len() {
                            self.active = idx;
                        }
                    }
                    TabAction::CycleTab(delta) => {
                        let n = self.tabs.len() as i32;
                        if n > 0 {
                            let next = (self.active as i32 + delta).rem_euclid(n) as usize;
                            self.active = next;
                        }
                    }
                    TabAction::FocusChat => {
                        self.focus_chat();
                    }
                    TabAction::CycleChat => {
                        self.cycle_chat_state();
                    }
                    TabAction::CycleTerminal => {
                        self.cycle_terminal_state();
                    }
                    TabAction::IndexProject(root) => {
                        self.chat.lock().unwrap().start_background_index(root);
                    }
                    TabAction::RunChatCommand(cmd) => {
                        // Auto-expand chat so the user sees the
                        // resulting transcript without having to
                        // hunt for it. `focus_chat` cycles to the
                        // pre-collapsed state too, which is what we
                        // want when the chord fires from elsewhere.
                        self.focus_chat();
                        self.chat
                            .lock()
                            .unwrap()
                            .run_command_external(&cmd, &mut self.chat_view);
                    }
                }
            }
        }
        // Last-mile session checkpoint. Done after the loop exits so
        // any in-flight tab actions on the final tick have settled.
        // Errors are absorbed inside `checkpoint_session` — quitting
        // shouldn't be blocked by a stale-DB write.
        self.checkpoint_session();
        fe.leave()?;
        Ok(())
    }

    /// The tab currently in front, for the `kludge --list` summary.
    pub fn active_tab_name(&self) -> &str {
        self.tabs[self.active].name()
    }

    pub(crate) fn render(&mut self, frame: &mut Frame) {
        let term_visible = self.terminal.is_some() && self.terminal_state != TerminalState::Hidden;
        let term_max = term_visible && self.terminal_state == TerminalState::Maximized;
        let chat_max = !term_max && self.chat_state == ChatState::Maximized;

        if term_max || chat_max {
            let chunks = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)])
                .split(frame.area());
            self.render_tab_bar(frame, chunks[0]);
            if term_max {
                if let Some(t) = self.terminal.as_mut() {
                    t.render(frame, chunks[1], self.term_focused);
                }
            } else {
                self.chat.lock().unwrap().render(
                    frame,
                    chunks[1],
                    self.chat_focused,
                    &mut self.chat_view,
                );
            }
            if self.help_open {
                render_help_overlay(
                    frame,
                    &self.global_help(),
                    &self.tabs[self.active].help_sections(),
                    &self.help_filter,
                    self.help_filter_active,
                    self.help_scroll,
                );
            }
            if self.process_open {
                self.process_view.render(frame, frame.area(), &self.sysmon);
            }
            if let Some(state) = self.palette.as_ref() {
                render_palette_overlay(frame, state);
            }
            return;
        }

        let bottom_h: u16 = if term_visible {
            16
        } else {
            match self.chat_state {
                ChatState::Collapsed => 1,
                ChatState::Normal => self.chat.lock().unwrap().height(),
                ChatState::Maximized => unreachable!(),
            }
        };
        let hint_spans = self.hint_spans();
        let hint_h = hint_height(&hint_spans, frame.area().width);
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(hint_h),
            Constraint::Length(bottom_h),
        ])
        .split(frame.area());

        self.render_tab_bar(frame, chunks[0]);
        self.tabs[self.active].render(frame, chunks[1]);
        frame.render_widget(
            Paragraph::new(Line::from(hint_spans)).wrap(Wrap { trim: false }),
            chunks[2],
        );
        if term_visible {
            if let Some(t) = self.terminal.as_mut() {
                t.render(frame, chunks[3], self.term_focused);
            }
        } else if self.chat_state == ChatState::Collapsed {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        " chat collapsed ",
                        Style::default().fg(Color::DarkGray).italic(),
                    ),
                    Span::styled(
                        "— <leader>c cycles · <leader>s terminal · i to focus chat",
                        Style::default().fg(Color::DarkGray),
                    ),
                ])),
                chunks[3],
            );
        } else {
            self.chat.lock().unwrap().render(
                frame,
                chunks[3],
                self.chat_focused,
                &mut self.chat_view,
            );
        }

        if self.help_open {
            render_help_overlay(
                frame,
                &self.global_help(),
                &self.tabs[self.active].help_sections(),
                &self.help_filter,
                self.help_filter_active,
                self.help_scroll,
            );
        }
        if self.process_open {
            self.process_view.render(frame, frame.area(), &self.sysmon);
        }
        if let Some(state) = self.palette.as_ref() {
            render_palette_overlay(frame, state);
        }
    }

    fn hint_spans(&self) -> Vec<Span<'static>> {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let push = |key: &str, desc: &str, sep: bool, spans: &mut Vec<Span<'static>>| {
            if sep && !spans.is_empty() {
                spans.push(Span::styled(" · ", Style::default().fg(Color::DarkGray)));
            }
            spans.push(Span::styled(
                key.to_string(),
                Style::default().fg(Color::LightMagenta),
            ));
            spans.push(Span::styled(
                format!(": {desc}"),
                Style::default().fg(Color::DarkGray),
            ));
        };

        if self.term_focused {
            push("Esc", "hide terminal", true, &mut spans);
        } else if self.chat_focused {
            push("Esc", "leave chat", true, &mut spans);
            push("Enter", "send", true, &mut spans);
        } else if self.tabs[self.active].captures_input() {
            for (k, d) in self.tabs[self.active].hints() {
                push(k, d, true, &mut spans);
            }
        } else {
            push("?", "help", true, &mut spans);
            push("q", "quit", true, &mut spans);
            push("i", "chat", true, &mut spans);
            push("␣c", "chat size", true, &mut spans);
            push("␣s", "term size", true, &mut spans);
            push("~", "system", true, &mut spans);
            push("!", "shell", true, &mut spans);
            push("Tab", "cycle", true, &mut spans);
            spans.push(Span::styled("  │  ", Style::default().fg(Color::DarkGray)));
            for (k, d) in self.tabs[self.active].hints() {
                push(k, d, true, &mut spans);
            }
        }
        spans
    }

    fn global_help(&self) -> Vec<HelpSection> {
        global_help_sections()
    }

    fn render_tab_bar(&self, frame: &mut Frame, area: Rect) {
        let titles: Vec<Line> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| Line::from(format!(" {} {} ", i + 1, t.name())))
            .collect();
        // Reserve space on the right for the wordmark sigil when the
        // terminal is wide enough; otherwise let the tabs take it all.
        let mark_w = WORDMARK.chars().count() as u16 + 1;
        let (tabs_area, mark_area) = if area.width > mark_w + 20 {
            let chunks =
                Layout::horizontal([Constraint::Fill(1), Constraint::Length(mark_w)]).split(area);
            (chunks[0], Some(chunks[1]))
        } else {
            (area, None)
        };
        let tabs = Tabs::new(titles)
            .select(self.active)
            .block(Block::new())
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(
                Style::default()
                    .add_modifier(Modifier::BOLD)
                    .fg(Color::Black)
                    .bg(Color::LightMagenta),
            );
        frame.render_widget(tabs, tabs_area);
        if let Some(mark_area) = mark_area {
            frame.render_widget(
                Paragraph::new(Line::from(WORDMARK).style(Style::default().fg(Color::DarkGray))),
                mark_area,
            );
        }
    }

    fn handle_event(&mut self, evt: &Event) {
        let Event::Key(key) = evt else { return };
        if !key.is_press() {
            return;
        }

        if self.process_open {
            match self.process_view.handle_event(evt, &self.sysmon) {
                ProcessOutcome::Continue => {}
                ProcessOutcome::Close => self.process_open = false,
            }
            return;
        }

        if self.help_open {
            self.handle_help_key(*key);
            return;
        }

        if self.palette.is_some() {
            self.handle_palette_key(*key);
            return;
        }

        if self.term_focused {
            // Esc is the single-key escape hatch: hide the terminal
            // entirely and return focus to whatever tab/chat the user
            // came from. The earlier "Esc un-focuses, ` cycles" model
            // was undiscoverable (` while focused gets typed into the
            // shell, not consumed by the toggle) and stranded users
            // in an un-focused-visible state with no clear exit.
            if matches!(key.code, KeyCode::Esc) {
                self.terminal_state = TerminalState::Hidden;
                self.term_focused = false;
                return;
            }
            if let Some(term) = self.terminal.as_mut() {
                term.handle_event(evt);
            }
            return;
        }

        if self.chat_focused {
            if matches!(key.code, KeyCode::Esc) {
                self.chat_focused = false;
                return;
            }
            let active = self.active;
            let tabs = &self.tabs;
            self.chat.lock().unwrap().handle_event(
                evt,
                || tabs[active].chat_context(),
                &mut self.chat_view,
            );
            return;
        }

        // Tab navigation that works even when the active tab captures
        // input (editor with buffers open, HTTP with the body prompt,
        // notes editing modal, …). Alt-modified so edtui / text inputs
        // don't eat them. Without this the only way out of a buffer-
        // open editor is `<leader> 1..9` which is hard to discover.
        if matches!(key.modifiers, KeyModifiers::ALT) {
            match key.code {
                KeyCode::Char(c @ '1'..='9') => {
                    let idx = (c as usize) - ('1' as usize);
                    if idx < self.tabs.len() {
                        self.active = idx;
                    }
                    return;
                }
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.open_palette();
                    return;
                }
                KeyCode::Tab => {
                    self.active = (self.active + 1) % self.tabs.len();
                    return;
                }
                KeyCode::BackTab => {
                    self.active =
                        (self.active + self.tabs.len() - 1) % self.tabs.len();
                    return;
                }
                _ => {}
            }
        }

        // Let user-keymap globals fire even when the active tab
        // captures input — but only for keys that text editors
        // don't eat (F-keys, Ctrl/Alt chords). Plain letters /
        // digits are reserved for the tab's own dispatch even if
        // the user mapped them, so a remap of `a → help` doesn't
        // break typing inside an editor buffer.
        if self.tabs[self.active].captures_input() {
            let is_safe_global = matches!(key.code, KeyCode::F(_))
                || key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
            if is_safe_global {
                if let Some(action) = self.keymap.lookup_global(key) {
                    self.dispatch_action(action);
                    return;
                }
            }
            self.tabs[self.active].handle_event(evt);
            return;
        }

        // Global leader chord. Only reachable when the active tab
        // isn't capturing input — inside an editor buffer the editor
        // owns `<leader>` and posts a `TabAction` back to us instead,
        // so the same chord works everywhere without the shell ever
        // stealing a space the user meant to type.
        if std::mem::take(&mut self.leader_pending) {
            match key.code {
                KeyCode::Char('c') => self.cycle_chat_state(),
                KeyCode::Char('s') => self.cycle_terminal_state(),
                // Anything else cancels the chord. The key is then
                // dropped rather than re-dispatched, so a mistyped
                // chord can't fire something destructive.
                _ => {}
            }
            return;
        }
        if key.code == KeyCode::Char(self.leader)
            && !self.tabs[self.active].reserves_key(&key.code)
        {
            self.leader_pending = true;
            return;
        }

        match key.code {
            KeyCode::Char('?') => self.help_open = true,
            KeyCode::Char('~') => self.process_open = true,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('i') => self.focus_chat(),
            KeyCode::Char('\\') => self.cycle_chat_state(),
            KeyCode::Char('`') => self.cycle_terminal_state(),
            KeyCode::Char('!') => self.pending_shell = true,
            KeyCode::Tab => self.active = (self.active + 1) % self.tabs.len(),
            KeyCode::BackTab => {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len()
            }
            KeyCode::Char(c @ '1'..='9') => {
                let idx = (c as usize) - ('1' as usize);
                if idx < self.tabs.len() {
                    self.active = idx;
                }
            }
            _ => {
                // No built-in matched. Try the user keymap (additive
                // only — built-ins always run first). Anything still
                // unhandled goes to the active tab.
                if let Some(action) = self.keymap.lookup_global(key) {
                    self.dispatch_action(action);
                } else {
                    self.tabs[self.active].handle_event(evt);
                }
            }
        }
    }

    /// Run a keymap action. Mirrors the built-in arms in `handle_event`
    /// — keep the two in sync.
    /// Key dispatch while the `?` overlay is open. `/` toggles
    /// the filter-input mode; while active, plain chars extend
    /// the query; Backspace truncates; Esc/Enter exits input
    /// mode. Outside input mode, j/k scroll, Esc clears the
    /// filter (or closes on the second tap), any other key
    /// closes the overlay.
    fn handle_help_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        if self.help_filter_active {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    self.help_filter_active = false;
                }
                KeyCode::Backspace => {
                    self.help_filter.pop();
                    self.help_scroll = 0;
                }
                KeyCode::Char(c) => {
                    self.help_filter.push(c);
                    self.help_scroll = 0;
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('/') => {
                self.help_filter_active = true;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.help_scroll = self.help_scroll.saturating_add(1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.help_scroll = 0;
            }
            KeyCode::PageDown => {
                self.help_scroll = self.help_scroll.saturating_add(10);
            }
            KeyCode::PageUp => {
                self.help_scroll = self.help_scroll.saturating_sub(10);
            }
            KeyCode::Esc => {
                // Two-stage Esc: first clears an active filter,
                // second closes the overlay. Lets the user reset
                // the search without losing their place.
                if !self.help_filter.is_empty() {
                    self.help_filter.clear();
                    self.help_scroll = 0;
                } else {
                    self.close_help();
                }
            }
            // Any other key closes — matches the prior "tap any key
            // to dismiss" muscle memory.
            _ => self.close_help(),
        }
    }

    fn close_help(&mut self) {
        self.help_open = false;
        self.help_filter.clear();
        self.help_filter_active = false;
        self.help_scroll = 0;
    }

    fn dispatch_action(&mut self, action: Action) {
        match action {
            Action::Help => self.help_open = true,
            Action::Process => self.process_open = true,
            Action::Quit => self.quit = true,
            Action::ChatFocus => self.focus_chat(),
            Action::ChatCycle => self.cycle_chat_state(),
            Action::TerminalCycle => self.cycle_terminal_state(),
            Action::ShellSuspend => self.pending_shell = true,
            Action::TabNext => self.active = (self.active + 1) % self.tabs.len(),
            Action::TabPrev => {
                self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
            }
            Action::Tab(n) => {
                let idx = (n as usize).saturating_sub(1);
                if idx < self.tabs.len() {
                    self.active = idx;
                }
            }
            Action::Palette => self.open_palette(),
        }
    }

    /// `i` — focus the chat input. If the chat is collapsed, expand it
    /// to Normal first so the input has somewhere to draw.
    fn focus_chat(&mut self) {
        if self.chat_state == ChatState::Collapsed {
            self.chat_state = ChatState::Normal;
        }
        // Hide the inline terminal so chat actually shows up.
        if self.terminal.is_some() && self.terminal_state != TerminalState::Hidden {
            self.terminal_state = TerminalState::Hidden;
            self.term_focused = false;
        }
        self.chat_focused = true;
    }

    /// `\` — cycle chat: Collapsed → Normal → Maximized → Collapsed.
    fn cycle_chat_state(&mut self) {
        self.chat_state = match self.chat_state {
            ChatState::Collapsed => ChatState::Normal,
            ChatState::Normal => ChatState::Maximized,
            ChatState::Maximized => ChatState::Collapsed,
        };
        if self.chat_state == ChatState::Collapsed {
            self.chat_focused = false;
        }
        // Bringing chat forward: hide the terminal layer so chat is visible.
        if self.terminal.is_some() && self.terminal_state != TerminalState::Hidden {
            self.terminal_state = TerminalState::Hidden;
            self.term_focused = false;
        }
    }

    /// `` ` `` — cycle inline terminal: Hidden → Normal → Maximized → Hidden.
    /// Spawns the pty lazily on the first transition out of Hidden; never
    /// drops the [`TerminalPane`] while the pty is alive, so going back to
    /// Hidden preserves the inner shell's state (history, cwd, scrollback).
    fn cycle_terminal_state(&mut self) {
        if self.terminal.is_none() {
            match TerminalPane::spawn(14, 80, &self.ctx) {
                Ok(t) => self.terminal = Some(t),
                Err(_) => return,
            }
            self.terminal_state = TerminalState::Normal;
            self.term_focused = true;
            self.chat_focused = false;
            return;
        }
        self.terminal_state = match self.terminal_state {
            TerminalState::Hidden => {
                self.term_focused = true;
                self.chat_focused = false;
                TerminalState::Normal
            }
            TerminalState::Normal => {
                self.term_focused = true;
                self.chat_focused = false;
                TerminalState::Maximized
            }
            TerminalState::Maximized => {
                self.term_focused = false;
                TerminalState::Hidden
            }
        };
    }
}

fn render_help_overlay(
    frame: &mut Frame,
    global: &[HelpSection],
    tab: &[HelpSection],
    filter: &str,
    filter_active: bool,
    scroll: u16,
) {
    let area = centered_rect(frame.area(), 70, 80);
    frame.render_widget(Clear, area);

    let title_text = if filter.is_empty() {
        " keybindings — / to filter · j/k scroll · Esc/any key close ".to_string()
    } else {
        format!(
            " keybindings — filter: {filter}{}  · Esc to clear ",
            if filter_active { "_" } else { "" }
        )
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title_text,
            Style::default().fg(Color::LightMagenta).bold(),
        ))
        .border_style(Style::default().fg(Color::LightMagenta));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Body layout: optional filter-prompt row at the top when
    // input mode is active, then the scrollable body.
    let body_area = if filter_active {
        let chunks = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)])
            .split(inner);
        let prompt = Line::from(vec![
            Span::styled(" / ", Style::default().fg(Color::Black).bg(Color::LightCyan).bold()),
            Span::raw(" "),
            Span::styled(filter.to_string(), Style::default().fg(Color::White).bold()),
            Span::styled("_", Style::default().fg(Color::LightCyan).bold()),
        ]);
        frame.render_widget(Paragraph::new(prompt), chunks[0]);
        chunks[1]
    } else {
        inner
    };

    let needle = filter.to_lowercase();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut total_matched = 0usize;
    let mut emit = |sections: &[HelpSection], lines: &mut Vec<Line<'static>>| {
        for section in sections {
            // Filter bindings first; drop the section entirely if
            // nothing matched so the user doesn't see empty headers.
            let kept: Vec<&(&'static str, &'static str)> = section
                .bindings
                .iter()
                .filter(|(k, d)| {
                    if needle.is_empty() {
                        true
                    } else {
                        k.to_lowercase().contains(&needle)
                            || d.to_lowercase().contains(&needle)
                            || section.title.to_lowercase().contains(&needle)
                    }
                })
                .collect();
            if kept.is_empty() {
                continue;
            }
            total_matched += kept.len();
            lines.push(Line::from(Span::styled(
                section.title.to_string(),
                Style::default().fg(Color::LightCyan).bold(),
            )));
            for (key, desc) in kept {
                lines.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(
                        format!("{:<14}", key),
                        Style::default().fg(Color::LightMagenta),
                    ),
                    Span::raw("  "),
                    Span::styled(desc.to_string(), Style::default().fg(Color::Gray)),
                ]));
            }
            lines.push(Line::raw(""));
        }
    };
    emit(global, &mut lines);
    emit(tab, &mut lines);
    if !needle.is_empty() && total_matched == 0 {
        lines.push(Line::from(Span::styled(
            format!("  (no bindings match `{filter}`)"),
            Style::default().fg(Color::DarkGray),
        )));
    }

    // Clamp scroll so we don't blank the body past the end.
    let max_scroll = lines.len().saturating_sub(body_area.height as usize) as u16;
    let scroll = scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .scroll((scroll, 0))
            .wrap(Wrap { trim: false }),
        body_area,
    );
}

/// Render the cross-app command palette overlay. Layout mirrors the
/// `?` help overlay (centered rect, title border, inline filter row,
/// scrollable body, footer) but with a fuzzy-filtered list of
/// [`crate::palette::PaletteEntry`] rows.
fn render_palette_overlay(frame: &mut Frame, state: &PaletteState) {
    let area = centered_rect(frame.area(), 70, 70);
    frame.render_widget(Clear, area);

    let title = format!(" command palette · {} matches ", state.filtered.len());
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            title,
            Style::default().fg(Color::LightCyan).bold(),
        ))
        .border_style(Style::default().fg(Color::LightCyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .split(inner);

    let prompt = Line::from(vec![
        Span::styled(" › ", Style::default().fg(Color::LightCyan).bold()),
        Span::styled(state.query.clone(), Style::default().fg(Color::White).bold()),
        Span::styled("_", Style::default().fg(Color::LightCyan).bold()),
    ]);
    frame.render_widget(Paragraph::new(prompt), chunks[0]);

    let body_h = chunks[1].height as usize;
    let total = state.filtered.len();
    let scroll = if total <= body_h {
        0
    } else {
        // Keep the cursor visible — clamp scroll so cursor sits at
        // body_h/2 when possible, then within bounds at the edges.
        let half = body_h / 2;
        state.cursor.saturating_sub(half).min(total - body_h)
    };

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(body_h);
    for (fil_idx, &idx) in state.filtered.iter().enumerate().skip(scroll).take(body_h) {
        let Some(entry) = state.entries.get(idx) else { continue };
        let selected = fil_idx == state.cursor;
        let arrow = if selected { "▶ " } else { "  " };
        let label_style = if selected {
            Style::default().fg(Color::Black).bg(Color::LightCyan).bold()
        } else {
            Style::default().fg(Color::White)
        };
        let hint_style = if selected {
            Style::default().fg(Color::Black).bg(Color::LightCyan)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let arrow_style = if selected {
            Style::default().fg(Color::LightMagenta).bold()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        lines.push(Line::from(vec![
            Span::styled(arrow.to_string(), arrow_style),
            Span::styled(entry.label.clone(), label_style),
            Span::raw("  "),
            Span::styled(entry.hint.clone(), hint_style),
        ]));
    }
    if state.filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no matches)",
            Style::default().fg(Color::DarkGray),
        )));
    }

    frame.render_widget(Paragraph::new(lines), chunks[1]);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " type to filter · ↑↓ navigate · Enter run · Esc cancel ",
            Style::default().fg(Color::DarkGray),
        ))),
        chunks[2],
    );
}

/// Total visible width (in cells) of the hint-bar spans, divided by the
/// terminal width and clamped, so the bar wraps onto extra rows when long
/// instead of getting truncated. Capped at 3 to keep the body generous.
fn hint_height(spans: &[Span<'_>], term_width: u16) -> u16 {
    if term_width == 0 {
        return 1;
    }
    let total: u16 = spans
        .iter()
        .map(|s| {
            // Use char count rather than byte len so multi-byte glyphs
            // (·, │, ⌃, …) don't over-estimate.
            u16::try_from(s.content.chars().count()).unwrap_or(u16::MAX)
        })
        .fold(0u16, |a, b| a.saturating_add(b));
    let needed = total.div_ceil(term_width).max(1);
    needed.min(3)
}

/// Static keymap reference shown in the `?` overlay. Pulled out of `App`
/// so `build_help_text` can stitch it into the chat agent's system prompt
/// without needing a constructed App.
fn global_help_sections() -> Vec<HelpSection> {
    vec![
        HelpSection {
            title: "Global",
            bindings: vec![
                ("?", "Toggle this help"),
                ("~", "Toggle system / process popup"),
                ("q", "Quit"),
                ("i", "Focus chat input"),
                ("Esc", "Defocus chat or terminal → return to tab"),
                (
                    "<leader> c",
                    "Cycle chat: collapsed → normal → maximized (also `\\`)",
                ),
                (
                    "<leader> s",
                    "Cycle terminal: hidden → normal → maximized, state preserved (also `` ` ``)",
                ),
                ("!", "Suspend to $SHELL (exit shell to return)"),
                ("Tab / S-Tab", "Cycle tabs"),
                ("1..9", "Jump to tab N"),
                ("Alt+P", "Open the cross-app command palette (works from anywhere)"),
            ],
        },
        HelpSection {
            title: "System popup (~)",
            bindings: vec![
                ("j / k", "Select process"),
                ("/", "Filter (Esc/Enter exits filter input)"),
                ("K", "Kill selected (with y/N confirm)"),
                ("g", "Toggle CPU/Mem sparkline focus"),
                ("~ / Esc", "Close popup"),
            ],
        },
        HelpSection {
            title: "Chat (when focused)",
            bindings: vec![
                ("Enter", "Send"),
                ("Esc", "Leave chat input"),
            ],
        },
        HelpSection {
            title: "Terminal (when focused)",
            bindings: vec![
                ("Esc", "Leave terminal (stays open)"),
                ("`", "Close terminal"),
                ("(any)", "Forwarded to the inner shell"),
            ],
        },
    ]
}

/// Build a markdown-style reference block from the global keymap and every
/// tab's `help_sections()`. Used as the system prompt for the chat agent
/// so "how do I make a PR?" / "how do I fold a hunk?" type questions get
/// answered with the actual current keybindings instead of stale training
/// data. Cheap to call once at startup; the result is interned in an
/// `Arc<String>` and reused for every prompt.
fn build_help_text(tabs: &[Box<dyn Tab>]) -> String {
    let mut out = String::new();
    out.push_str("# kludge — terminal workbench\n\n");
    out.push_str(
        "You are an assistant embedded in `kludge`, a Ratatui-based terminal app with \
         multiple tabs (Files, HTTP, Editor, Git, DB) and a chat pane (you). When the \
         user asks how to do something inside kludge, answer using the keybindings and \
         tab descriptions below — they are the *current* truth. For coding/refactor \
         tasks the user may have other agents configured (claude, copilot, aider); the \
         router decides which agent handles each turn, so you only see the prompts the \
         router routed to you.\n\n",
    );
    out.push_str("## Tabs\n");
    for t in tabs {
        out.push_str(&format!("- {}\n", t.name()));
    }
    out.push('\n');
    let global = global_help_sections();
    out.push_str("## Global keys\n");
    write_help_sections(&mut out, &global);
    for (i, t) in tabs.iter().enumerate() {
        let sections = t.help_sections();
        if sections.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {} tab (#{})\n", t.name(), i + 1));
        write_help_sections(&mut out, &sections);
    }
    out
}

fn write_help_sections(out: &mut String, sections: &[HelpSection]) {
    for s in sections {
        out.push_str(&format!("### {}\n", s.title));
        for (key, desc) in &s.bindings {
            out.push_str(&format!("- `{key}` — {desc}\n"));
        }
    }
}

fn centered_rect(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let v = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(Flex::Center)
        .split(area)[0];
    Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(Flex::Center)
        .split(v)[0]
}

