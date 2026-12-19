//! One server-side session: an [`App`] plus the plumbing that binds it
//! to whichever client is currently attached.
//!
//! The session thread owns the `App` and never stops running while the
//! session lives. Clients come and go around it:
//!
//! ```text
//!   client socket ──reader thread──> msg_tx ──┐
//!                                             ├──> session thread (App loop)
//!   client socket <──writer thread── frame_rx ┘
//! ```
//!
//! Both helper threads are replaced wholesale on re-attach; the session
//! thread only ever sees [`SessionInput`] messages, so it doesn't care
//! how many clients have come and gone.

use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crossterm::event::Event;
use kludge_ipc::{
    ClientMsg, ClientOp, NormalizingBackend, OpenFileTarget, ServerMsg, SessionId, SessionInfo,
    TermCaps, WireBackend,
};
use kludge_tab_api::SessionCtx;
use ratatui::Terminal;
use ratatui_image::picker::{Picker, ProtocolType};

use crate::app::{App, Services};
use crate::frontend::{Frontend, OpOutcome, SessionOp};
use crate::server::Registry;

/// What reaches the session thread. Client messages arrive wrapped;
/// attach/detach are synthesized by the accept path.
enum SessionInput {
    Client(ClientMsg),
    /// A new client bound to this session.
    Attached(TermCaps),
    /// The current client went away - its connection ended, or it moved
    /// to another session; keep running, stop rendering.
    Detached,
    /// No client can come back on its own (8.19.1): after `Detached`
    /// when the connection ended (not a switch) and no client that
    /// switched away from here is still connected, or when the last such
    /// client disconnects. Acted on only while nobody is attached.
    ClientGone,
    /// End the session for good (`kludge --end`). The loop exits, the
    /// `App` — tabs, buffers, debug session — is dropped, and an
    /// attached client is told to quit.
    End,
    /// This session's client asked to move (`ClientMsg::Switch`) and the
    /// reader refused: the client stays; the switcher shows why.
    SwitchRefused(String),
}

/// The tab in front and the tabs built, for `kludge --list` / `kludge
/// server status`. Updated on each draw.
#[derive(Default)]
struct TabSummary {
    active: String,
    built: Vec<String>,
}

/// Handle the accept loop keeps for a live session.
pub struct SessionHandle {
    pub id: SessionId,
    cwd: PathBuf,
    started: Instant,
    /// Where to push input for the session thread.
    input_tx: Sender<SessionInput>,
    /// Where the session's rendered frames go. Swapped on re-attach.
    out: Arc<Mutex<Option<UnixStream>>>,
    attached: Arc<AtomicBool>,
    /// Name of the tab currently in front, for `kludge --list`.
    active_tab: Arc<Mutex<TabSummary>>,
    /// Editor buffers open, for `kludge --list`. Updated on each draw.
    buffers: Arc<AtomicU32>,
    /// The registry, for a reader handing its client to another session
    /// (`ClientMsg::Switch`). Weak: the registry holds this handle.
    registry: Weak<Registry>,
    /// Client connections that switched away from this session and are
    /// still connected: any of them can switch back (8.19.1).
    away: Arc<AtomicUsize>,
}

impl SessionHandle {
    /// Ask the session to end for good. Returns once the request is
    /// queued; the session leaves the registry when its loop has exited.
    pub fn end(&self) {
        let _ = self.input_tx.send(SessionInput::End);
    }

