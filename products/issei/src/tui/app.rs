//! The shell: views, overlays, the event loop, terminal setup, and the
//! headless frontend.
//!
//! # Why a sync loop on the main thread
//!
//! The UI does three things: read terminal input, drain the bus, draw.
//! None of them needs an async runtime, and keeping them on one plain
//! thread means a view is never `Send`, never locked, and never raced by
//! another task mid-frame. Engines run wherever they like (threads,
//! tokio) and reach the UI only through [`crate::tui::UiSender`]. The loop
//! blocks in exactly one place — `crossterm::event::poll` with a timeout
//! of "time until the next tick" — so it idles at zero CPU and wakes for
//! keys, ticks and (at the latest at the next tick) bus messages.
//!
//! # Why draw only when something changed
//!
//! Each iteration asks every step whether it changed something visible:
//! a bus message a visible view cared about, a view's `poll`, a key that
//! was used, a resize, or the tick (which keeps clocks and spinners
//! moving). Otherwise the frame would be identical, so it is skipped —
//! the same rule kludge's loop follows. [`App::step`] is that logic
//! without the terminal, so it is tested with a fake clock.
//!
//! # Why no Alt or Ctrl chords
//!
//! These apps run inside zellij under AeroSpace, which own Alt and Ctrl
//! combinations; a chord bound here would either never arrive or steal
//! the multiplexer's. The shell binds plain keys only, plus Ctrl-C — the
//! one chord every terminal user expects to quit, which therefore works
//! even when a text field or a modal has the keyboard.

use std::{
    collections::VecDeque,
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crossterm::{
    event::{
        self as ct, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent,
        KeyEventKind, KeyModifiers,
    },
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::tui::{
    event::{EventBus, LogLine, UiEvent, UiSender},
    keys,
    theme::Theme,
    widgets::{Confirm, Help, StatusBar, plain},
};

/// How many log lines [`App`] keeps.
pub const LOG_RING: usize = 500;

/// At most this many bus events are handled per iteration, so a log
/// flood cannot starve input and drawing; the rest wait for the next
/// iteration, which then does not sleep.
pub const BUS_BUDGET: usize = 1024;

// issei addition: the shell's keys (upstream's `GLOBAL_HINTS`) are
// `crate::tui::keys::SHARED` and each view's `View::keys` table, which the `?` overlay and the
// status bar read.

/// Work to run while the terminal is handed back to the shell (an
/// external editor, a pager). Its result is posted on the bus as an
/// `App(M)` once the TUI is back. (issei addition to the sono shell.)
pub type SuspendJob<M> = Box<dyn FnOnce() -> M + Send>;

/// What a view did with a key.
pub enum KeyOutcome<M> {
    /// Used; redraw.
    Consumed,
    /// Leave the alternate screen, run the job, come back and post its
    /// result. From an overlay, the overlay is closed first.
    Suspend(SuspendJob<M>),
    /// Switch to view `i` (0-based). From an overlay, closes it first.
    /// (issei addition.)
    Goto(usize),
    /// Not used; let the next handler try.
    Pass,
    /// Quit the app now (no confirmation).
    Quit,
    /// Open this view as an overlay on top.
    Overlay(Box<dyn View<M>>),
    /// Close the overlay that returned it (no-op from a base view).
    Close,
}

/// A screen (or an overlay) in the shell. Mirrors kludge's `Tab`.
///
/// Every method runs on the UI thread between frames, so none may block:
/// anything that waits belongs to an engine that posts an `App(M)` back.
/// Keep data engines also read (sessions, the transcript) in shared
/// state the host owns; keep only view state (selection, scroll, filter)
/// in the view.
pub trait View<M> {
    /// Shown in the tab bar.
    fn title(&self) -> &str;

    fn render(&mut self, f: &mut Frame, area: ratatui::layout::Rect, theme: &Theme);

    fn on_key(&mut self, _key: KeyEvent) -> KeyOutcome<M> {
        KeyOutcome::Pass
    }

    /// A bracketed paste; `true` = redraw.
    fn on_paste(&mut self, _s: &str) -> bool {
        false
    }

    /// An app message from the bus. Every view sees every message (an
    /// inactive view must not miss state it shows later); `true` = needs
    /// redraw, which only counts for what is on screen.
    fn on_msg(&mut self, _msg: &M) -> bool {
        false
    }

    /// A log line from the bus (see [`crate::tui::TuiLogLayer`]); `true` =
    /// redraw. [`crate::tui::widgets::LogView`] keeps them.
    fn on_log(&mut self, _line: &LogLine) -> bool {
        false
    }

    /// Called once per tick, before the tick's redraw: advance spinners
    /// and clocks.
    fn on_tick(&mut self) {}

    /// Advance async state cheaply (drain a view-owned channel, adopt a
    /// finished result) once per loop iteration; `true` = redraw.
    fn poll(&mut self) -> bool {
        false
    }

    /// The key table of the state in front (issei addition): the
    /// status bar's keys and the `?` help's Here topic come from it.
    fn keys(&self) -> &'static keys::Table {
        &keys::NONE
    }

    /// `true` while a text field is focused: the shell's plain-key
    /// globals (`q`, `?`, `[`, `]`, digits) are not applied so the keys
    /// reach the field. Ctrl-C still quits.
    fn captures_input(&self) -> bool {
        false
    }

    /// An overlay the view wants opened as a result of a message or a
    /// poll (where no [`KeyOutcome`] can carry it). Asked after every
    /// `on_msg` / `poll`. (issei addition.)
    fn take_overlay(&mut self) -> Option<Box<dyn View<M>>> {
        None
    }

    /// `Some(text)` while quitting should be confirmed with `text`
    /// (e.g. apps are running). Asked of every view on `q` / Ctrl-C.
    /// (issei addition.)
    fn quit_guard(&self) -> Option<String> {
        None
    }

    /// A job to run outside the TUI that a message handler asked for
    /// (where no [`KeyOutcome::Suspend`] can carry it). Asked after every
    /// `on_msg` / `poll`, like [`View::take_overlay`]. (issei addition.)
    fn take_suspend(&mut self) -> Option<SuspendJob<M>> {
        None
    }

    /// A tab a message handler wants shown (where no
    /// [`KeyOutcome::Goto`] can carry it). Asked after every `on_msg` /
    /// `poll`, like [`View::take_overlay`]. (issei addition.)
    fn take_goto(&mut self) -> Option<usize> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayKind {
    Host,
    Help,
    QuitConfirm,
}

struct Overlay<M> {
    kind: OverlayKind,
    view: Box<dyn View<M>>,
}

/// The shell state: views, the overlay stack, the bus, the log ring.
pub struct App<M> {
    views: Vec<Box<dyn View<M>>>,
    overlays: Vec<Overlay<M>>,
    active: usize,
    theme: Theme,
    bus: EventBus<M>,
    logs: VecDeque<LogLine>,
    status_right: Option<String>,
    status_middle: Option<String>,
    title: &'static str,
    confirm_quit: bool,
    quit: bool,
    /// The last drain hit [`BUS_BUDGET`]: more events are waiting.
    backlog: bool,
    /// A job a view asked to run outside the TUI; the loop takes it.
    suspend: Option<SuspendJob<M>>,
    /// Draw a divider in the tab bar before these tab positions (issei
    /// addition: project tabs | story tabs | global tabs).
    tab_dividers: Vec<usize>,
    /// The status bar's page of keys (`F2`; issei addition) and the
    /// table it pages, so another state starts on its first page.
    hint_page: usize,
    hint_here: &'static str,
}

/// Loop settings.
#[derive(Clone, Debug)]
pub struct RunOpts {
    /// Redraw (and `on_tick`) period; also the longest a bus message
    /// waits to be handled while no key arrives.
    pub tick: Duration,
    /// Shown at the left of the tab bar.
    pub title: &'static str,
    /// Ask before quitting on `q` / Ctrl-C (a second Ctrl-C at the
    /// prompt quits at once).
    pub confirm_quit: bool,
    /// Asked once per loop turn (at most a tick apart): `true` ends the
    /// loop as a quit does (issei addition: SIGHUP / SIGTERM, whose
    /// handlers only set a flag).
    pub stop: Option<fn() -> bool>,
}

impl Default for RunOpts {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(250),
            title: "issei",
            confirm_quit: false,
            stop: None,
        }
    }
}

