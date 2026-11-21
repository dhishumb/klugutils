//! The "Esc gives the keys back" sweep (the stuck-input report: "I
//! pressed space and something else ... I could enter text but could
//! not get out of it").
//!
//! For every tab, in each state a user reaches with ordinary keys, and
//! for every second key K a keyboard sends, drive the leader then K
//! (`Space K`, `Space Space K`, `Space Space Space K`, `Space` with the
//! which-key sheet open then K, the pinned sheet then K), type `abc`,
//! press `Esc` three times, and require:
//!
//! - after every key, the keys sit on something drawn: no chat focus
//!   with the chat not on screen, no terminal focus with the terminal
//!   not on screen;
//! - the terminal was never handed to a child (`!`'s `$SHELL`, a tab's
//!   `SuspendAndRun`): there kludge sees no key at all, so its `Esc`
//!   means nothing - the report's stuck state. fzf (`FzfSelect`, the
//!   Files tab's `/`) is counted, not failed: `Esc` ends fzf;
//! - after the three `Esc`s nothing of the shell's holds the keys (chat
//!   / terminal focus, a pending leader, an open or pinned sheet, the
//!   quit confirm, a modal);
//! - and the probe works: `<leader>` + the next tab's digit brings it
//!   forward (the editor answers through its own leader) - or the tab
//!   is in a vim editor holding text whose screen names the way out
//!   (`:q!`): `Esc` keeping a dirty buffer open is the rule
//!   (`kludge_buffer::esc_closes`), and the Git commit / PR editors
//!   never close on `Esc` (it would have to pick commit or abort) -
//!   neither is a lost key while the way out is on screen.
//!
//! Deterministic: no sleeps, no clock waits (the which-key clock is run
//! by hand), no `poll_async` (no async result can land mid-sweep), no
//! process-wide counters. One test per tab plus one for the shell's own
//! states; a failure names the tab, the state, the keys and what held
//! them, with the bottom rows of a 120x40 render (drawn on a failure
//! only).
use super::test_support::*;
use super::*;
use crossterm::event::KeyEvent;

const NONE: KeyModifiers = KeyModifiers::NONE;

/// A frontend that records what the session asked the client's tty
/// for. Under the daemon each of these suspends the TUI and hands the
/// terminal to a child until it exits.
#[derive(Default)]
struct OpFe {
    ops: Vec<String>,
}

impl Frontend for OpFe {
    fn draw(&mut self, _: &mut App) -> std::io::Result<()> {
        Ok(())
    }
    fn next_event(&mut self, _: Duration) -> std::io::Result<Option<Event>> {
        Ok(None)
    }
    fn run_op(&mut self, op: ClientOp) -> std::io::Result<crate::frontend::OpOutcome> {
        let what = match op {
            ClientOp::SuspendAndRun { program, .. } => format!("SuspendAndRun({program})"),
            ClientOp::ShellSuspend { .. } => "ShellSuspend".to_string(),
            ClientOp::FzfSelect { .. } => "FzfSelect".to_string(),
        };
        self.ops.push(what);
        Ok(Default::default())
    }
}