    pub fn attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed)
    }

    pub fn info(&self) -> SessionInfo {
        // One lock: two in one struct literal would hold the first guard
        // to the end of the statement and deadlock on the second.
        let (active_tab, built_tabs) = {
            let t = self.active_tab.lock().unwrap_or_else(|e| e.into_inner());
            (t.active.clone(), t.built.clone())
        };
        SessionInfo {
            id: self.id,
            cwd: self.cwd.clone(),
            active_tab,
            built_tabs,
            attached: self.attached(),
            age_secs: self.started.elapsed().as_secs(),
            buffers: self.buffers.load(Ordering::Relaxed),
        }
    }

    /// Bind a freshly-handshaked client to this session.
    ///
    /// Installs the new write half, then spawns a reader thread that
    /// pumps the client's messages into the session loop. Called both
    /// for a brand-new session and for a re-attach.
    pub fn attach_client(&self, reader: UnixStream, writer: UnixStream, caps: TermCaps) {
        self.attached.store(true, Ordering::Relaxed);
        self.bind(reader, writer, caps, Vec::new());
    }

    /// [`SessionHandle::attach_client`] only when no client is attached
    /// (checked and claimed in one step); else the streams come back.
    /// `left`: the sessions this client switched away from (8.19.1).
    #[allow(clippy::result_large_err)]
    pub fn try_attach_client(
        &self,
        reader: UnixStream,
        writer: UnixStream,
        caps: TermCaps,
        left: Vec<SessionId>,
    ) -> Result<(), (UnixStream, UnixStream)> {
        if self
            .attached
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return Err((reader, writer));
        }
        self.bind(reader, writer, caps, left);
        Ok(())
    }

    /// A client that switched away from here is back on this session
    /// (`gone: false`), or its connection ended (`gone: true`: when it was
    /// the last such client and nobody is attached, no client can come
    /// back - the session hears `ClientGone`).
    fn away_ended(&self, gone: bool) {
        let prev = drop_one(&self.away);
        if gone && prev == 1 && !self.attached() {
            let _ = self.input_tx.send(SessionInput::ClientGone);
        }
    }

    fn bind(&self, reader: UnixStream, writer: UnixStream, caps: TermCaps, left: Vec<SessionId>) {
        *self.out.lock().unwrap_or_else(|e| e.into_inner()) = Some(writer);
        let _ = self.input_tx.send(SessionInput::Attached(caps.clone()));

        let tx = self.input_tx.clone();
        let attached = self.attached.clone();
        let out = self.out.clone();
        let registry = self.registry.clone();
        let away = self.away.clone();
        let id = self.id;
        std::thread::Builder::new()
            .name(format!("kludge-session-{}-reader", self.id))
            .spawn(move || {
                let mut reader = reader;
                // The client's terminal as it is now, for a switch.
                let mut caps = caps;
                loop {
                    match kludge_ipc::read_msg::<_, ClientMsg>(&mut reader) {
                        Ok(ClientMsg::Bye) | Ok(ClientMsg::Detach) => break,
                        Ok(ClientMsg::Switch(to)) => {
                            // Counted before the hand-over: the client may
                            // be gone from `to` before this line runs again.
                            away.fetch_add(1, Ordering::AcqRel);
                            let next = left_after_switch(&left, id, to);
                            match hand_over(&registry, id, to, reader, &out, &caps, next) {
                                // The client is the other session's now;
                                // this one carries on detached - a switch,
                                // so the client may come back: no
                                // `ClientGone`.
                                Ok(()) => {
                                    // Queued before the session shows as
                                    // free, so a switch back's `Attached`
                                    // always follows it.
                                    let _ = tx.send(SessionInput::Detached);
                                    attached.store(false, Ordering::Release);
                                    if left.contains(&to)
                                        && let Some(h) = registry.upgrade().and_then(|r| r.get(to))
                                    {
                                        h.away_ended(false);
                                    }
                                    return;
                                }
                                Err((back, reason)) => {
                                    drop_one(&away);
                                    reader = back;
                                    let _ = tx.send(SessionInput::SwitchRefused(reason));
                                }
                            }
                        }
                        Ok(msg) => {
                            if let ClientMsg::Resize { cols, rows } = &msg {
                                (caps.cols, caps.rows) = (*cols, *rows);
                            }
                            if tx.send(SessionInput::Client(msg)).is_err() {
                                // Session thread is gone.
                                return;
                            }
                        }
                        // Any read error means this client is gone —
                        // a clean disconnect and a crashed terminal
                        // are the same thing from here.
                        Err(_) => break,
                    }
                }
                // The writer cleared and `Detached` queued before the
                // session shows as free: a client attaching next keeps its
                // writer, and its `Attached` follows.
                *out.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let _ = tx.send(SessionInput::Detached);
                attached.store(false, Ordering::Release);
                // The connection ended. Nothing comes back here unless a
                // client that switched away is still connected.
                if away.load(Ordering::Acquire) == 0 {
                    let _ = tx.send(SessionInput::ClientGone);
                }
                // ... and the sessions this client left can no longer
                // see it come back.
                if let Some(reg) = registry.upgrade() {
                    for s in left {
                        if let Some(h) = reg.get(s) {
                            h.away_ended(true);
                        }
                    }
                }
            })
            .ok();
    }
}