/// The tick clock, separate from the loop so tests can drive it with a
/// fake `now`.
#[derive(Clone, Debug)]
pub struct Ticker {
    every: Duration,
    next: Instant,
}

impl Ticker {
    /// Ticks shorter than this are raised to it (a zero tick would spin).
    pub const MIN: Duration = Duration::from_millis(10);

    pub fn new(every: Duration, now: Instant) -> Self {
        let every = every.max(Self::MIN);
        Self {
            every,
            next: now + every,
        }
    }

    /// How long the loop may wait for input before the next tick.
    pub fn timeout(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    /// Whether a tick is due at `now`; consumes it. Ticks missed while
    /// the loop was busy collapse into one.
    pub fn due(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next += self.every;
        if self.next <= now {
            self.next = now + self.every;
        }
        true
    }
}

fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
}

impl<M: Send + 'static> App<M> {
    pub fn new(bus: EventBus<M>, theme: Theme) -> Self {
        let defaults = RunOpts::default();
        Self {
            views: Vec::new(),
            overlays: Vec::new(),
            active: 0,
            theme,
            bus,
            logs: VecDeque::new(),
            status_right: None,
            status_middle: None,
            title: defaults.title,
            confirm_quit: defaults.confirm_quit,
            quit: false,
            backlog: false,
            suspend: None,
            tab_dividers: Vec::new(),
            hint_page: 0,
            hint_here: "",
        }
    }

    /// Draw a divider in the tab bar before each of these tab positions
    /// (issei addition).
    pub fn set_tab_dividers(&mut self, at: &[usize]) {
        self.tab_dividers = at.to_vec();
    }

    /// The job a view asked for with [`KeyOutcome::Suspend`], if any.
    /// The loop runs it between frames; a test asserts it was handed
    /// over without running it.
    pub fn take_suspend(&mut self) -> Option<SuspendJob<M>> {
        self.suspend.take()
    }

    /// Add a view; the first one added is active.
    pub fn push_view(&mut self, v: Box<dyn View<M>>) -> &mut Self {
        self.views.push(v);
        self
    }

    /// The right-hand badge of the status bar, e.g. `ollama ✓`.
    pub fn set_status_right(&mut self, s: impl Into<String>) {
        let s = s.into();
        self.status_right = (!s.is_empty()).then_some(s);
    }

    /// The middle text of the status bar.
    pub fn set_status_middle(&mut self, s: Option<String>) {
        self.status_middle = s;
    }

    /// The last [`LOG_RING`] log lines.
    pub fn log_lines(&self) -> &VecDeque<LogLine> {
        &self.logs
    }

    pub fn sender(&self) -> UiSender<M> {
        self.bus.sender()
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Index of the active view.
    pub fn active(&self) -> usize {
        self.active
    }

    /// Activate view `i`.
    pub fn select(&mut self, i: usize) {
        if i < self.views.len() {
            self.active = i;
        }
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// Take the title and quit behaviour from `opts` (what [`run`] does
    /// first; call it yourself when driving [`App::step`] in a test).
    pub fn apply_opts(&mut self, opts: &RunOpts) {
        self.title = opts.title;
        self.confirm_quit = opts.confirm_quit;
    }

    /// One loop iteration without the terminal: drain the bus, poll the
    /// views, handle `input` (the terminal event the loop waited for, if
    /// any), then the tick if one is due at `now`. Returns whether a
    /// frame should be drawn.
    pub fn step(&mut self, input: Option<UiEvent<M>>, now: Instant, ticker: &mut Ticker) -> bool {
        let mut draw = self.drain_bus();
        draw |= self.poll_views();
        if let Some(ev) = input
            && !self.quit
        {
            draw |= self.handle(ev);
        }
        if ticker.due(now) {
            draw |= self.handle(UiEvent::Tick);
        }
        draw
    }

    /// Handle one event; `true` = redraw.
    pub fn handle(&mut self, ev: UiEvent<M>) -> bool {
        match ev {
            UiEvent::Key(k) => self.on_key(k),
            UiEvent::Paste(s) => match self.overlays.last_mut() {
                Some(o) => o.view.on_paste(&s),
                None => self
                    .views
                    .get_mut(self.active)
                    .is_some_and(|v| v.on_paste(&s)),
            },
            UiEvent::Resize(..) => true,
            UiEvent::Tick => {
                for v in &mut self.views {
                    v.on_tick();
                }
                for o in &mut self.overlays {
                    o.view.on_tick();
                }
                true
            }
            UiEvent::Log(line) => self.on_log(line),
            UiEvent::App(m) => self.on_msg(&m),
            UiEvent::Quit => {
                self.quit = true;
                true
            }
        }
    }

    fn drain_bus(&mut self) -> bool {
        let mut draw = false;
        self.backlog = false;
        for _ in 0..BUS_BUDGET {
            // (issei addition: through `try_recv`, which keeps the
            // bus's count of waiting events.)
            match self.bus.try_recv() {
                Some(ev) => {
                    draw |= self.handle(ev);
                    if self.quit {
                        return true;
                    }
                }
                // The bus holds a sender itself, so it never disconnects.
                None => return draw,
            }
        }
        self.backlog = true;
        draw
    }

    fn poll_views(&mut self) -> bool {
        let mut draw = false;
        for (i, v) in self.views.iter_mut().enumerate() {
            draw |= v.poll() && i == self.active;
        }
        for o in &mut self.overlays {
            draw |= o.view.poll();
        }
        draw |= self.collect_overlays();
        draw
    }

    /// Open any overlay a view asked for through [`View::take_overlay`]
    /// (and run a job or switch tabs it asked for the same way).
    fn collect_overlays(&mut self) -> bool {
        let mut opened = false;
        let mut new = Vec::new();
        let mut goto = None;
        for v in &mut self.views {
            if let Some(o) = v.take_overlay() {
                new.push(o);
            }
            if self.suspend.is_none()
                && let Some(job) = v.take_suspend()
            {
                self.suspend = Some(job);
                opened = true;
            }
            if let Some(i) = v.take_goto() {
                goto = Some(i);
            }
        }
        // issei addition: an overlay whose background work finished
        // (seen in `poll` / `on_msg`) closes itself through `take_goto`.
        let mut k = 0;
        while k < self.overlays.len() {
            if let Some(i) = self.overlays[k].view.take_goto() {
                self.overlays.remove(k);
                goto = Some(i);
            } else {
                k += 1;
            }
        }
        if let Some(i) = goto {
            self.select(i);
            opened = true;
        }
        for o in &mut self.overlays {
            if let Some(n) = o.view.take_overlay() {
                new.push(n);
            }
        }
        for view in new {
            self.overlays.push(Overlay {
                kind: OverlayKind::Host,
                view,
            });
            opened = true;
        }
        opened
    }

    /// Open an overlay from the host (e.g. a prompt at startup).
    pub fn push_overlay(&mut self, view: Box<dyn View<M>>) {
        self.overlays.push(Overlay {
            kind: OverlayKind::Host,
            view,
        });
    }

    /// Overlays top-down, then the active view, then the other views
    /// (so they do not miss state); only what is on screen asks for a
    /// redraw.
    fn on_msg(&mut self, m: &M) -> bool {
        let mut draw = false;
        for o in self.overlays.iter_mut().rev() {
            draw |= o.view.on_msg(m);
        }
        for (i, v) in self.views.iter_mut().enumerate() {
            draw |= v.on_msg(m) && i == self.active;
        }
        draw |= self.collect_overlays();
        draw
    }

    fn on_log(&mut self, line: LogLine) -> bool {
        let mut draw = false;
        for o in self.overlays.iter_mut().rev() {
            draw |= o.view.on_log(&line);
        }
        for (i, v) in self.views.iter_mut().enumerate() {
            draw |= v.on_log(&line) && i == self.active;
        }
        self.logs.push_back(line);
        while self.logs.len() > LOG_RING {
            self.logs.pop_front();
        }
        draw
    }

    /// The view that has the keyboard: the top overlay, else the active
    /// view.
    fn focused(&self) -> Option<&dyn View<M>> {
        match self.overlays.last() {
            Some(o) => Some(o.view.as_ref()),
            None => self.views.get(self.active).map(|v| v.as_ref()),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        // Ctrl-C first: no modal or text field may trap the user.
        if is_ctrl_c(&key) {
            self.request_quit();
            return true;
        }
        // issei addition: the page key, before any popup or text field,
        // so it works in every state.
        if key.code == KeyCode::F(2) && key.modifiers == KeyModifiers::NONE {
            self.hint_page = self.hint_page.wrapping_add(1);
            return true;
        }
        if let Some(top) = self.overlays.last_mut() {
            match top.view.on_key(key) {
                KeyOutcome::Pass => {}
                out => return self.apply(out, true),
            }
        }
        // issei addition: the active view sees the key first and the
        // shell's bindings (`q ? [ ] 1-9 Esc`) take what it passes, so a
        // view may use a digit (an env column) without losing the tab
        // keys elsewhere. A capturing view keeps every key.
        let capturing = self.focused().is_some_and(|v| v.captures_input());
        let out = match self.views.get_mut(self.active) {
            Some(v) => v.on_key(key),
            None => KeyOutcome::Pass,
        };
        if matches!(out, KeyOutcome::Pass) {
            if !capturing && let Some(draw) = self.global_key(key) {
                return draw;
            }
            return false;
        }
        self.apply(out, false)
    }

    /// The shell's plain-key bindings; `None` = not one of ours.
    fn global_key(&mut self, key: KeyEvent) -> Option<bool> {
        if !plain(&key) {
            return None;
        }
        let n = self.views.len();
        let at = self.active;
        match key.code {
            KeyCode::Char('q') => self.request_quit(),
            KeyCode::Char('?') => self.toggle_help(),
            KeyCode::Char('[') if n > 0 => self.select((at + n - 1) % n),
            KeyCode::Char(']') if n > 0 => self.select((at + 1) % n),
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < n => {
                self.select(c as usize - '1' as usize);
            }
            KeyCode::Esc if !self.overlays.is_empty() => {
                self.overlays.pop();
            }
            _ => return None,
        }
        Some(true)
    }

    fn apply(&mut self, out: KeyOutcome<M>, from_overlay: bool) -> bool {
        match out {
            KeyOutcome::Consumed => true,
            KeyOutcome::Pass => false,
            KeyOutcome::Quit => {
                self.quit = true;
                true
            }
            KeyOutcome::Overlay(view) => {
                self.overlays.push(Overlay {
                    kind: OverlayKind::Host,
                    view,
                });
                true
            }
            KeyOutcome::Close => {
                if from_overlay {
                    self.overlays.pop();
                }
                true
            }
            KeyOutcome::Suspend(job) => {
                if from_overlay {
                    self.overlays.pop();
                }
                self.suspend = Some(job);
                true
            }
            KeyOutcome::Goto(i) => {
                if from_overlay {
                    self.overlays.pop();
                }
                self.select(i);
                true
            }
        }
    }

    fn top_kind(&self) -> Option<OverlayKind> {
        self.overlays.last().map(|o| o.kind)
    }

    /// `q` / Ctrl-C: quit, or ask first. A second request while the
    /// prompt is up quits.
    fn request_quit(&mut self) {
        if self.top_kind() == Some(OverlayKind::QuitConfirm) {
            self.quit = true;
            return;
        }
        let guard = self.views.iter().find_map(|v| v.quit_guard());
        if !self.confirm_quit && guard.is_none() {
            self.quit = true;
            return;
        }
        let view: Box<dyn View<M>> = match guard {
            Some(body) => Box::new(Confirm::<M>::quit_prompt_with(body)),
            None => Box::new(Confirm::<M>::quit_prompt()),
        };
        self.overlays.push(Overlay {
            kind: OverlayKind::QuitConfirm,
            view,
        });
    }

    fn toggle_help(&mut self) {
        if self.top_kind() == Some(OverlayKind::Help) {
            self.overlays.pop();
            return;
        }
        let title = match self.views.get(self.active) {
            Some(v) => format!("keys: {}", v.title()),
            None => "keys".to_string(),
        };
        let here = self.here();
        self.overlays.push(Overlay {
            kind: OverlayKind::Help,
            view: Box::new(Help::open(title, here)),
        });
    }

    /// What `?` shows: every key table (issei addition).
    pub fn help(&self) -> klug_help::Help {
        keys::help()
    }

    /// The `tab › state` in front: the help's Here topic (issei
    /// addition).
    pub fn here(&self) -> &'static str {
        self.focused().map(|v| v.keys().here).unwrap_or("")
    }

    /// The status bar at `width` columns, as drawn (issei addition; a
    /// test reads it).
    pub fn status_line(&self, width: u16) -> String {
        StatusBar::new(self.theme)
            .line(self.status_hints(), self.hint_page)
            .middle(self.status_middle.clone())
            .right(self.status_right.clone())
            .text(width)
    }

    /// View `i`, for a test to read (issei addition).
    pub fn view(&self, i: usize) -> Option<&dyn View<M>> {
        self.views.get(i).map(|v| v.as_ref())
    }

    /// The view in front, a popup when one is open, else the active tab,
    /// for a test to drive (issei addition).
    pub fn front_mut(&mut self) -> Option<&mut Box<dyn View<M>>> {
        match self.overlays.last_mut() {
            Some(o) => Some(&mut o.view),
            None => self.views.get_mut(self.active),
        }
    }

    /// How many views there are (issei addition).
    pub fn view_count(&self) -> usize {
        self.views.len()
    }

    /// How many popups are open, help included (issei addition: a test
    /// tells an overlay-free state from one with a popup).
    pub fn overlay_count(&self) -> usize {
        self.overlays.len()
    }

    fn status_hints(&self) -> Vec<klug_help::Hint> {
        self.focused().map(|v| v.keys().hints()).unwrap_or_default()
    }

    /// The tab bar at `width` columns. issei addition: when the spaced
    /// bar would not fit, the gaps between tabs and around a divider go
    /// (every digit and title stays).
    fn tab_bar(&self, width: u16) -> Line<'static> {
        let t = &self.theme;
        let title = format!(" {} ", self.title);
        let full: usize = crate::tui::text::width(&title)
            + self
                .views
                .iter()
                .enumerate()
                .map(|(n, v)| {
                    let div = if self.tab_dividers.contains(&n) { 3 } else { 0 };
                    div + 1 + crate::tui::text::width(&format!(" {} {} ", n + 1, v.title()))
                })
                .sum::<usize>();
        let compact = full > width as usize;
        let mut spans = vec![Span::styled(
            title,
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        )];
        for (n, v) in self.views.iter().enumerate() {
            let i = n;
            if self.tab_dividers.contains(&n) {
                let div = if compact { "│" } else { "  │" };
                spans.push(Span::styled(div, Style::default().fg(t.muted)));
            }
            let label = format!(" {} {} ", n + 1, v.title());
            let style = if i == self.active {
                Style::default()
                    .fg(t.accent)
                    .bg(t.selection)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.muted)
            };
            if !compact {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(label, style));
        }
        Line::from(spans)
    }

    /// Draw the whole screen: tab bar, active view, overlays, status
    /// bar.
    pub fn render(&mut self, f: &mut Frame) {
        let theme = self.theme;
        let area = f.area();
        if theme.bg != Color::Reset {
            f.buffer_mut()
                .set_style(area, Style::default().bg(theme.bg));
        }
        let [top, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        f.render_widget(Paragraph::new(self.tab_bar(top.width)), top);
        if let Some(v) = self.views.get_mut(self.active) {
            v.render(f, body, &theme);
        }
        for o in &mut self.overlays {
            o.view.render(f, body, &theme);
        }
        let here = self.here();
        if here != self.hint_here {
            self.hint_here = here;
            self.hint_page = 0;
        }
        let bar = StatusBar::new(theme)
            .line(self.status_hints(), self.hint_page)
            .middle(self.status_middle.clone())
            .right(self.status_right.clone());
        f.render_widget(bar, bottom);
    }
}

