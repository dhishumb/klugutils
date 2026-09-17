use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyModifiers};
use kludge_ipc::ClientOp;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Tabs},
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
    help::HelpState,
    frontend::Frontend,
    keymaps::{Action, KeyMap},
    palette::{self, PaletteKind, PaletteState},
    process_view::{ProcessOutcome, ProcessView},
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
    /// The `?` keybinding modal. `Some` while open; rebuilt on each
    /// open so it picks up the active tab's bindings.
    help: Option<HelpState>,
    /// The modal's embedded corpus, kept across opens so `?` doesn't
    /// re-embed every binding each time — ~65 remote calls otherwise.
    help_semantic: Arc<Mutex<crate::help::SemanticState>>,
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
    /// Directory / shell this session was launched from. Seeded from
    /// the process environment in standalone mode; under the daemon
    /// each attached client supplies its own.
    ctx: SessionCtx,
    /// Embedding client for the `?` modal's semantic pass. Shared with
    /// the coder index — one model, not one per consumer.
    embed: Arc<kludge_agents::embeddings::EmbeddingClient>,
    /// Runtime handle, for the modal's background embedding work.
    rt: tokio::runtime::Handle,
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
        let rt_handle = rt.clone();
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
        tabs.push(Box::new(ExplorerTab::new(
            picker,
            lsp.clone(),
            ctx.clone(),
            docs.clone(),
        )));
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
        chat.lock().unwrap_or_else(|e| e.into_inner()).set_help_text(help_text);
        let chat_view = ChatView::new(ctx.clone());
        // A fresh session starts where its terminal was launched, not
        // where some other terminal last was.
        //
        // The old single-process build restored the last project from a
        // shared `session/v1` blob so relaunching came back where you
        // left off. Under the daemon that's wrong twice over: a new
        // terminal in repo B would open repo A's files (whichever
        // session quit last wrote the blob), and auto-opening a large
        // project on every new terminal kicks off an LSP spawn plus a
        // full coder-index walk — which is what melts the CPU on a big
        // work repo. "Come back where you left off" is now served by
        // the session outliving its client (`kludge --attach`), not by
        // replaying a blob into a fresh one.
        //
        // So: the editor starts empty and the explorer in `ctx.cwd()`
        // (seeded in their constructors). Open a file or `:wload` a
        // workspace to establish a project for *this* terminal.
        let active = 0;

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
            help: None,
            help_semantic: Arc::new(Mutex::new(crate::help::SemanticState::default())),
            pending_shell: false,
            sysmon,
            process_view: ProcessView::new(),
            process_open: false,
            keymap,
            palette: None,
            embed: embed_client,
            rt: rt_handle,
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
        // Flush the editor's current auto-workspace so `editor/workspaces`
        // reflects the latest buffer set + layout — that's what `:wload`
        // and a re-attach read back. The old cross-restart `session/v1`
        // blob is gone: under the daemon a session is restored by
        // staying alive and reattaching, not by replaying a blob into a
        // fresh one (see `new_session`).
        if let Some(&idx) = self.roles.get(&TabRole::Editor) {
            if let Some(ed) = self.tabs[idx]
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<EditorTab>())
            {
                ed.checkpoint();
            }
        }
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
        // Only redraw when something changed, or changed recently. An
        // idle window then renders zero times a second instead of ten —
        // which, multiplied across several attached clients each holding
        // a syntax-highlighted buffer, is the difference between a quiet
        // machine and a pegged one. The settle window keeps painting for
        // a beat after activity so async results that land just after a
        // keystroke (LSP diagnostics, a completing turn) still appear.
        const SETTLE: Duration = Duration::from_millis(1500);
        let mut last_change = std::time::Instant::now();
        while !self.quit && !fe.finished() {
            if let Some(term) = self.terminal.as_mut()
                && term.pump()
            {
                self.terminal = None;
                self.term_focused = false;
            }
            // Advance async state every iteration, independent of
            // rendering: chat drains its channels, the active tab drains
            // LSP / DAP / grep and adopts shared-document edits. This is
            // what lets us skip the *draw* while still keeping state
            // live (a token streaming in, another window's edit landing).
            let chat_active = {
                let mut chat = self.chat.lock().unwrap_or_else(|e| e.into_inner());
                chat.tick(&mut self.chat_view);
                chat.has_activity()
            };
            let tab_active = self.tabs[self.active].poll();
            if chat_active || tab_active {
                last_change = std::time::Instant::now();
            }

            // Draw when a repaint is owed (attach/resize), while the
            // system popup is animating, or within the settle window of
            // the last change. Otherwise the frame is identical to the
            // last one, so skip it.
            let owed = fe.redraw_requested();
            let dirty =
                owed || self.process_open || last_change.elapsed() < SETTLE;
            if fe.attached() && dirty {
                fe.draw(self)?;
            }

            if let Some(evt) = fe.next_event(Duration::from_millis(100))? {
                self.handle_event(&evt);
                last_change = std::time::Instant::now();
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
                // Handling an action changes state (and a suspend/fzf op
                // leaves the client's screen scribbled), so keep drawing.
                last_change = std::time::Instant::now();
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
                        self.open_help();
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
                        self.chat.lock().unwrap_or_else(|e| e.into_inner()).start_background_index(root);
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
                self.chat.lock().unwrap_or_else(|e| e.into_inner()).render(
                    frame,
                    chunks[1],
                    self.chat_focused,
                    &mut self.chat_view,
                );
            }
            if let Some(help) = self.help.as_mut() {
                help.render(frame);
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
                ChatState::Normal => self.chat.lock().unwrap_or_else(|e| e.into_inner()).height(),
                ChatState::Maximized => unreachable!(),
            }
        };
        // No hint bar: the key reference lives in the `?` modal, which
        // can hold far more than a row of chips ever could. The row is
        // given back to the tab.
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(bottom_h),
        ])
        .split(frame.area());

        self.render_tab_bar(frame, chunks[0]);
        self.tabs[self.active].render(frame, chunks[1]);
        if term_visible {
            if let Some(t) = self.terminal.as_mut() {
                t.render(frame, chunks[2], self.term_focused);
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
                chunks[2],
            );
        } else {
            self.chat.lock().unwrap_or_else(|e| e.into_inner()).render(
                frame,
                chunks[2],
                self.chat_focused,
                &mut self.chat_view,
            );
        }

        if let Some(help) = self.help.as_mut() {
            help.render(frame);
        }
        if self.process_open {
            self.process_view.render(frame, frame.area(), &self.sysmon);
        }
        if let Some(state) = self.palette.as_ref() {
            render_palette_overlay(frame, state);
        }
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

        if self.help.is_some() {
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
            self.chat.lock().unwrap_or_else(|e| e.into_inner()).handle_event(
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

        // Global leader chord (default: Space), on tabs that don't
        // capture input. Inside an editor buffer the editor owns
        // `<leader>` in normal mode and posts a `TabAction` back, so
        // the toggle works there too.
        //
        // The leader is speculative: pressing it arms `leader_pending`
        // and we wait for the next key. `c`/`s` toggle chat/terminal;
        // anything else means the leader was *not* a chord prefix, so
        // we replay it to the active tab as its own binding (Space =
        // "mark" on the Files tab) and then let the key that followed
        // be handled normally. That's why a lone Space still selects —
        // it just resolves on your next keystroke, with no timeout.
        match resolve_leader(self.leader_pending, self.leader, key.code, key.modifiers) {
            LeaderOutcome::CycleChat => {
                self.leader_pending = false;
                self.cycle_chat_state();
                return;
            }
            LeaderOutcome::CycleTerminal => {
                self.leader_pending = false;
                self.cycle_terminal_state();
                return;
            }
            LeaderOutcome::Arm => {
                self.leader_pending = true;
                return;
            }
            LeaderOutcome::ReplayLeaderThenArm => {
                // Leader pressed twice: the first was "just select",
                // the second re-arms. Deliver one leader keystroke to
                // the tab (Space = mark on Files), stay armed.
                self.replay_leader_to_tab();
                self.leader_pending = true;
                return;
            }
            LeaderOutcome::ReplayLeaderThenKey => {
                // Leader then a non-chord key: the leader was the tab's
                // own binding; replay it, then fall through so this key
                // is handled too.
                self.leader_pending = false;
                self.replay_leader_to_tab();
                // fall through to normal handling of `key`
            }
            LeaderOutcome::PassThrough => {
                self.leader_pending = false;
            }
        }

        match key.code {
            KeyCode::Char('?') => self.open_help(),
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
    /// Open the `?` modal, built fresh so it reflects the active tab.
    fn open_help(&mut self) {
        self.help = Some(HelpState::new(
            self.global_help(),
            self.tabs[self.active].help_sections(),
            self.tabs[self.active].name(),
            self.tabs[self.active].hints(),
            Some(self.embed.clone()),
            Some(self.rt.clone()),
            self.help_semantic.clone(),
        ));
    }

    /// Keys while the `?` modal is open. Typing filters; Esc clears the
    /// query, then closes on a second press.
    fn handle_help_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        let Some(help) = self.help.as_mut() else { return };
        match key.code {
            KeyCode::Esc => {
                if !help.clear_query() {
                    self.help = None;
                }
            }
            KeyCode::Char('?') if help.query.is_empty() => self.help = None,
            KeyCode::Down => help.move_cursor(1),
            KeyCode::Up => help.move_cursor(-1),
            KeyCode::PageDown => help.move_cursor(10),
            KeyCode::PageUp => help.move_cursor(-10),
            // Categories are only navigable while browsing — with a
            // query up, results span every category at once.
            KeyCode::Left if help.query.is_empty() => help.move_category(-1),
            KeyCode::Right if help.query.is_empty() => help.move_category(1),
            KeyCode::Tab => help.move_category(1),
            KeyCode::BackTab => help.move_category(-1),
            KeyCode::Backspace => help.pop_query(),
            KeyCode::Char(c) => help.push_query(c),
            _ => {}
        }
    }

    fn dispatch_action(&mut self, action: Action) {
        match action {
            Action::Help => self.open_help(),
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
    /// Deliver a single leader keypress to the active tab as its own
    /// binding (Space = "mark" on the Files tab). Used when a leader
    /// press turned out not to start a chat/terminal chord.
    fn replay_leader_to_tab(&mut self) {
        let ev = Event::Key(crossterm::event::KeyEvent::new(
            KeyCode::Char(self.leader),
            KeyModifiers::NONE,
        ));
        self.tabs[self.active].handle_event(&ev);
    }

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

/// Static keymap reference shown in the `?` overlay. Pulled out of `App`
/// so `build_help_text` can stitch it into the chat agent's system prompt
/// without needing a constructed App.
/// What a keypress means for the global `<leader>` chord.
///
/// Pure so the state machine can be unit-tested without a live `App`
/// (the interactive path is at the mercy of terminal quirks — stray
/// bytes from the image-capability probe, event batching — that make
/// black-box testing unreliable).
///
/// The contract, matching the way a vim leader behaves for a user:
/// pressing the leader arms a pending state; the *next* key decides.
/// `c`/`s` are the chord; the leader again means "the first press was
/// just the tab's own key, and here's another"; anything else means
/// the leader was the tab's key and this keypress is unrelated.
#[derive(Debug, PartialEq, Eq)]
enum LeaderOutcome {
    CycleChat,
    CycleTerminal,
    /// Arm the pending state; wait for the next key.
    Arm,
    /// Replay the leader to the tab, then re-arm (leader pressed twice).
    ReplayLeaderThenArm,
    /// Replay the leader to the tab, then handle this key normally.
    ReplayLeaderThenKey,
    /// Not leader-related; handle this key normally.
    PassThrough,
}

fn resolve_leader(
    pending: bool,
    leader: char,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> LeaderOutcome {
    let is_leader = code == KeyCode::Char(leader) && modifiers.is_empty();
    if pending {
        match code {
            KeyCode::Char('c') => LeaderOutcome::CycleChat,
            KeyCode::Char('s') => LeaderOutcome::CycleTerminal,
            _ if is_leader => LeaderOutcome::ReplayLeaderThenArm,
            _ => LeaderOutcome::ReplayLeaderThenKey,
        }
    } else if is_leader {
        LeaderOutcome::Arm
    } else {
        LeaderOutcome::PassThrough
    }
}

#[cfg(test)]
mod leader_tests {
    use super::*;

    const SP: char = ' ';
    fn ch(c: char) -> KeyCode {
        KeyCode::Char(c)
    }
    fn none() -> KeyModifiers {
        KeyModifiers::NONE
    }

    #[test]
    fn leader_then_c_cycles_chat() {
        assert_eq!(resolve_leader(false, SP, ch(' '), none()), LeaderOutcome::Arm);
        assert_eq!(resolve_leader(true, SP, ch('c'), none()), LeaderOutcome::CycleChat);
    }

    #[test]
    fn leader_then_s_cycles_terminal() {
        assert_eq!(resolve_leader(true, SP, ch('s'), none()), LeaderOutcome::CycleTerminal);
    }

    #[test]
    fn bare_leader_then_other_replays_then_handles_the_key() {
        // Space then j on Files: mark (replayed space) + move (j).
        assert_eq!(
            resolve_leader(true, SP, ch('j'), none()),
            LeaderOutcome::ReplayLeaderThenKey
        );
    }

    #[test]
    fn leader_twice_replays_then_rearms() {
        assert_eq!(
            resolve_leader(true, SP, ch(' '), none()),
            LeaderOutcome::ReplayLeaderThenArm
        );
    }

    #[test]
    fn c_without_a_pending_leader_is_not_a_toggle() {
        // Pressing c on its own must reach the tab, not open chat.
        assert_eq!(resolve_leader(false, SP, ch('c'), none()), LeaderOutcome::PassThrough);
    }

    #[test]
    fn leader_with_a_modifier_is_not_the_leader() {
        // Ctrl+Space is not a leader press.
        assert_eq!(
            resolve_leader(false, SP, ch(' '), KeyModifiers::CONTROL),
            LeaderOutcome::PassThrough
        );
    }

    #[test]
    fn a_non_space_leader_works_too() {
        assert_eq!(resolve_leader(false, ',', ch(','), none()), LeaderOutcome::Arm);
        assert_eq!(resolve_leader(true, ',', ch('c'), none()), LeaderOutcome::CycleChat);
    }
}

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