/// Take one from a count, never below zero; the count before.
fn drop_one(n: &AtomicUsize) -> usize {
    n.try_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_sub(1))
        .unwrap_or(0)
}

/// The sessions a client has switched away from after it moves from
/// `from` to `to`: `from` joins, `to` leaves (it is the client's now).
fn left_after_switch(left: &[SessionId], from: SessionId, to: SessionId) -> Vec<SessionId> {
    let mut next: Vec<SessionId> = left.iter().copied().filter(|&s| s != to).collect();
    if !next.contains(&from) {
        next.push(from);
    }
    next
}

/// `ClientMsg::Switch(to)` read by session `from`'s reader: give this
/// client (`reader` and the write half in `out`) to session `to`, exactly
/// as `--attach` binds one - `Attached { session_id }`, then the target's
/// full repaint. Refused (the reader back, and why) when `to` is gone,
/// is `from`, or has a client already. `left`: the sessions the client
/// will have switched away from, for its reader there.
fn hand_over(
    registry: &Weak<Registry>,
    from: SessionId,
    to: SessionId,
    reader: UnixStream,
    out: &Arc<Mutex<Option<UnixStream>>>,
    caps: &TermCaps,
    left: Vec<SessionId>,
) -> Result<(), (UnixStream, String)> {
    let Some(target) = registry.upgrade().and_then(|r| r.get(to)) else {
        return Err((reader, format!("no session {to}")));
    };
    if to == from {
        return Err((reader, format!("already in session {to}")));
    }
    if target.attached() {
        return Err((reader, format!("session {to} is attached to another client")));
    }
    let Some(mut writer) = out.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return Err((reader, "this client is gone".into()));
    };
    if kludge_ipc::write_msg(&mut writer, &ServerMsg::Attached { session_id: to }).is_err() {
        return Err((reader, "this client is gone".into()));
    }
    match target.try_attach_client(reader, writer, caps.clone(), left) {
        Ok(()) => {
            eprintln!("kludge server: a client moved from session {from} to session {to}");
            Ok(())
        }
        Err((reader, writer)) => {
            // Lost a race to another client: stay here.
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(writer);
            Err((reader, format!("session {to} is attached to another client")))
        }
    }
}