/// Every second key the sweep tries: printable ASCII (Space included;
/// capitals with Shift, as a terminal reports them), then the named
/// keys and F1..F12.
fn second_keys() -> Vec<KeyEvent> {
    let mut keys: Vec<KeyEvent> = (0x20u8..=0x7e)
        .map(|b| {
            let c = b as char;
            let mods = if c.is_ascii_uppercase() {
                KeyModifiers::SHIFT
            } else {
                NONE
            };
            KeyEvent::new(KeyCode::Char(c), mods)
        })
        .collect();
    for code in [
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Tab,
        KeyCode::Backspace,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Up,
        KeyCode::Down,
    ] {
        keys.push(KeyEvent::new(code, NONE));
    }
    keys.push(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
    for n in 1..=12 {
        keys.push(KeyEvent::new(KeyCode::F(n), NONE));
    }
    keys
}

fn key_name(k: &KeyEvent) -> String {
    match k.code {
        KeyCode::Char(c) if c.is_whitespace() => "Space".into(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::F(n) => format!("F{n}"),
        other => format!("{other:?}"),
    }
}

/// How the leader is pressed before K.
#[derive(Clone, Copy, Debug)]
enum Lead {
    /// `Space K`.
    One,
    /// `Space Space K` (the tab group).
    Two,
    /// `Space Space Space K` (the session switcher).
    Three,
    /// `Space`, the which-key sheet opens (the clock run past
    /// `which_key_delay_ms` by hand), then K.
    SheetOpen,
    /// The sheet pinned (the palette's `keys`), then K.
    Pinned,
}

impl Lead {
    fn label(self) -> &'static str {
        match self {
            Lead::One => "Space",
            Lead::Two => "Space Space",
            Lead::Three => "Space Space Space",
            Lead::SheetOpen => "Space (sheet open)",
            Lead::Pinned => "(sheet pinned)",
        }
    }
}

const ALL_LEADS: &[Lead] = &[
    Lead::One,
    Lead::Two,
    Lead::Three,
    Lead::SheetOpen,
    Lead::Pinned,
];
const TYPED_LEADS: &[Lead] = &[Lead::One, Lead::Two, Lead::Three];

/// One state of a tab, entered from the tab at rest.
struct State {
    name: &'static str,
    enter: fn(&mut Rig),
    /// Whether the state was reached (a setup that silently missed it
    /// would sweep the wrong thing).
    reached: fn(&mut Rig) -> bool,
    leads: &'static [Lead],
}

/// Why a sequence failed.
enum Kept {
    /// The keys stayed away from the tab.
    Held(String),
    /// Unsaved text in a vim editor whose screen names `:q!`: kept
    /// open by design. Counted, not a failure.
    DirtyEditor,
}

struct Rig {
    services: Arc<Services>,
    dir: std::path::PathBuf,
    app: App,
    tab: usize,
    fe: OpFe,
    /// What took the keys away from kludge during this sequence.
    handed: Vec<String>,
    /// Keys after which the focus sat on something not drawn.
    invisible: Vec<String>,
    /// The tabs whose clipboard is the test's already.
    guarded: Vec<bool>,
    /// The Files tab's directory at rest: a sequence that walked it
    /// elsewhere (`h`) gets a fresh session, so no later key acts
    /// outside the test's directory.
    files_home: Option<std::path::PathBuf>,
    /// Sessions built (the first included).
    sessions: usize,
    /// Hand-offs to fzf (which `Esc` ends).
    fzf: usize,
    /// Time spent building sessions.
    rebuild_time: Duration,
}

fn quiet_config() -> Config {
    let mut c = Config::default();
    c.agents.clear();
    c.router.embeddings.backend = kludge_config::EmbeddingBackend::Disabled;
    c
}

/// A small hermetic workspace: a text file, a Rust file, a README and
/// (when `git` runs) a repository with one commit.
fn workspace(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("a.txt"), "hello\nworld\n").unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("README.md"), "# sweep\n").unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args([
                "-c",
                "user.name=sweep",
                "-c",
                "user.email=sweep@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    let _ = git(&["init", "-q", "-b", "main"])
        && git(&["add", "."])
        && git(&["commit", "-q", "-m", "init"]);
}

impl Rig {
    fn new(tab_name: &str) -> Self {
        // One level down: the Files tab lists the parent too, and the
        // temp root holds every other test's directory.
        let dir = crate::search::test_dir("escape-sweep").join("ws");
        workspace(&dir);
        let services = test_services_with(quiet_config());
        let app = test_app(services.clone(), dir.clone());
        let tab = app
            .tab_index(tab_name)
            .unwrap_or_else(|| panic!("no tab {tab_name}"));
        let mut rig = Rig {
            services,
            dir,
            guarded: vec![false; app.tabs.len()],
            app,
            tab,
            fe: OpFe::default(),
            handed: Vec::new(),
            invisible: Vec::new(),
            files_home: None,
            sessions: 1,
            fzf: 0,
            rebuild_time: Duration::ZERO,
        };
        rig.app.set_active(tab);
        rig.guard_clipboards();
        rig.files_home = rig.files_root();
        rig
    }

    /// A fresh session over the same services, the swept tab in front.
    fn rebuild(&mut self) {
        self.app = test_app(self.services.clone(), self.dir.clone());
        self.guarded = vec![false; self.app.tabs.len()];
        self.app.set_active(self.tab);
        self.guard_clipboards();
        self.handed.clear();
        self.invisible.clear();
        self.sessions += 1;
    }

    /// Every built tab's clipboard an in-memory one where the tab lets a
    /// test swap it: a sweep that yanks must not touch the user's.
    fn guard_clipboards(&mut self) {
        for i in 0..self.app.tabs.len() {
            if self.guarded[i] {
                continue;
            }
            let Some(tab) = self.app.tabs[i].get_mut() else {
                continue;
            };
            self.guarded[i] = true;
            let Some(any) = tab.as_any_mut() else {
                continue;
            };
            if let Some(t) = any.downcast_mut::<kludge_tab_explorer::ExplorerTab>() {
                t.set_registers(kludge_buffer::registers::Registers::in_memory());
                continue;
            }
            if let Some(t) = any.downcast_mut::<kludge_tab_editor::EditorTab>() {
                t.set_registers(kludge_buffer::registers::Registers::in_memory());
                continue;
            }
            #[cfg(feature = "tab-notes")]
            if let Some(t) = any.downcast_mut::<kludge_tab_notes::NotesTab>() {
                t.set_registers(kludge_buffer::registers::Registers::in_memory());
                continue;
            }
            #[cfg(feature = "tab-settings")]
            if let Some(t) = any.downcast_mut::<kludge_tab_settings::SettingsTab>() {
                t.set_clip(Box::new(MemClip::default()));
                continue;
            }
            // The HTTP tab's `I` reads its clipboard (8.6).
            #[cfg(feature = "tab-http")]
            if let Some(t) = any.downcast_mut::<kludge_tab_http::HttpTab>() {
                t.set_clip(Box::new(MemClip::default()));
            }
        }
    }

    /// The Files tab's directory, when it is built.
    fn files_root(&self) -> Option<std::path::PathBuf> {
        let idx = *self.app.roles.get(&TabRole::Explorer)?;
        self.app.tabs[idx].get()?.search_root()
    }

    /// One key the way the session loop takes it: the handler, then the
    /// `!` suspend `run` would start at once, then the tabs' posted
    /// actions (the editor's leader chords, a suspend, an fzf pick).
    fn send(&mut self, k: KeyEvent) {
        self.app.handle_event(&Event::Key(k));
        if std::mem::take(&mut self.app.pending_shell) {
            self.handed.push("ShellSuspend ($SHELL, `!`)".into());
        }
        let before = self.fe.ops.len();
        self.app.perform_pending_actions(&mut self.fe).unwrap();
        for op in self.fe.ops.drain(before..) {
            // fzf ends on `Esc` (`run_fzf_inner`: a non-zero exit is the
            // "user pressed Esc" path) and kludge resumes: the keys come
            // back. Every other hand-off is a failure.
            if op == "FzfSelect" {
                self.fzf += 1;
            } else {
                self.handed.push(op);
            }
        }
        // A switcher pick moves the client to another session; this one
        // carries on detached. Not a lost key: forget it.
        self.app.session_op = None;
        if let Some(what) = self.app.focus_not_drawn() {
            self.invisible
                .push(format!("after {}: {what}", key_name(&k)));
        }
    }

    fn press(&mut self, code: KeyCode) {
        self.send(KeyEvent::new(code, NONE));
    }

    fn typed(&mut self, s: &str) {
        for c in s.chars() {
            self.press(KeyCode::Char(c));
        }
    }

    fn here(&mut self) -> String {
        let t = self.app.active;
        self.app.tab_mut(t).help_here().title.to_string()
    }

    /// What of the shell's still holds the keys.
    fn shell_holds(&self) -> Vec<&'static str> {
        let a = &self.app;
        [
            (a.chat_focused, "chat_focused"),
            (a.term_focused, "term_focused"),
            (a.leader.is_pending(), "leader pending"),
            (a.which_key.pinned(), "which-key pinned"),
            (a.which_key.visible(), "which-key sheet open"),
            (a.quit_confirm, "quit_confirm"),
            (a.quit, "quit"),
            (a.process_open, "process popup"),
            (a.help.is_some(), "help modal"),
            (a.palette.is_some(), "palette"),
            (a.search.is_some(), "search modal"),
            (a.profile_picker.is_some(), "profile picker"),
            (a.session_switch.is_some(), "session switcher"),
        ]
        .into_iter()
        .filter_map(|(on, what)| on.then_some(what))
        .collect()
    }

    /// `<leader>` + the digit of the next tab must bring it forward.
    fn probe(&mut self) -> Result<(), String> {
        let from = self.app.active;
        let target = (from + 1) % self.app.tabs.len();
        let digit = char::from(b'1' + target as u8);
        self.press(KeyCode::Char(' '));
        self.press(KeyCode::Char(digit));
        if self.app.active == target {
            return Ok(());
        }
        let name = self.app.tabs[from].spec.name;
        let here = self.here();
        let t = self.app.active;
        let captures = self.app.tab_mut(t).captures_input();
        let allows = self.app.tab_mut(t).allows_leader();
        Err(format!(
            "`<leader> {digit}` left {name} in front ({here}; captures_input {captures}, \
             allows_leader {allows})"
        ))
    }

    /// The shell back to rest and the swept tab in front, without keys:
    /// only after a sequence passed.
    fn settle_shell(&mut self) {
        let a = &mut self.app;
        a.quit = false;
        a.quit_confirm = false;
        a.pending_shell = false;
        a.help = None;
        a.palette = None;
        a.search = None;
        a.profile_picker = None;
        a.session_switch = None;
        a.session_op = None;
        if a.process_open {
            a.set_process_open(false);
        }
        a.leader.cancel();
        a.which_key.clear();
        a.chat_focused = false;
        a.chat_state = ChatState::Collapsed;
        a.term_focused = false;
        a.terminal_state = TerminalState::Hidden;
        if a.active != self.tab {
            a.activate(self.tab);
        }
        self.handed.clear();
        self.invisible.clear();
    }

    /// Put the session in `state`, from a fresh one if the tab was left
    /// somewhere `enter` does not start from.
    fn enter(&mut self, state: &State) -> bool {
        self.settle_shell();
        if self.files_home.is_some() && self.files_root() != self.files_home {
            self.rebuild();
        }
        (state.enter)(self);
        if (state.reached)(self) && self.invisible.is_empty() {
            return true;
        }
        // Cheaper than a new session: back out with `Esc` and try again.
        self.press(KeyCode::Esc);
        self.press(KeyCode::Esc);
        self.settle_shell();
        (state.enter)(self);
        if (state.reached)(self) && self.invisible.is_empty() {
            return true;
        }
        let t = Instant::now();
        self.rebuild();
        self.rebuild_time += t.elapsed();
        (state.enter)(self);
        (state.reached)(self)
    }

    fn screen(&mut self) -> Vec<String> {
        self.screen_at(120, 40)
    }

    fn screen_at(&mut self, w: u16, h: u16) -> Vec<String> {
        let buf = snapshot(&mut self.app, w, h);
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect()
    }

    /// One sequence.
    fn run(&mut self, lead: Lead, k: KeyEvent) -> Result<(), Kept> {
        let space = KeyEvent::new(KeyCode::Char(' '), NONE);
        match lead {
            Lead::One => self.send(space),
            Lead::Two => {
                self.send(space);
                self.send(space);
            }
            Lead::Three => {
                self.send(space);
                self.send(space);
                self.send(space);
            }
            Lead::SheetOpen => {
                self.send(space);
                let late = Instant::now() + Duration::from_secs(60);
                self.app.which_key.tick(late);
            }
            Lead::Pinned => self.app.toggle_which_key(),
        }
        self.send(k);
        self.typed("abc");
        for _ in 0..3 {
            self.press(KeyCode::Esc);
        }
        self.guard_clipboards();
        let mut held: Vec<String> = Vec::new();
        if !self.handed.is_empty() {
            held.push(format!(
                "the terminal was handed to a child ({}), where kludge sees no key",
                self.handed.join(", ")
            ));
        }
        if !self.invisible.is_empty() {
            held.push(format!(
                "keys on something not drawn ({})",
                self.invisible.join("; ")
            ));
        }
        let shell = self.shell_holds();
        if !shell.is_empty() {
            held.push(format!("after Esc x3 still set: {}", shell.join(", ")));
        }
        if !held.is_empty() {
            return Err(Kept::Held(held.join("; ")));
        }
        if let Err(why) = self.probe() {
            // The probe's keys were text or vim keys there: `Esc` twice
            // (a pending count, then the editor's dirty warning, which
            // the next key clears) and look for the way out on screen.
            // 200 columns: the Files tab's inline edit draws its warning
            // in the preview pane's modeline, which cuts it at 120
            // (`unsaved changes | :wq to`).
            self.press(KeyCode::Esc);
            self.press(KeyCode::Esc);
            if self
                .screen_at(200, 40)
                .iter()
                .any(|row| row.contains(":q!"))
            {
                return Err(Kept::DirtyEditor);
            }
            return Err(Kept::Held(why));
        }
        Ok(())
    }
}