fn translate<M>(ev: Event) -> Option<UiEvent<M>> {
    match ev {
        Event::Key(k) if k.kind != KeyEventKind::Release => Some(UiEvent::Key(k)),
        Event::Paste(s) => Some(UiEvent::Paste(s)),
        Event::Resize(w, h) => Some(UiEvent::Resize(w, h)),
        _ => None,
    }
}

/// Run the TUI until a view, the user or an engine quits.
///
/// Enters raw mode and the alternate screen (`ratatui::try_init`, which
/// also installs ratatui's restore-on-panic hook), enables bracketed
/// paste, then installs our panic hook on top so it runs first. The
/// terminal is restored on every exit path: normal quit, an error from
/// the loop, or a panic on the UI thread.
///
/// A panic on any *other* thread (an engine thread, a tokio task) while
/// the UI is up does not restore the terminal — the UI is still running
/// and would keep drawing over the shell. Its message goes to the log
/// tail instead and is printed to stderr once the terminal is restored.
pub fn run<M: Send + 'static>(mut app: App<M>, opts: RunOpts) -> anyhow::Result<()> {
    app.apply_opts(&opts);
    let mut terminal = ratatui::try_init()?;
    // Failing just leaves pastes arriving as keystrokes.
    let _ = crossterm::execute!(std::io::stdout(), EnableBracketedPaste);
    let panics = PanicRouting::install(app.sender());
    let result = run_loop(&mut terminal, &mut app, &opts);
    panics.deactivate();
    let _ = crossterm::execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    for p in panics.take() {
        eprintln!("{p}");
    }
    result
}