/// Start a session: its own thread, its own `App`, sharing `services`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_session(
    id: SessionId,
    cwd: PathBuf,
    ctx: SessionCtx,
    caps: TermCaps,
    services: Arc<Services>,
    registry: Arc<Registry>,
    shutdown: Arc<AtomicBool>,
) -> Arc<SessionHandle> {
    // The session's tabs know its id (the Editor's workspace note).
    ctx.set_session_id(id);
    let (input_tx, input_rx) = channel::<SessionInput>();
    // Bounded: a client that stops reading costs at most
    // `frame_queue::MAX_FRAMES` frames, then the newest picture wins
    // (see `kludge_ipc::frame_queue`).
    let (frame_tx, frame_rx) = kludge_ipc::frame_queue::channel();
    let out: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));
    let attached = Arc::new(AtomicBool::new(false));
    let active_tab = Arc::new(Mutex::new(TabSummary::default()));
    let buffers = Arc::new(AtomicU32::new(0));

    let handle = Arc::new(SessionHandle {
        id,
        cwd,
        started: Instant::now(),
        input_tx,
        out: out.clone(),
        attached: attached.clone(),
        active_tab: active_tab.clone(),
        buffers: buffers.clone(),
        registry: Arc::downgrade(&registry),
        away: Arc::new(AtomicUsize::new(0)),
    });

    // Writer thread: drains rendered frames and writes them to
    // whichever client is currently bound. Frames produced while
    // detached are dropped on the floor — the next attach forces a
    // full repaint anyway.
    {
        let out = out.clone();
        std::thread::Builder::new()
            .name(format!("kludge-session-{id}-writer"))
            .spawn(move || {
                while let Some(msg) = frame_rx.recv() {
                    let mut guard = out.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(stream) = guard.as_mut() else {
                        continue;
                    };
                    if kludge_ipc::write_msg(stream, &msg).is_err() {
                        // Client vanished mid-write; the reader thread
                        // will notice and post Detached.
                        *guard = None;
                    }
                }
            })
            .ok();
    }

    {
        let handle_for_thread = handle.clone();
        let open_workspaces = services.open_workspaces.clone();
        let debug_sets = services.debug_sets.clone();
        std::thread::Builder::new()
            .name(format!("kludge-session-{id}"))
            .spawn(move || {
                let control = SessionControl {
                    registry: registry.clone(),
                    services: services.clone(),
                    shutdown: shutdown.clone(),
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_session(
                        id, ctx, caps, services, input_rx, frame_tx, attached, active_tab, buffers,
                        shutdown, control,
                    )
                }));
                // The code the client exits with: the app's (an edit
                // session's `:cq` is 1), 1 for a session that failed.
                let code = match result {
                    Ok(Ok(code)) => code,
                    Ok(Err(e)) => {
                        eprintln!("kludge server: session {id} ended: {e}");
                        1
                    }
                    // One session panicking must not take the server —
                    // and the other nine clients — down with it.
                    Err(_) => {
                        eprintln!("kludge server: session {id} panicked; session closed");
                        1
                    }
                };
                // Every end - a quit, an error, a panic - forgets the
                // workspace this session had in front.
                open_workspaces.remove(id);
                // ... and the debug set it had open, with any note for it.
                debug_sets.remove(id);
                // Tell the client to exit, then drop out of the registry.
                {
                    let mut guard = handle_for_thread.out.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(stream) = guard.as_mut() {
                        let _ = kludge_ipc::write_msg(stream, &ServerMsg::Quit { code });
                    }
                    *guard = None;
                }
                registry.remove(id);
            })
            .ok();
    }

    handle
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    id: SessionId,
    ctx: SessionCtx,
    caps: TermCaps,
    services: Arc<Services>,
    input_rx: Receiver<SessionInput>,
    frame_tx: kludge_ipc::FrameSender,
    attached: Arc<AtomicBool>,
    active_tab: Arc<Mutex<TabSummary>>,
    buffers: Arc<AtomicU32>,
    shutdown: Arc<AtomicBool>,
    control: SessionControl,
) -> io::Result<i32> {
    let picker = picker_from_caps(&caps);
    let mut app = App::new_session(services, picker, ctx);
    let frames = frame_tx.repaint_handle();
    // The glyph widths are view state: this client's terminal, measured
    // at attach. `absorb(Attached)` replaces them on every (re-)attach.
    let backend = NormalizingBackend::new(
        WireBackend::new(caps.cols.max(1), caps.rows.max(1), frame_tx),
        caps.glyph_widths.clone(),
    );
    let last_caps = caps.clone();
    // `WireBackend::Error` is `Infallible`, so this can only be `Ok`.
    let terminal = Terminal::new(backend).expect("WireBackend construction is infallible");

    let mut fe = WireFrontend {
        id,
        terminal,
        input_rx,
        attached,
        active_tab,
        buffers,
        shutdown,
        pending_events: std::collections::VecDeque::new(),
        next_op_id: 1,
        finished: false,
        redraw_pending: true,
        frames,
        open_tab: None,
        open_files: None,
        control,
        caps: last_caps,
        session_note: None,
        client_gone: false,
    };
    app.run(&mut fe)?;
    Ok(app.exit_code())
}