/// `MemClip` for the Settings and HTTP tabs: a clipboard in memory,
/// never the user's.
#[cfg(any(feature = "tab-settings", feature = "tab-http"))]
#[derive(Default)]
struct MemClip(String);

#[cfg(any(feature = "tab-settings", feature = "tab-http"))]
impl kludge_tab_api::Clip for MemClip {
    fn get(&mut self) -> Result<String, String> {
        Ok(self.0.clone())
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        self.0 = text.to_string();
        Ok(())
    }
}

/// Sweep `states` on the tab called `tab` (`at rest` first); fails with
/// every sequence that kept the keys.
fn sweep(tab: &str, states: &[State]) {
    let started = Instant::now();
    let mut rig = Rig::new(tab);
    let keys = second_keys();
    let mut failures = Vec::new();
    let mut dirty = 0usize;
    let mut runs = 0usize;
    let rest = State {
        name: "at rest",
        enter: |_| {},
        reached: |r| r.app.active == r.tab && r.shell_holds().is_empty(),
        leads: ALL_LEADS,
    };
    let all: Vec<&State> = std::iter::once(&rest).chain(states.iter()).collect();
    for state in &all {
        for &lead in state.leads {
            for k in &keys {
                assert!(
                    rig.enter(state),
                    "{tab}: the state `{}` was not reached (setup)",
                    state.name
                );
                runs += 1;
                match rig.run(lead, *k) {
                    Ok(()) => continue,
                    Err(Kept::DirtyEditor) => dirty += 1,
                    Err(Kept::Held(why)) => {
                        let rows = rig.screen();
                        // The whole screen for the first failure, the
                        // bottom rows for the rest.
                        let from = if failures.is_empty() { 0 } else { 34 };
                        let bottom: Vec<String> = rows[from..]
                            .iter()
                            .map(|r| format!("    |{}|", r.trim_end()))
                            .collect();
                        failures.push(format!(
                            "{tab} / {}: `{} {} a b c Esc Esc Esc`: {why}\n{}",
                            state.name,
                            lead.label(),
                            key_name(k),
                            bottom.join("\n")
                        ));
                    }
                }
                let t = Instant::now();
                rig.rebuild();
                rig.rebuild_time += t.elapsed();
            }
        }
    }
    eprintln!(
        "escape sweep {tab}: {} states, {} keys, {runs} sequences: {} failed, {dirty} held by \
         a dirty vim editor naming :q!, {} fzf hand-offs, {} sessions ({:.1}s), {:.1}s",
        all.len(),
        keys.len(),
        failures.len(),
        rig.fzf,
        rig.sessions,
        rig.rebuild_time.as_secs_f64(),
        started.elapsed().as_secs_f64()
    );
    let _ = std::fs::remove_dir_all(rig.dir.parent().unwrap_or(&rig.dir));
    assert!(
        failures.is_empty(),
        "{} of {runs} sequences kept the keys:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// ---- the shell's own states (on the Files tab) -------------------------

fn chat_focused(r: &mut Rig) {
    r.app.focus_chat();
}

fn chat_focused_reached(r: &mut Rig) -> bool {
    r.app.chat_focused && r.app.chat_state == ChatState::Normal
}

fn chat_maximized(r: &mut Rig) {
    r.app.cycle_chat_state();
    r.app.cycle_chat_state();
}

fn chat_maximized_reached(r: &mut Rig) -> bool {
    r.app.chat_focused && r.app.chat_state == ChatState::Maximized
}

fn chat_shown(r: &mut Rig) {
    r.app.focus_chat();
    r.press(KeyCode::Esc);
}

fn chat_shown_reached(r: &mut Rig) -> bool {
    !r.app.chat_focused && r.app.chat_state == ChatState::Normal
}

fn terminal_focused(r: &mut Rig) {
    r.app.cycle_terminal_state();
}

fn terminal_focused_reached(r: &mut Rig) -> bool {
    r.app.term_focused && r.app.terminal_state == TerminalState::Normal
}

#[test]
fn escape_gives_the_keys_back_shell() {
    let mut states = vec![
        State {
            name: "chat focused",
            enter: chat_focused,
            reached: chat_focused_reached,
            leads: &[Lead::One],
        },
        State {
            name: "chat maximized, focused",
            enter: chat_maximized,
            reached: chat_maximized_reached,
            leads: &[Lead::One],
        },
        State {
            name: "chat shown, unfocused",
            enter: chat_shown,
            reached: chat_shown_reached,
            leads: ALL_LEADS,
        },
    ];
    // The inline terminal needs a pty: sweep it only where one spawns.
    let pty = {
        let dir = crate::search::test_dir("escape-sweep-pty");
        let mut app = test_app(test_services_with(quiet_config()), dir.clone());
        app.cycle_terminal_state();
        let ok = app.terminal.is_some();
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
        ok
    };
    if pty {
        states.push(State {
            name: "terminal focused",
            enter: terminal_focused,
            reached: terminal_focused_reached,
            leads: &[Lead::One],
        });
    } else {
        eprintln!("escape sweep shell: no pty here, the terminal state is skipped");
    }
    sweep("Explorer", &states);
}

// ---- per-tab states ----------------------------------------------------

fn editor_normal(r: &mut Rig) {
    let idx = r.tab;
    let file = r.dir.join("a.txt");
    r.app.tab_mut(idx).open_path(&file);
    r.app.perform_pending_actions(&mut r.fe).unwrap();
}

fn editor_normal_reached(r: &mut Rig) -> bool {
    r.app.active == r.tab && r.here().contains("normal")
}

fn editor_insert(r: &mut Rig) {
    editor_normal(r);
    r.press(KeyCode::Char('i'));
}

fn editor_insert_reached(r: &mut Rig) -> bool {
    r.app.active == r.tab && r.here().contains("insert")
}

fn editor_cmdline(r: &mut Rig) {
    editor_normal(r);
    r.press(KeyCode::Char(':'));
}

fn editor_cmdline_reached(r: &mut Rig) -> bool {
    // A buffer's `:` line is its modeline's last span (the Here title
    // is the command line's): a row ending in `:` inside the pane.
    r.app.active == r.tab
        && r.here().contains("command line")
        && r.screen().iter().any(|row| {
            row.trim_end()
                .trim_end_matches('\u{2502}')
                .trim_end()
                .ends_with(':')
        })
}

fn editor_tree(r: &mut Rig) {
    editor_normal(r);
    r.press(KeyCode::Char(' '));
    r.press(KeyCode::Char('e'));
}

fn editor_tree_reached(r: &mut Rig) -> bool {
    r.app.active == r.tab && r.here().contains("explorer sidebar")
}

/// The editor: no buffer (at rest), a buffer in normal mode, insert
/// mode, the `:` line, the file tree.
#[test]
fn escape_gives_the_keys_back_editor() {
    sweep(
        "Editor",
        &[
            State {
                name: "buffer, normal mode",
                enter: editor_normal,
                reached: editor_normal_reached,
                leads: ALL_LEADS,
            },
            State {
                name: "buffer, insert mode",
                enter: editor_insert,
                reached: editor_insert_reached,
                leads: &[Lead::One, Lead::Pinned],
            },
            State {
                name: "buffer, `:` line",
                enter: editor_cmdline,
                reached: editor_cmdline_reached,
                leads: &[Lead::One],
            },
            State {
                name: "file tree focused",
                enter: editor_tree,
                reached: editor_tree_reached,
                leads: TYPED_LEADS,
            },
        ],
    );
}

#[test]
fn escape_gives_the_keys_back_git() {
    sweep("Git", &[]);
}

#[cfg(feature = "tab-http")]
#[test]
fn escape_gives_the_keys_back_http() {
    sweep(
        "HTTP",
        &[State {
            name: "URL being edited",
            enter: |r| r.typed("]kle"),
            reached: |r| {
                let t = r.app.active;
                t == r.tab && r.app.tab_mut(t).captures_input() && !r.app.tab_mut(t).allows_leader()
            },
            leads: &[Lead::One],
        }],
    );
}

#[cfg(feature = "tab-cloud")]
#[test]
fn escape_gives_the_keys_back_cloud() {
    sweep(
        "Cloud",
        &[State {
            name: "connection form",
            enter: |r| r.press(KeyCode::Char('n')),
            reached: |r| r.app.active == r.tab && r.here().to_lowercase().contains("form"),
            leads: &[Lead::One],
        }],
    );
}

#[cfg(feature = "tab-notes")]
fn notes_editor(r: &mut Rig) {
    r.press(KeyCode::Char('n'));
    if !notes_editor_reached(r) {
        // The template picker first: `(blank)`.
        r.press(KeyCode::Enter);
    }
}

#[cfg(feature = "tab-notes")]
fn notes_editor_reached(r: &mut Rig) -> bool {
    r.app.active == r.tab && r.here().to_lowercase().contains("edit")
}

#[cfg(feature = "tab-notes")]
#[test]
fn escape_gives_the_keys_back_notes() {
    sweep(
        "Notes",
        &[
            State {
                name: "note editor (new, clean)",
                enter: notes_editor,
                reached: notes_editor_reached,
                leads: &[Lead::One],
            },
            State {
                name: "`/` search typed",
                enter: |r| r.press(KeyCode::Char('/')),
                reached: |r| {
                    let t = r.app.active;
                    t == r.tab && r.app.tab_mut(t).captures_input()
                },
                leads: &[Lead::One],
            },
        ],
    );
}

#[cfg(feature = "tab-settings")]
#[test]
fn escape_gives_the_keys_back_settings() {
    sweep(
        "Settings",
        &[
            State {
                name: "grid",
                enter: |r| r.press(KeyCode::Char('l')),
                reached: |r| r.app.active == r.tab && !r.here().to_lowercase().contains("tree"),
                leads: TYPED_LEADS,
            },
            State {
                name: "`/` filter typed",
                enter: |r| r.press(KeyCode::Char('/')),
                reached: |r| {
                    let t = r.app.active;
                    t == r.tab && r.app.tab_mut(t).captures_input()
                },
                leads: &[Lead::One],
            },
        ],
    );
}

fn files_preview(r: &mut Rig) {
    // The cursor onto a text file, then `]`.
    r.press(KeyCode::Home);
    for _ in 0..6 {
        r.press(KeyCode::Char(']'));
        if files_preview_reached(r) {
            return;
        }
        r.press(KeyCode::Char('j'));
    }
}

fn files_preview_reached(r: &mut Rig) -> bool {
    r.app.active == r.tab && r.here().contains("preview")
}

#[test]
fn escape_gives_the_keys_back_files() {
    sweep(
        "Explorer",
        &[
            State {
                name: "`f` filter typed",
                enter: |r| r.press(KeyCode::Char('f')),
                reached: |r| {
                    let t = r.app.active;
                    t == r.tab && r.app.tab_mut(t).captures_input()
                },
                leads: &[Lead::One],
            },
            State {
                name: "preview focused",
                enter: files_preview,
                reached: files_preview_reached,
                leads: TYPED_LEADS,
            },
        ],
    );
}

// ---- focused tests of the fixes ----------------------------------------

/// The report's stuck state, reduced: `Space !` (Shift held on the way
/// to `Space 1`) suspended to `$SHELL`. After the leader a non-chord key
/// goes to the tab only, as the sheet's footer says, never to the
/// shell's plain built-ins: no `!` suspend, no `q` confirm, no `~`
/// popup, no `\` chat, no `` ` `` terminal - the same from a pinned
/// sheet. The bare keys keep their meaning. (`Space Space q` is the quit
/// chord since 8.2: a chord, not a mistyped key.)
#[test]
fn a_mistyped_chord_never_reaches_a_shell_built_in() {
    let mut rig = Rig::new("Explorer");
    for lead in [Lead::One, Lead::Two, Lead::SheetOpen, Lead::Pinned] {
        for c in ['!', 'q', '~', '\\', '`', '\t'] {
            rig.settle_shell();
            let code = if c == '\t' {
                KeyCode::Tab
            } else {
                KeyCode::Char(c)
            };
            match lead {
                Lead::One | Lead::SheetOpen => rig.press(KeyCode::Char(' ')),
                Lead::Two => {
                    rig.press(KeyCode::Char(' '));
                    rig.press(KeyCode::Char(' '));
                }
                Lead::Three => unreachable!(),
                Lead::Pinned => rig.app.toggle_which_key(),
            }
            rig.press(code);
            let what = format!("{} {}", lead.label(), key_name(&KeyEvent::new(code, NONE)));
            if matches!(lead, Lead::Two) && c == 'q' {
                // `<leader> <leader> q` is a chord (8.2): the quit confirm,
                // which Esc leaves.
                assert!(rig.app.quit_confirm, "{what}: the quit chord asks");
                rig.press(KeyCode::Esc);
                assert!(!rig.app.quit_confirm && !rig.app.quit, "{what}: Esc stays");
                continue;
            }
            assert!(rig.handed.is_empty(), "{what}: {:?}", rig.handed);
            assert!(!rig.app.quit_confirm, "{what}: the quit confirm");
            assert!(!rig.app.process_open, "{what}: the process popup");
            assert!(!rig.app.chat_focused, "{what}: the chat");
            assert!(rig.app.terminal.is_none(), "{what}: the terminal");
            assert_eq!(rig.app.active, rig.tab, "{what}: Tab cycled the tabs");
            assert!(!rig.app.leader.is_pending(), "{what}: the leader");
        }
    }
    // The bare keys are still the shell's.
    rig.settle_shell();
    rig.press(KeyCode::Char('!'));
    assert_eq!(rig.handed, ["ShellSuspend ($SHELL, `!`)"]);
    rig.settle_shell();
    rig.press(KeyCode::Char('q'));
    assert!(rig.app.quit_confirm);
    // A non-chord key still reaches the tab after the leader: `Space j`
    // moves the Files cursor like `j`.
    rig.settle_shell();
    let before = rig.app.tab_mut(rig.tab).chat_context().map(|c| c.summary);
    rig.press(KeyCode::Char(' '));
    rig.press(KeyCode::Char('j'));
    let after = rig.app.tab_mut(rig.tab).chat_context().map(|c| c.summary);
    assert_ne!(before, after, "`Space j` moved the cursor");
    let _ = std::fs::remove_dir_all(rig.dir.parent().unwrap_or(&rig.dir));
}

/// A chat or terminal focus whose pane is not drawn never takes a key:
/// the key goes to the tab and the focus is dropped; a maximized chat
/// without the keys collapses, so the tab that has them is in view. And
/// showing the terminal over a maximized chat takes the slot back (the
/// maximized chat used to draw over the focused terminal).
#[test]
fn focus_never_rests_on_a_pane_that_is_not_drawn() {
    let mut rig = Rig::new("Explorer");
    let summary = |rig: &mut Rig| rig.app.tab_mut(rig.tab).chat_context().map(|c| c.summary);

    // Chat focus with the chat collapsed: `j` reaches the tab.
    rig.app.chat_focused = true;
    rig.app.chat_state = ChatState::Collapsed;
    let before = summary(&mut rig);
    rig.app
        .handle_event(&Event::Key(KeyEvent::new(KeyCode::Char('j'), NONE)));
    assert!(!rig.app.chat_focused);
    assert_ne!(before, summary(&mut rig), "the tab took `j`");
    assert_eq!(
        rig.app.chat_view.input(),
        "",
        "nothing typed into the hidden chat"
    );

    // Terminal focus with no terminal: the same.
    rig.settle_shell();
    rig.app.term_focused = true;
    let before = summary(&mut rig);
    rig.app
        .handle_event(&Event::Key(KeyEvent::new(KeyCode::Char('j'), NONE)));
    assert!(!rig.app.term_focused);
    assert_ne!(before, summary(&mut rig), "the tab took `j`");

    // `Esc` in a maximized chat: it used to stay maximized over the tab
    // with the keys on that hidden tab (every further `Esc` too). Now it
    // collapses and the tab that has the keys is on screen.
    rig.settle_shell();
    rig.app.cycle_chat_state();
    rig.app.cycle_chat_state();
    assert_eq!(rig.app.chat_state, ChatState::Maximized);
    assert!(rig.app.chat_focused);
    rig.press(KeyCode::Esc);
    assert!(!rig.app.chat_focused);
    assert_eq!(rig.app.chat_state, ChatState::Collapsed);
    assert_eq!(rig.app.focus_not_drawn(), None);
    // The same if something leaves it maximized without the keys: the
    // next key goes to the tab, which is back on screen.
    rig.app.chat_state = ChatState::Maximized;
    let before = summary(&mut rig);
    rig.app
        .handle_event(&Event::Key(KeyEvent::new(KeyCode::Char('j'), NONE)));
    assert_eq!(rig.app.chat_state, ChatState::Collapsed);
    assert_ne!(before, summary(&mut rig), "the tab took `j`");

    // A maximized chat, then the terminal (when a pty spawns here).
    rig.settle_shell();
    rig.app.cycle_chat_state();
    rig.app.cycle_chat_state();
    assert_eq!(rig.app.chat_state, ChatState::Maximized);
    rig.app.cycle_terminal_state();
    if rig.app.terminal.is_some() {
        assert!(rig.app.term_focused, "the terminal has the keys");
        assert_eq!(rig.app.focus_not_drawn(), None, "and it is drawn");
        assert_eq!(rig.app.chat_state, ChatState::Normal);
        rig.press(KeyCode::Esc);
        assert!(!rig.app.term_focused);
    }
    assert!(rig.invisible.is_empty(), "{:?}", rig.invisible);
    let _ = std::fs::remove_dir_all(rig.dir.parent().unwrap_or(&rig.dir));
}

/// The Git tab's popups centre in the tab's area: with the chat shown
/// the commit editor drew its bottom rows under the chat pane, so its
/// footer (the way out, `:q! abort`; `Esc` does not close it) was
/// hidden while its text took the keys.
#[test]
fn the_git_commit_editor_stays_above_the_chat() {
    let mut rig = Rig::new("Git");
    rig.app.focus_chat();
    rig.press(KeyCode::Esc);
    rig.press(KeyCode::Char('c'));
    assert!(rig.here().contains("message editor"), "{}", rig.here());
    let rows = rig.screen();
    let chat = rows
        .iter()
        .position(|r| r.contains(" chat ("))
        .expect("the chat pane is drawn");
    let footer = rows
        .iter()
        .position(|r| r.contains(":q! abort"))
        .unwrap_or_else(|| panic!("the footer is drawn:\n{}", rows.join("\n")));
    assert!(
        footer < chat,
        "footer row {footer}, chat from row {chat}:\n{}",
        rows.join("\n")
    );
    let _ = std::fs::remove_dir_all(rig.dir.parent().unwrap_or(&rig.dir));
}

/// The fixture's sandbox (`test_support::sandboxed_ctx`): the Files
/// tab's `o` (the OS opener) on a text file finds no `open` /
/// `xdg-open` and says so - before the sandbox the sweep's `Space o`
/// opened a TextEdit window per run.
#[test]
fn the_sweep_cannot_reach_the_real_os_opener() {
    let mut rig = Rig::new("Explorer");
    let on_file = |rig: &mut Rig| {
        rig.app
            .tab_mut(rig.tab)
            .chat_context()
            .is_some_and(|c| c.summary.contains("a.txt (file)"))
    };
    for _ in 0..6 {
        if on_file(&mut rig) {
            break;
        }
        rig.press(KeyCode::Char('j'));
    }
    assert!(on_file(&mut rig), "the cursor on a.txt");
    let env = rig.app.ctx.child_env();
    assert!(
        env.iter()
            .any(|(k, v)| k == "PATH" && v.contains("kludge-test-sandbox")),
        "{env:?}"
    );
    rig.press(KeyCode::Char('o'));
    let rows = rig.screen();
    assert!(
        rows.iter().any(|r| r.contains("open failed")),
        "the opener was not found on the sandbox PATH:\n{}",
        rows.join("\n")
    );
    let _ = std::fs::remove_dir_all(rig.dir.parent().unwrap_or(&rig.dir));
}