fn run_loop<M: Send + 'static>(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App<M>,
    opts: &RunOpts,
) -> anyhow::Result<()> {
    let mut ticker = Ticker::new(opts.tick, Instant::now());
    let mut draw = true;
    let stopped = || opts.stop.is_some_and(|f| f());
    loop {
        if stopped() {
            return Ok(());
        }
        if draw {
            terminal.draw(|f| app.render(f))?;
        }
        let wait = if app.backlog {
            Duration::ZERO
        } else {
            ticker.timeout(Instant::now())
        };
        let input = match ct::poll(wait) {
            Ok(true) => translate(ct::read()?),
            Ok(false) => None,
            // A stop signal interrupted the wait (issei addition).
            Err(_) if stopped() => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        draw = app.step(input, Instant::now(), &mut ticker);
        if app.should_quit() {
            return Ok(());
        }
        if let Some(job) = app.take_suspend() {
            let m = suspend_and_run(terminal, job)?;
            app.sender().app(m);
            draw = true;
        }
    }
}

/// Tear down the TUI, run `job` with the terminal in its normal state,
/// put the TUI back. If the terminal cannot be re-entered the tty is
/// gone (the pane was closed while the job ran): bail out rather than
/// spin half-broken. (issei addition; mirrors kludge's `suspend_and_run`.)
fn suspend_and_run<M>(
    terminal: &mut ratatui::DefaultTerminal,
    job: SuspendJob<M>,
) -> anyhow::Result<M> {
    let _ = crossterm::execute!(std::io::stdout(), DisableBracketedPaste);
    disable_raw_mode()?;
    crossterm::execute!(std::io::stdout(), LeaveAlternateScreen)?;

    let m = job();

    if let Err(e) = enable_raw_mode() {
        anyhow::bail!("tty lost after suspend: {e}");
    }
    if let Err(e) = crossterm::execute!(std::io::stdout(), EnterAlternateScreen) {
        let _ = disable_raw_mode();
        anyhow::bail!("tty lost after suspend: {e}");
    }
    let _ = crossterm::execute!(std::io::stdout(), EnableBracketedPaste);
    // Not `terminal.clear()`: since ratatui 0.30 that asks the terminal
    // for the cursor position and dies when nothing answers (a pty under
    // test, some multiplexers). Clear the screen ourselves and blank
    // both frame buffers so the next draw repaints every cell.
    crossterm::execute!(
        std::io::stdout(),
        crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
    )?;
    terminal.swap_buffers();
    terminal.swap_buffers();
    Ok(m)
}

/// Our panic hook and the switch that turns its routing off after the
/// terminal is restored.
struct PanicRouting {
    active: Arc<AtomicBool>,
    caught: Arc<Mutex<Vec<String>>>,
}

impl PanicRouting {
    fn install<M: Send + 'static>(tx: UiSender<M>) -> Self {
        let active = Arc::new(AtomicBool::new(true));
        let caught = Arc::new(Mutex::new(Vec::new()));
        let ui_thread = std::thread::current().id();
        let prev = std::panic::take_hook();
        let (a, c) = (active.clone(), caught.clone());
        std::panic::set_hook(Box::new(move |info| {
            let ui_up = a.load(Ordering::SeqCst);
            if ui_up && std::thread::current().id() != ui_thread {
                let text = panic_text(info);
                c.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(text.clone());
                tx.log(LogLine::new(tracing::Level::ERROR, "panic", text));
                return;
            }
            if ui_up {
                let _ = crossterm::execute!(std::io::stdout(), DisableBracketedPaste);
                ratatui::restore();
            }
            // ratatui's hook (restore again, harmlessly) and then
            // whatever the app had installed, which prints the panic.
            prev(info);
        }));
        Self { active, caught }
    }

    fn deactivate(&self) {
        self.active.store(false, Ordering::SeqCst);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.caught.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

fn panic_text(info: &std::panic::PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("<unnamed>");
    let msg = info.payload_as_str().unwrap_or("Box<dyn Any>");
    match info.location() {
        Some(l) => format!("thread '{name}' panicked at {l}: {msg}"),
        None => format!("thread '{name}' panicked: {msg}"),
    }
}

/// The frontend for `--no-tui` or a non-TTY stdout: print every
/// [`LogLine`] to stderr and hand every `App(M)` to `on_app`, until a
/// `Quit` arrives or every sender is gone. Keys, pastes, resizes and
/// ticks are ignored.
pub fn run_headless<M: Send + 'static>(bus: EventBus<M>, on_app: impl FnMut(M)) {
    let EventBus { rx, tx, waiting } = bus;
    // Drop the bus's own sender so the loop ends when the engines' do.
    drop(tx);
    // (issei addition: keep the count of waiting events.)
    let taken = rx.into_iter().inspect(|_| {
        if waiting.load(Ordering::Relaxed) > 0 {
            waiting.fetch_sub(1, Ordering::Relaxed);
        }
    });
    headless_loop(taken, &mut std::io::stderr().lock(), on_app);
}

fn headless_loop<M>(
    rx: impl IntoIterator<Item = UiEvent<M>>,
    out: &mut impl Write,
    mut on_app: impl FnMut(M),
) {
    for ev in rx {
        match ev {
            UiEvent::Log(l) => {
                let _ = writeln!(out, "{}", l.to_plain());
            }
            UiEvent::App(m) => on_app(m),
            UiEvent::Quit => break,
            UiEvent::Key(_) | UiEvent::Paste(_) | UiEvent::Resize(..) | UiEvent::Tick => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, layout::Rect};
    use std::{cell::RefCell, rc::Rc};
    use tracing::Level;

    /// What a probe view saw.
    #[derive(Default)]
    struct Seen {
        msgs: Vec<u32>,
        keys: Vec<KeyCode>,
        ticks: usize,
        pastes: Vec<String>,
    }

    struct Probe {
        title: &'static str,
        seen: Rc<RefCell<Seen>>,
        /// `on_msg` asks for a redraw for this message only.
        redraw_on: Option<u32>,
        capture: bool,
        poll_dirty: bool,
    }

    impl Probe {
        fn new(title: &'static str) -> (Self, Rc<RefCell<Seen>>) {
            let seen = Rc::new(RefCell::new(Seen::default()));
            (
                Self {
                    title,
                    seen: seen.clone(),
                    redraw_on: None,
                    capture: false,
                    poll_dirty: false,
                },
                seen,
            )
        }

        fn capturing(title: &'static str) -> (Self, Rc<RefCell<Seen>>) {
            let (mut p, seen) = Self::new(title);
            p.capture = true;
            (p, seen)
        }
    }

    static PROBE_KEYS: keys::Table = keys::Table {
        here: "test › probe",
        parts: &[&[keys::k("x", "do it", "do it")]],
    };

    static PASSIVE_KEYS: keys::Table = keys::Table {
        here: "test › passive",
        parts: &[&[keys::k("Esc", "close", "close")]],
    };

    impl View<u32> for Probe {
        fn title(&self) -> &str {
            self.title
        }
        fn keys(&self) -> &'static keys::Table {
            &PROBE_KEYS
        }
        fn render(&mut self, f: &mut Frame, area: Rect, _theme: &Theme) {
            f.render_widget(Paragraph::new(format!("BODY {}", self.title)), area);
        }
        fn on_key(&mut self, key: KeyEvent) -> KeyOutcome<u32> {
            self.seen.borrow_mut().keys.push(key.code);
            match key.code {
                KeyCode::Char('x') => KeyOutcome::Consumed,
                KeyCode::Char('o') => KeyOutcome::Overlay(Box::new(Passive)),
                KeyCode::Char('Q') => KeyOutcome::Quit,
                KeyCode::Char('S') => KeyOutcome::Suspend(Box::new(|| 42)),
                _ => KeyOutcome::Pass,
            }
        }
        fn on_paste(&mut self, s: &str) -> bool {
            self.seen.borrow_mut().pastes.push(s.to_string());
            true
        }
        fn on_msg(&mut self, msg: &u32) -> bool {
            self.seen.borrow_mut().msgs.push(*msg);
            self.redraw_on == Some(*msg)
        }
        fn on_tick(&mut self) {
            self.seen.borrow_mut().ticks += 1;
        }
        fn poll(&mut self) -> bool {
            std::mem::take(&mut self.poll_dirty)
        }
        fn captures_input(&self) -> bool {
            self.capture
        }
    }

    /// An overlay that passes every key on.
    struct Passive;

    impl View<u32> for Passive {
        fn title(&self) -> &str {
            "passive"
        }
        fn keys(&self) -> &'static keys::Table {
            &PASSIVE_KEYS
        }
        fn render(&mut self, _f: &mut Frame, _area: Rect, _theme: &Theme) {}
    }

    fn key(c: char) -> UiEvent<u32> {
        UiEvent::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn code(c: KeyCode) -> UiEvent<u32> {
        UiEvent::Key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn ctrl_c() -> UiEvent<u32> {
        UiEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
    }

    fn app_with(views: Vec<Probe>) -> App<u32> {
        let mut app = App::new(EventBus::new(), Theme::default());
        for v in views {
            app.push_view(Box::new(v));
        }
        app
    }

    /// A clock that never reaches the tick unless the test says so.
    fn clock() -> (Instant, Ticker) {
        let t0 = Instant::now();
        (t0, Ticker::new(Duration::from_millis(250), t0))
    }

    #[test]
    fn app_messages_reach_every_view_but_only_the_active_one_redraws() {
        let (mut a, seen_a) = Probe::new("a");
        let (mut b, seen_b) = Probe::new("b");
        a.redraw_on = Some(1);
        b.redraw_on = Some(2);
        let mut app = app_with(vec![a, b]);
        let tx = app.sender();
        let (t0, mut ticker) = clock();

        // The active view's on_msg says "redraw" for 1.
        tx.app(1);
        assert!(app.step(None, t0, &mut ticker));
        assert_eq!(seen_a.borrow().msgs, vec![1]);
        // Inactive views see messages too (no stale state later)...
        assert_eq!(seen_b.borrow().msgs, vec![1]);
        // ...but their "redraw" does not draw a frame nobody sees.
        tx.app(2);
        assert!(!app.step(None, t0, &mut ticker));
        assert_eq!(seen_b.borrow().msgs, vec![1, 2]);

        // An overlay sees it as well.
        app.handle(key('o'));
        tx.app(3);
        assert!(!app.step(None, t0, &mut ticker));
        assert_eq!(seen_a.borrow().msgs, vec![1, 2, 3]);
    }

    #[test]
    fn draws_only_when_something_changed_or_a_tick_elapsed() {
        let (p, seen) = Probe::new("a");
        let mut app = app_with(vec![p]);
        let (t0, mut ticker) = clock();
        let ms = Duration::from_millis;

        assert!(!app.step(None, t0, &mut ticker), "idle");
        assert!(
            !app.step(None, t0 + ms(249), &mut ticker),
            "before the tick"
        );
        assert!(app.step(None, t0 + ms(250), &mut ticker), "tick");
        assert_eq!(seen.borrow().ticks, 1);
        assert!(!app.step(None, t0 + ms(300), &mut ticker), "tick consumed");
        assert_eq!(ticker.timeout(t0 + ms(300)), ms(200));

        assert!(
            app.step(Some(key('x')), t0 + ms(301), &mut ticker),
            "consumed key"
        );
        assert!(
            !app.step(Some(key('z')), t0 + ms(302), &mut ticker),
            "passed key"
        );
        assert!(app.step(Some(UiEvent::Resize(80, 24)), t0 + ms(303), &mut ticker));
        assert!(app.step(Some(UiEvent::Paste("hi".into())), t0 + ms(304), &mut ticker));
        assert_eq!(seen.borrow().pastes, vec!["hi"]);
        let release = KeyEvent::new_with_kind(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        assert!(!app.step(Some(UiEvent::Key(release)), t0 + ms(305), &mut ticker));

        // A log line alone does not redraw (no visible view showed it).
        app.sender().log(LogLine::new(Level::INFO, "t", "x"));
        assert!(!app.step(None, t0 + ms(306), &mut ticker));
        assert_eq!(app.log_lines().len(), 1);

        // Missed ticks collapse into one.
        assert!(app.step(None, t0 + ms(5000), &mut ticker));
        assert!(!app.step(None, t0 + ms(5001), &mut ticker));
        assert_eq!(seen.borrow().ticks, 2);
    }

    #[test]
    fn poll_true_from_the_active_view_draws() {
        let (mut p, _) = Probe::new("a");
        p.poll_dirty = true;
        let mut app = app_with(vec![p]);
        let (t0, mut ticker) = clock();
        assert!(app.step(None, t0, &mut ticker));
        assert!(!app.step(None, t0, &mut ticker));
    }

    #[test]
    fn bus_quit_and_view_quit_exit() {
        let (p, _) = Probe::new("a");
        let mut app = app_with(vec![p]);
        let (t0, mut ticker) = clock();
        app.sender().quit();
        app.sender().app(9);
        app.step(Some(key('x')), t0, &mut ticker);
        assert!(app.should_quit());

        let (p, seen) = Probe::new("a");
        let mut app = app_with(vec![p]);
        app.handle(key('Q'));
        assert!(app.should_quit());
        assert_eq!(seen.borrow().keys, vec![KeyCode::Char('Q')]);
    }

    #[test]
    fn q_quits_unless_a_text_field_has_the_keys() {
        let (mut p, seen) = Probe::new("a");
        p.capture = true;
        let mut app = app_with(vec![p]);
        app.handle(key('q'));
        assert!(!app.should_quit());
        assert_eq!(seen.borrow().keys, vec![KeyCode::Char('q')]);
        // Ctrl-C is the escape hatch.
        app.handle(ctrl_c());
        assert!(app.should_quit());

        let (p, _) = Probe::new("a");
        let mut app = app_with(vec![p]);
        // Alt-q is not `q`.
        app.handle(UiEvent::Key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::ALT,
        )));
        assert!(!app.should_quit());
        app.handle(key('q'));
        assert!(app.should_quit());
    }

    #[test]
    fn confirm_quit_asks_first() {
        let (p, _) = Probe::new("a");
        let mut app = app_with(vec![p]);
        app.apply_opts(&RunOpts {
            confirm_quit: true,
            ..RunOpts::default()
        });
        app.handle(key('q'));
        assert!(!app.should_quit());
        assert_eq!(app.top_kind(), Some(OverlayKind::QuitConfirm));
        app.handle(key('n'));
        assert!(!app.should_quit());
        assert!(app.overlays.is_empty());

        app.handle(key('q'));
        app.handle(key('y'));
        assert!(app.should_quit());

        // Ctrl-C twice quits through the prompt.
        let (p, _) = Probe::new("a");
        let mut app = app_with(vec![p]);
        app.apply_opts(&RunOpts {
            confirm_quit: true,
            ..RunOpts::default()
        });
        app.handle(ctrl_c());
        assert!(!app.should_quit());
        app.handle(ctrl_c());
        assert!(app.should_quit());
    }

    /// issei: a view's `Suspend` is handed to the loop, not run by
    /// `step`, and only once.
    #[test]
    fn suspend_is_handed_over_not_run() {
        let (a, _) = Probe::new("a");
        let mut app = app_with(vec![a]);
        assert!(app.take_suspend().is_none());
        assert!(app.handle(key('S')), "asks for a redraw");
        let job = app.take_suspend().expect("job handed over");
        assert!(app.take_suspend().is_none(), "taken once");
        assert_eq!(job(), 42);
    }

    #[test]
    fn tabs_are_flat_and_numbered_with_dividers() {
        let (a, _) = Probe::new("a");
        let (b, _) = Probe::new("b");
        let (c, _) = Probe::new("c");
        let (d, _) = Probe::new("d");
        let (s, _) = Probe::new("s");
        let mut app = app_with(vec![a, b, c, d, s]);
        app.set_tab_dividers(&[2, 4]);
        assert_eq!(app.active(), 0);
        app.handle(key('3'));
        assert_eq!(app.active(), 2, "digits index every tab");
        app.handle(key('5'));
        assert_eq!(app.active(), 4);
        app.handle(key('6'));
        assert_eq!(app.active(), 4, "no sixth tab");
        app.handle(key(']'));
        assert_eq!(app.active(), 0, "wraps");
        app.handle(key('['));
        assert_eq!(app.active(), 4);
        app.handle(key('0'));
        assert_eq!(app.active(), 4, "0 and backtick do nothing");
        let bar = format!("{}", app.tab_bar(80));
        assert!(
            bar.contains(" 1 a ") && bar.contains(" 3 c ") && bar.contains(" 5 s "),
            "{bar}"
        );
        assert_eq!(bar.matches('│').count(), 2, "{bar}");
        assert!(bar.contains("  │  3 c "), "spaced when it fits: {bar}");
        // issei addition: too narrow for the spaced bar, the gaps go and
        // every digit and title stays.
        let narrow = format!("{}", app.tab_bar(30));
        assert_eq!(narrow, " issei  1 a  2 b │ 3 c  4 d │ 5 s ", "{narrow}");
    }

    #[test]
    fn view_switching_help_and_overlays() {
        let (a, _) = Probe::new("a");
        let (b, seen_b) = Probe::new("b");
        let (c, _) = Probe::new("c");
        let mut app = app_with(vec![a, b, c]);
        app.handle(key(']'));
        assert_eq!(app.active(), 1);
        app.handle(key('['));
        app.handle(key('['));
        assert_eq!(app.active(), 2, "wraps");
        app.handle(key('2'));
        assert_eq!(app.active(), 1);
        // The view sees every key first (it passed `[`); a digit with
        // no view behind it stays with the view.
        app.handle(key('7'));
        assert_eq!(app.active(), 1);
        assert_eq!(
            seen_b.borrow().keys,
            vec![KeyCode::Char('['), KeyCode::Char('7')]
        );

        // `?` toggles help; while it is up it has the keys: typed ones
        // filter it, Esc clears the filter, then `?` closes it.
        app.handle(key('?'));
        assert_eq!(app.top_kind(), Some(OverlayKind::Help));
        app.handle(key(']'));
        assert_eq!(app.active(), 1, "help swallowed the key");
        app.handle(key('q'));
        assert!(!app.should_quit(), "q is filter text in the help");
        app.handle(key('?'));
        assert_eq!(app.top_kind(), Some(OverlayKind::Help), "filtering");
        app.handle(code(KeyCode::Esc));
        assert_eq!(app.top_kind(), Some(OverlayKind::Help), "Esc cleared");
        app.handle(key('?'));
        assert!(app.overlays.is_empty());

        // A view-opened overlay; Esc closes the topmost.
        app.handle(key('o'));
        app.handle(key('?'));
        assert_eq!(app.overlays.len(), 2);
        app.handle(code(KeyCode::Esc));
        assert_eq!(app.overlays.len(), 1);
        assert_eq!(app.top_kind(), Some(OverlayKind::Host));
        app.handle(code(KeyCode::Esc));
        assert!(app.overlays.is_empty());
    }

    /// issei: every key the help lists as the shell's is one the shell
    /// answers (`keys::SHARED` minus the nav vocabulary; the dispatch is
    /// `global_key`, Ctrl-C and `F2`).
    #[test]
    fn every_shell_key_in_the_help_is_answered() {
        for r in keys::SHARED {
            for name in klug_help::expand_keys(r.keys) {
                if keys::NAV_KEYS.contains(&name.as_str()) || name == keys::PAGE_KEY {
                    continue;
                }
                let mut app = app_with((0..9).map(|_| Probe::new("t").0).collect());
                app.select(if name == "1" { 8 } else { 0 });
                // Esc closes a popup: give it one.
                app.handle(key('o'));
                let before = (app.active(), app.overlays.len());
                app.handle(UiEvent::Key(keys::event(&name).unwrap()));
                let after = (app.active(), app.overlays.len());
                assert!(
                    app.should_quit() || before != after,
                    "{name} ({}) did nothing",
                    r.full
                );
            }
        }
    }

    /// issei: `F2` pages the status bar in every state, a popup and a
    /// text field included, and another state starts on its first page.
    #[test]
    fn f2_pages_the_status_bar_from_anywhere() {
        let (p, _) = Probe::capturing("a");
        let mut app = app_with(vec![p]);
        let page = |app: &App<u32>| app.hint_page;
        app.handle(UiEvent::Key(keys::event("F2").unwrap()));
        assert_eq!(page(&app), 1, "a capturing view");
        app.handle(key('o'));
        app.handle(UiEvent::Key(keys::event("F2").unwrap()));
        assert_eq!(page(&app), 2, "under a popup");
        let mut term = Terminal::new(TestBackend::new(60, 6)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        assert_eq!(page(&app), 0, "the popup's table starts on page 1");
    }

    #[test]
    fn log_ring_keeps_the_last_500() {
        let (p, _) = Probe::new("a");
        let mut app = app_with(vec![p]);
        for i in 0..LOG_RING + 20 {
            app.handle(UiEvent::Log(LogLine::new(Level::INFO, "t", i.to_string())));
        }
        assert_eq!(app.log_lines().len(), LOG_RING);
        assert_eq!(app.log_lines().front().unwrap().text, "20");
    }

    #[test]
    fn a_flood_is_drained_in_budgets() {
        let (p, seen) = Probe::new("a");
        let mut app = app_with(vec![p]);
        let tx = app.sender();
        for i in 0..(BUS_BUDGET as u32 + 5) {
            tx.app(i);
        }
        let (t0, mut ticker) = clock();
        app.step(None, t0, &mut ticker);
        assert!(app.backlog);
        assert_eq!(seen.borrow().msgs.len(), BUS_BUDGET);
        app.step(None, t0, &mut ticker);
        assert!(!app.backlog);
        assert_eq!(seen.borrow().msgs.len(), BUS_BUDGET + 5);
    }

    #[test]
    fn renders_tab_bar_body_and_status_bar() {
        let (a, _) = Probe::new("record");
        let (b, _) = Probe::new("logs");
        let mut app = app_with(vec![a, b]);
        app.apply_opts(&RunOpts {
            title: "issei",
            ..RunOpts::default()
        });
        app.set_status_right("ollama ✓");
        app.set_status_middle(Some("REC 00:12".into()));
        let mut term = Terminal::new(TestBackend::new(60, 6)).unwrap();
        term.draw(|f| app.render(f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y: u16| (0..60).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert!(
            row(0).starts_with(" issei   1 record   2 logs "),
            "{:?}",
            row(0)
        );
        // Active tab highlighted, inactive muted.
        let theme = Theme::default();
        assert_eq!(buf[(10, 0)].bg, theme.selection);
        assert_eq!(buf[(21, 0)].fg, theme.muted);
        assert!(row(1).starts_with("BODY record"));
        let status = row(5);
        assert!(status.starts_with(" x do it"), "{status:?}");
        assert!(status.contains("? keys"), "{status:?}");
        assert!(status.contains("REC 00:12"), "{status:?}");
        assert!(status.ends_with(" ollama ✓ "), "{status:?}");
        assert_eq!(app.status_line(60), status);
    }

    #[test]
    fn headless_prints_logs_and_hands_over_messages_until_quit() {
        let bus: EventBus<u32> = EventBus::new();
        let tx = bus.sender();
        tx.log(LogLine::new(Level::WARN, "sono::capture", "no mic"));
        tx.app(7);
        tx.send(UiEvent::Tick);
        tx.quit();
        tx.app(8);
        let EventBus { rx, tx: own, .. } = bus;
        drop(own);
        let mut out = Vec::new();
        let mut got = Vec::new();
        headless_loop(rx, &mut out, |m| got.push(m));
        assert_eq!(got, vec![7]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            " WARN sono::capture: no mic\n"
        );
    }

    #[test]
    fn headless_ends_when_every_sender_is_gone() {
        let bus: EventBus<u32> = EventBus::new();
        let tx = bus.sender();
        let engine = std::thread::spawn(move || {
            tx.app(1);
        });
        let mut got = Vec::new();
        run_headless(bus, |m| got.push(m));
        engine.join().unwrap();
        assert_eq!(got, vec![1]);
    }
}