/// Rebuild the client's image capabilities server-side.
///
/// The probe has to happen on the client — it needs the real tty — so
/// the results ride in on [`TermCaps`] and get reassembled here. Font
/// size matters: it's what image widgets use to work out how many cells
/// a picture occupies.
fn picker_from_caps(caps: &TermCaps) -> Picker {
    let (w, h) = caps.font_size;
    // `from_fontsize` is deprecated in favour of `from_query_stdio`,
    // but querying is exactly what the server cannot do: it has no tty.
    // The client already ran the probe and sent us the answer, so this
    // is the constructor that fits — reinstating a stdio query here
    // would probe the daemon's (nonexistent) terminal instead.
    #[allow(deprecated)]
    let mut picker = if w > 0 && h > 0 {
        Picker::from_fontsize((w, h))
    } else {
        Picker::halfblocks()
    };
    match caps.image_protocol.as_str() {
        "kitty" => picker.set_protocol_type(ProtocolType::Kitty),
        "sixel" => picker.set_protocol_type(ProtocolType::Sixel),
        "iterm2" | "iterm" => picker.set_protocol_type(ProtocolType::Iterm2),
        // "halfblocks" and anything unrecognised keep the halfblocks
        // fallback, which every terminal can render.
        _ => {}
    }
    picker
}

/// What a session needs to list, start, end and switch sessions (the
/// session switcher).
struct SessionControl {
    registry: Arc<Registry>,
    services: Arc<Services>,
    shutdown: Arc<AtomicBool>,
}

/// The server side of a client connection, as the session loop sees it.
struct WireFrontend {
    id: SessionId,
    terminal: Terminal<NormalizingBackend<WireBackend>>,
    input_rx: Receiver<SessionInput>,
    attached: Arc<AtomicBool>,
    active_tab: Arc<Mutex<TabSummary>>,
    buffers: Arc<AtomicU32>,
    shutdown: Arc<AtomicBool>,
    /// Input events pulled off the channel while waiting for something
    /// else (an `OpResult`). Drained before reading the channel again
    /// so keystrokes never get reordered or lost.
    pending_events: std::collections::VecDeque<Event>,
    next_op_id: u64,
    finished: bool,
    /// A full repaint is owed (fresh attach or resize).
    redraw_pending: bool,
    /// The outbound queue's repaint flag: it dropped frames a client
    /// did not read, so the next draw must be whole.
    frames: kludge_ipc::RepaintHandle,
    /// A `ClientMsg::OpenTab` (the tab, its targets) waiting for the app
    /// loop.
    open_tab: Option<(String, Vec<String>)>,
    /// A `ClientMsg::OpenFiles` waiting for the app loop.
    open_files: Option<Vec<OpenFileTarget>>,
    /// The registry and shared layers, for the session switcher.
    control: SessionControl,
    /// The attached client's terminal (a new session from the switcher
    /// is spawned for it).
    caps: TermCaps,
    /// A refused switch, for the switcher.
    session_note: Option<String>,
    /// `SessionInput::ClientGone` came while nobody was attached; taken
    /// by `take_client_gone`.
    client_gone: bool,
}

impl WireFrontend {
    /// Handle a non-input message inline. Returns the event to hand to
    /// the app, if this message carried one.
    fn absorb(&mut self, msg: SessionInput) -> Option<Event> {
        match msg {
            SessionInput::Client(ClientMsg::Input(ev)) => Some(ev),
            SessionInput::Client(ClientMsg::Resize { cols, rows }) => {
                (self.caps.cols, self.caps.rows) = (cols, rows);
                self.apply_size(cols, rows);
                // Tabs that lay out against the terminal size want to
                // hear about this too.
                Some(Event::Resize(cols, rows))
            }
            SessionInput::Attached(caps) => {
                self.attached.store(true, Ordering::Relaxed);
                // A client is here: nothing is orphaned.
                self.client_gone = false;
                self.caps = caps.clone();
                eprintln!(
                    "kludge server: session {} glyph widths: {}",
                    self.id,
                    caps.glyph_widths.describe()
                );
                // A re-attach may come from a different terminal; the
                // `clear` in `apply_size` repaints every cell under the
                // new widths.
                self.terminal.backend_mut().set_widths(caps.glyph_widths);
                self.apply_size(caps.cols, caps.rows);
                // A re-attached client has a blank screen; owe it a full
                // paint even if nothing else changed this tick.
                self.redraw_pending = true;
                None
            }
            SessionInput::Detached => {
                self.attached.store(false, Ordering::Relaxed);
                None
            }
            // A client may have attached since it was sent (`attached` is
            // set by the attach path before its `Attached` arrives).
            SessionInput::ClientGone => {
                if !self.attached.load(Ordering::Acquire) {
                    self.client_gone = true;
                }
                None
            }
            SessionInput::End => {
                self.finished = true;
                None
            }
            SessionInput::SwitchRefused(reason) => {
                self.session_note = Some(reason);
                None
            }
            // `OpResult` outside `run_op` means the client answered an
            // op we already gave up on. Nothing to do.
            SessionInput::Client(ClientMsg::OpResult { .. }) => None,
            // Delivered to the app by `take_open_tab`, between events.
            SessionInput::Client(ClientMsg::OpenTab { name, targets }) => {
                self.open_tab = Some((name, targets));
                None
            }
            // The same, by `take_open_files`: it makes this an edit session.
            SessionInput::Client(ClientMsg::OpenFiles { targets }) => {
                self.open_files = Some(targets);
                None
            }
            // Handshake messages belong to the accept path, never to an
            // attached client's stream.
            SessionInput::Client(ClientMsg::Hello { .. } | ClientMsg::Caps(_)) => None,
            // The reader acts on a switch itself; it never forwards one.
            SessionInput::Client(ClientMsg::Switch(_)) => None,
            SessionInput::Client(ClientMsg::Detach) | SessionInput::Client(ClientMsg::Bye) => {
                self.attached.store(false, Ordering::Relaxed);
                None
            }
            // Control requests only arrive on a control connection,
            // never on an attached client's stream.
            SessionInput::Client(
                ClientMsg::EndSession { .. }
                | ClientMsg::EndDetached
                | ClientMsg::Status
                | ClientMsg::ConfigPut { .. }
                | ClientMsg::EnvPut { .. }
                | ClientMsg::EnvEdit { .. }
                | ClientMsg::BundleImport { .. }
                | ClientMsg::DbOp(_)
                | ClientMsg::KgIndex { .. }
                | ClientMsg::NotesAdd { .. }
                | ClientMsg::HttpImport { .. }
                | ClientMsg::HttpCurlImport(_)
                | ClientMsg::HttpUrlImport(_)
                | ClientMsg::HttpEntryDelete { .. }
                | ClientMsg::HttpProviderSave { .. }
                | ClientMsg::HttpFlowsAdopt
                | ClientMsg::DebugSetEnded { .. }
                | ClientMsg::DebugSetRelaunch { .. }
                | ClientMsg::DebugSetClose { .. }
                | ClientMsg::DebugSetJoin { .. }
                | ClientMsg::DebugProjectStop { .. },
            ) => None,
        }
    }

    /// Resize the backend and force a full repaint.
    ///
    /// Both halves matter: ratatui diffs against its previous buffer,
    /// so painting a new geometry against the old one leaves debris on
    /// the client's screen.
    fn apply_size(&mut self, cols: u16, rows: u16) {
        self.terminal.backend_mut().inner_mut().resize(cols.max(1), rows.max(1));
        let _ = self.terminal.clear();
        self.redraw_pending = true;
    }
}

impl Frontend for WireFrontend {
    fn draw(&mut self, app: &mut App) -> io::Result<()> {
        *self.active_tab.lock().unwrap_or_else(|e| e.into_inner()) = TabSummary {
            active: app.active_tab_name().to_string(),
            built: app.built_tabs(),
        };
        self.buffers
            .store(app.open_buffers() as u32, Ordering::Relaxed);
        // Collect skip cells *inside* the draw closure. ratatui's diff
        // drops them before `Backend::draw` sees them (that's how a
        // local terminal avoids overpainting an image), so they never
        // reach the frame on their own. We must scan `frame.buffer_mut`
        // — the buffer being rendered — and not the terminal's buffer
        // afterwards: `draw` ends with `swap_buffers`, which resets the
        // buffer `current_buffer_mut` then points at, so a post-draw
        // scan finds nothing. See `ServerMsg::Frame::skip`.
        let mut skip: Vec<(u16, u16)> = Vec::new();
        let _ = self.terminal.draw(|frame| {
            app.render(frame);
            let buf = frame.buffer_mut();
            let area = buf.area;
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    if buf[(x, y)].skip {
                        skip.push((x, y));
                    }
                }
            }
        });
        if !skip.is_empty() {
            // The draw's own frame already went out (without these
            // cells); send the skip map as a cells-less follow-up. The
            // client applies both before its next paint.
            self.terminal.backend_mut().inner_mut().send(ServerMsg::Frame {
                cells: Vec::new(),
                cursor: None,
                cursor_visible: true,
                skip,
            });
        }
        Ok(())
    }

    fn next_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        if let Some(ev) = self.pending_events.pop_front() {
            return Ok(Some(ev));
        }
        if self.shutdown.load(Ordering::Relaxed) {
            self.finished = true;
            return Ok(None);
        }
        match self.input_rx.recv_timeout(timeout) {
            Ok(msg) => Ok(self.absorb(msg)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            // Every sender is gone, so no client can ever attach again.
            Err(RecvTimeoutError::Disconnected) => {
                self.finished = true;
                Ok(None)
            }
        }
    }

    fn input_pending(&mut self) -> bool {
        if !self.pending_events.is_empty() {
            return true;
        }
        // Take what the reader queued: the messages that are not input
        // (a resize's size, an attach) take effect here as they would in
        // `next_event`; an input event waits in `pending_events`.
        while let Ok(msg) = self.input_rx.try_recv() {
            if let Some(ev) = self.absorb(msg) {
                self.pending_events.push_back(ev);
                return true;
            }
        }
        false
    }

    fn run_op(&mut self, op: ClientOp) -> io::Result<OpOutcome> {
        // Nobody is attached, so there is no tty to run this on.
        // Reporting failure is the honest answer: the editor's
        // install-then-retry flow checks `success` and won't spin.
        if !self.attached.load(Ordering::Relaxed) {
            return Ok(OpOutcome::default());
        }
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        self.terminal
            .backend_mut()
            .inner_mut()
            .send(ServerMsg::RunOnClient { id: op_id, op });

        // Block until the client reports back, buffering anything else
        // that arrives meanwhile. The client is busy running a child
        // process against its tty, which can take as long as the user
        // likes — there is deliberately no timeout.
        loop {
            match self.input_rx.recv() {
                Ok(SessionInput::Client(ClientMsg::OpResult {
                    id,
                    success,
                    stdout,
                })) if id == op_id => {
                    // The client tore its screen down and put it back,
                    // so nothing we previously drew is still there:
                    // reset the diff base and owe a full repaint.
                    let _ = self.terminal.clear();
                    self.redraw_pending = true;
                    return Ok(OpOutcome { success, stdout });
                }
                Ok(SessionInput::Detached) => {
                    // Client vanished mid-op; it is never answering.
                    self.attached.store(false, Ordering::Relaxed);
                    return Ok(OpOutcome::default());
                }
                // Ended while the client ran an op: stop waiting for it.
                Ok(SessionInput::End) => {
                    self.finished = true;
                    return Ok(OpOutcome::default());
                }
                Ok(other) => {
                    if let Some(ev) = self.absorb(other) {
                        self.pending_events.push_back(ev);
                    }
                }
                Err(_) => {
                    self.finished = true;
                    return Ok(OpOutcome::default());
                }
            }
        }
    }

    fn attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed)
    }

    fn redraw_requested(&mut self) -> bool {
        // The queue coalesced: reset the diff base (`clear` sends the
        // `Redraw` the queue waits for) and draw everything.
        if self.frames.take_repaint() {
            let _ = self.terminal.clear();
            self.redraw_pending = true;
        }
        std::mem::take(&mut self.redraw_pending)
    }

    fn take_client_gone(&mut self) -> bool {
        std::mem::take(&mut self.client_gone)
    }

    fn take_open_tab(&mut self) -> Option<(String, Vec<String>)> {
        self.open_tab.take()
    }

    fn take_open_files(&mut self) -> Option<Vec<OpenFileTarget>> {
        self.open_files.take()
    }

    fn sessions(&mut self) -> Option<Vec<SessionInfo>> {
        Some(self.control.registry.list())
    }

    fn session_id(&self) -> Option<SessionId> {
        Some(self.id)
    }

    fn session_op(&mut self, op: SessionOp) -> Result<String, String> {
        let reg = self.control.registry.clone();
        match op {
            SessionOp::Switch(to) => {
                let target = reg.get(to).ok_or_else(|| format!("no session {to}"))?;
                if to == self.id {
                    return Err(format!("already in session {to}"));
                }
                if target.attached() {
                    return Err(format!("session {to} is attached to another client"));
                }
                if !self.attached.load(Ordering::Relaxed) {
                    return Err("no client to move".into());
                }
                // The client answers with `ClientMsg::Switch`; this
                // session's reader then hands it over.
                self.terminal
                    .backend_mut()
                    .inner_mut()
                    .send(ServerMsg::SwitchTo { id: to });
                Ok(format!("switching to session {to}"))
            }
            SessionOp::New { cwd, shell } => {
                if !self.attached.load(Ordering::Relaxed) {
                    return Err("no client to move".into());
                }
                let id = reg.allocate_id();
                let ctx = SessionCtx::new(cwd.clone(), shell);
                let handle = spawn_session(
                    id,
                    cwd,
                    ctx,
                    self.caps.clone(),
                    self.control.services.clone(),
                    reg.clone(),
                    self.control.shutdown.clone(),
                );
                reg.insert(handle);
                self.terminal
                    .backend_mut()
                    .inner_mut()
                    .send(ServerMsg::SwitchTo { id });
                Ok(format!("started session {id}; switching"))
            }
            SessionOp::End(id) => {
                let target = reg.get(id).ok_or_else(|| format!("no session {id}"))?;
                if id == self.id {
                    return Err("this session: q ends it".into());
                }
                if target.attached() {
                    return Err(format!("session {id} has a client: only a detached one ends here"));
                }
                target.end();
                eprintln!("kludge server: session {id} ended from session {}'s switcher", self.id);
                Ok(format!("ending session {id}"))
            }
        }
    }

    fn take_session_note(&mut self) -> Option<String> {
        self.session_note.take()
    }

    fn finished(&self) -> bool {
        self.finished || self.shutdown.load(Ordering::Relaxed)
    }

    fn leave(&mut self) -> io::Result<()> {
        eprintln!("kludge server: session {} closed", self.id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client's trail of sessions it switched away from: the one it
    /// leaves joins, the one it lands on drops out, nothing twice.
    #[test]
    fn the_sessions_left_follow_each_switch() {
        let a_to_b = left_after_switch(&[], 1, 2);
        assert_eq!(a_to_b, vec![1]);
        let b_to_c = left_after_switch(&a_to_b, 2, 3);
        assert_eq!(b_to_c, vec![1, 2]);
        let c_to_a = left_after_switch(&b_to_c, 3, 1);
        assert_eq!(c_to_a, vec![2, 3]);
        assert_eq!(left_after_switch(&c_to_a, 1, 2), vec![3, 1]);
    }

    #[test]
    fn drop_one_never_goes_below_zero() {
        let n = AtomicUsize::new(1);
        assert_eq!(drop_one(&n), 1);
        assert_eq!(drop_one(&n), 0);
        assert_eq!(n.load(Ordering::Acquire), 0);
    }
}
