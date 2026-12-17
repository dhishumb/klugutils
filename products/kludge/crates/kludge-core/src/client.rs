//! The thin client: owns a real terminal, owns no state.
//!
//! Its whole job is to forward input up to the server and paint the
//! cell diffs that come back. The one exception is [`ClientOp`]: work
//! that needs a real tty (suspend to a shell, run an installer, drive
//! `fzf`) can only happen here, so the server asks and the client
//! performs.

use std::io::{self, BufWriter, Stdout, Write, stdout};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crossterm::execute;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use kludge_ipc::{
    Attach, ClientMsg, ClientOp, ClientSettings, OpenFileTarget, PROTOCOL_VERSION, ServerMsg,
    ServerStatus, SessionId, SessionInfo, TermCaps,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui_image::picker::ProtocolType;

use crate::paths;

/// Print a line to stdout, tolerating a closed pipe.
///
/// `println!` panics when the write fails, so `kludge --list | head`
/// would take the whole process down with a "failed printing to stdout"
/// panic. Restoring the default SIGPIPE disposition process-wide isn't
/// an option: the server writes frames to client sockets, and a client
/// vanishing mid-write would then kill the daemon and everybody else's
/// session with it.
macro_rules! outln {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// The terminal's size, with a sane fallback.
///
/// `crossterm::terminal::size` can succeed and still report `0x0` — a
/// pty whose window size was never set does exactly that. Rendering
/// against zero would paint nothing at all, so treat it the same as a
/// failed query.
fn terminal_size() -> (u16, u16) {
    match crossterm::terminal::size() {
        Ok((cols, rows)) if cols > 0 && rows > 0 => (cols, rows),
        _ => (80, 24),
    }
}

/// How a `kludge` invocation wants to reach the server.
pub enum ClientMode {
    /// Start a new session (auto-spawning a server if needed).
    New,
    /// Start a new session with the tab called `name` in front
    /// (`kludge config edit` -> `Settings`), handing it the targets
    /// (`kludge --tab http --request <path>`: `request:<path>`).
    NewWithTab(String, Vec<String>),
    /// Start an edit session on these files (`kludge <file>[:line[:col]]
    /// ...`, kludge as `$EDITOR`): runs until the last one closes, and
    /// `run` returns the code the session ended with (`:cq`: 1).
    Edit(Vec<OpenFileTarget>),
    /// Re-attach to an existing session.
    Attach(SessionId),
    /// Print the session list and exit.
    List,
    /// End one session for good.
    End(SessionId),
    /// End every session with no client attached.
    EndDetached,
}

/// Connect (spawning a server if needed) and run until the session ends.
/// Returns the code the process should exit with: the session's
/// (`ServerMsg::Quit`), 0 for everything that is not a session.
pub fn run(mode: ClientMode) -> color_eyre::Result<i32> {
    match mode {
        ClientMode::List => {
            let sessions = list_sessions()?;
            print_sessions(&sessions);
            Ok(0)
        }
        ClientMode::New => attach(Attach::New, None),
        ClientMode::NewWithTab(name, targets) => {
            attach(Attach::New, Some(ClientMsg::OpenTab { name, targets }))
        }
        ClientMode::Edit(targets) => attach(Attach::New, Some(ClientMsg::OpenFiles { targets })),
        ClientMode::Attach(id) => attach(Attach::Resume(id), None),
        ClientMode::End(id) => end_sessions(ClientMsg::EndSession { id }).map(|()| 0),
        ClientMode::EndDetached => end_sessions(ClientMsg::EndDetached).map(|()| 0),
    }
}

/// Send one control request over an `Attach::Control` connection and
/// return the server's reply.
fn control(request: ClientMsg) -> color_eyre::Result<ServerMsg> {
    let mut stream = connect()?;
    hello(&mut stream, Attach::Control)?;
    kludge_ipc::write_msg(&mut stream, &request)?;
    stream.flush()?;
    match kludge_ipc::read_msg::<_, ServerMsg>(&mut stream)? {
        ServerMsg::Refused { reason } => Err(color_eyre::eyre::eyre!(reason)),
        reply => Ok(reply),
    }
}

/// `kludge --end <id>` / `--end-detached`.
fn end_sessions(request: ClientMsg) -> color_eyre::Result<()> {
    if !crate::server::server_running() {
        outln!("no kludge server running");
        return Ok(());
    }
    let asked_for = match &request {
        ClientMsg::EndSession { id } => Some(*id),
        _ => None,
    };
    match control(request)? {
        ServerMsg::Ended { ids } if ids.is_empty() => match asked_for {
            Some(id) => {
                return Err(color_eyre::eyre::eyre!(
                    "session {id} did not end within 5s - see the server log"
                ));
            }
            None => outln!("no detached sessions"),
        },
        ServerMsg::Ended { ids } => {
            let list: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
            outln!("ended session(s): {}", list.join(", "));
        }
        other => {
            return Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}"));
        }
    }
    Ok(())
}

/// Save config document `doc` through the running server, which
/// validates, saves and reloads it. Returns the reload's warnings.
pub fn config_put(doc: &str, text: &str) -> color_eyre::Result<Vec<String>> {
    match control(ClientMsg::ConfigPut {
        doc: doc.to_string(),
        text: text.to_string(),
    })? {
        ServerMsg::ConfigPutOk { warnings } => Ok(warnings),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Merge `.env` text into part `section` of profile `profile` through
/// the running server. Returns `(added, replaced, unchanged)`.
pub fn env_put(
    profile: &str,
    section: kludge_storage::Section,
    text: &str,
) -> color_eyre::Result<(usize, usize, usize)> {
    match control(ClientMsg::EnvPut {
        profile: profile.to_string(),
        section: section.label().to_string(),
        text: text.to_string(),
    })? {
        ServerMsg::EnvPutOk {
            added,
            replaced,
            unchanged,
        } => Ok((added, replaced, unchanged)),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Set or remove keys of profile `profile` through the running server
/// (`kludge profile set` / `unset`). A refusal is the server's reason.
pub fn env_edit(
    profile: &str,
    edit: kludge_ipc::EnvEdit,
) -> color_eyre::Result<kludge_ipc::EnvEdited> {
    match control(ClientMsg::EnvEdit {
        profile: profile.to_string(),
        edit,
    })? {
        ServerMsg::EnvEditOk(done) => Ok(done),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Import a config bundle through the running server, which saves,
/// reloads and answers with what changed.
pub fn bundle_import(
    text: &str,
    mode: &str,
    only: Option<&str>,
) -> color_eyre::Result<Vec<String>> {
    match control(ClientMsg::BundleImport {
        text: text.to_string(),
        mode: mode.to_string(),
        only: only.map(str::to_string),
    })? {
        ServerMsg::BundleImportOk { lines } => Ok(lines),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Run a `kludge db` write in the running server. Returns its lines.
pub fn db_op(op: kludge_ipc::DbOp) -> color_eyre::Result<Vec<String>> {
    match control(ClientMsg::DbOp(op))? {
        ServerMsg::DbOpOk { lines } => Ok(lines),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Index code roots with the running server's shared index (`roots`
/// absolute; empty = every root). Returns one result per root.
pub fn kg_index(
    roots: Vec<PathBuf>,
    reset: bool,
) -> color_eyre::Result<Vec<(PathBuf, Result<kludge_ipc::KgIndexStats, String>)>> {
    match control(ClientMsg::KgIndex { roots, reset })? {
        ServerMsg::KgIndexed(runs) => Ok(runs),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Make a note through the running server (its resident model embeds
/// it). Returns the note's id.
#[cfg(feature = "tab-notes")]
pub fn notes_add(note: kludge_ipc::NoteDraft) -> color_eyre::Result<String> {
    match control(ClientMsg::NotesAdd { note })? {
        ServerMsg::NoteAdded { id } => Ok(id),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Import a collection into the HTTP store through the running server.
/// Returns the summary line and the notes.
#[cfg(feature = "tab-http")]
pub fn http_import(
    path: &std::path::Path,
    link: bool,
) -> color_eyre::Result<(String, Vec<String>)> {
    match control(ClientMsg::HttpImport {
        path: path.to_path_buf(),
        link,
    })? {
        ServerMsg::HttpImportOk { summary, lines } => Ok((summary, lines)),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Import one curl command into the HTTP store through the running
/// server (saved before it replies). `Err` carries the server's reason.
#[cfg(feature = "tab-http")]
pub fn http_curl_import(
    req: kludge_ipc::CurlImport,
) -> color_eyre::Result<kludge_ipc::CurlImported> {
    match control(ClientMsg::HttpCurlImport(req))? {
        ServerMsg::HttpCurlImported(done) => Ok(done),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Delete one HTTP entry through the running server (8.1): `(collection,
/// entry)` as stored. `Err` carries the server's reason.
#[cfg(feature = "tab-http")]
pub fn http_entry_delete(collection: &str, name: &str) -> color_eyre::Result<(String, String)> {
    match control(ClientMsg::HttpEntryDelete {
        collection: collection.to_string(),
        name: name.to_string(),
    })? {
        ServerMsg::HttpEntryDeleted { collection, entry } => Ok((collection, entry)),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Move the flows saved as requests into Flows through the running server
/// (8.9, `kludge http flows adopt`): the server takes the backup and does
/// the moves. `Err` carries the server's reason.
#[cfg(feature = "tab-http")]
pub fn http_flows_adopt() -> color_eyre::Result<kludge_tab_http::flows::AdoptReport> {
    use kludge_tab_http::flows::{AdoptReport, Adopted};
    let row = |a: kludge_ipc::AdoptedFlow| Adopted {
        request: a.request,
        collection: a.collection,
        flow: a.flow,
        flowid: a.flowid,
        target: a.target,
        why: a.why,
    };
    match control(ClientMsg::HttpFlowsAdopt)? {
        ServerMsg::HttpFlowsAdopted(a) => Ok(AdoptReport {
            dry_run: false,
            backup: a.backup,
            moved: a.moved.into_iter().map(row).collect(),
            skipped: a.skipped.into_iter().map(row).collect(),
        }),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Tell the session(s) with debug set `set` open that its app `app` ended
/// (8.15, `kludge debug --set <s> --ended <app>`): the session ids told.
/// Connects only, never starts a server. `Err` carries the server's
/// reason (no session has the set open, no such app).
pub fn debug_set_ended(
    set: &str,
    app: &str,
    reason: Option<String>,
) -> color_eyre::Result<Vec<u32>> {
    match control(ClientMsg::DebugSetEnded {
        set: set.to_string(),
        app: app.to_string(),
        reason,
    })? {
        ServerMsg::DebugSetEnded { sessions } => Ok(sessions),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Hand the session(s) holding debug set `set` its apps' new specs (8.15,
/// `kludge debug --set <s> --relaunch`; `open` the `DebugSetOpen` JSON):
/// the session ids told. Connects only, never starts a server.
pub fn debug_set_relaunch(set: &str, open: String) -> color_eyre::Result<Vec<u32>> {
    match control(ClientMsg::DebugSetRelaunch {
        set: set.to_string(),
        open,
    })? {
        ServerMsg::DebugSetRelaunched { sessions } => Ok(sessions),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// End every session holding debug set `set` (8.15, `kludge debug --set
/// <s> --close`), its debuggers disconnected first: the ids ended.
/// Connects only, never starts a server.
pub fn debug_set_close(set: &str) -> color_eyre::Result<Vec<u32>> {
    match control(ClientMsg::DebugSetClose {
        set: set.to_string(),
    })? {
        ServerMsg::DebugSetClosed { sessions } => Ok(sessions),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Stop the `issei launch` of a project (or, `profile`, a profile) this
/// server started (8.19.1, `kludge debug --project <slug> [--env e]
/// --stop`): the number stopped, each one's apps down and `.env` files
/// restored. Connects only, never starts a server.
pub fn debug_project_stop(profile: bool, name: &str, env: Option<&str>) -> color_eyre::Result<u32> {
    match control(ClientMsg::DebugProjectStop {
        profile,
        name: name.to_string(),
        env: env.map(str::to_string),
    })? {
        ServerMsg::DebugProjectStopped { launches } => Ok(launches),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// The sessions holding debug set `set` (8.15, `kludge debug --set <s>
/// --join`): `(detached, attached)`. Connects only, never starts a
/// server.
pub fn debug_set_holders(set: &str) -> color_eyre::Result<(Vec<u32>, Vec<u32>)> {
    match control(ClientMsg::DebugSetJoin {
        set: set.to_string(),
    })? {
        ServerMsg::DebugSetHolders { detached, attached } => Ok((detached, attached)),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Save provider `name`'s entry through the running server (8.4):
/// `(replaced, bytes)`. `Err` carries the server's reason.
#[cfg(feature = "tab-http")]
pub fn http_provider_save(name: &str, body: &str) -> color_eyre::Result<(bool, u64)> {
    match control(ClientMsg::HttpProviderSave {
        name: name.to_string(),
        body: body.to_string(),
    })? {
        ServerMsg::HttpProviderSaved { replaced, bytes, .. } => Ok((replaced, bytes)),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Store a definition `kludge http import <url>` fetched through the
/// running server (saved before it replies). `Err` carries the server's
/// reason.
#[cfg(feature = "tab-http")]
pub fn http_url_import(req: kludge_ipc::UrlImport) -> color_eyre::Result<kludge_ipc::UrlImported> {
    match control(ClientMsg::HttpUrlImport(req))? {
        ServerMsg::HttpUrlImported(done) => Ok(done),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// Ask a running server for its status.
fn fetch_status() -> color_eyre::Result<ServerStatus> {
    match control(ClientMsg::Status)? {
        ServerMsg::Status(st) => Ok(st),
        other => Err(color_eyre::eyre::eyre!("unexpected reply: {other:?}")),
    }
}

/// A running server's status as JSON (`ServerStatus::json`): what
/// `kludge embeddings check` reads its re-embed from.
pub(crate) fn fetch_status_json() -> color_eyre::Result<serde_json::Value> {
    let st = fetch_status()?;
    Ok(serde_json::from_str(&st.json)?)
}

/// Ask the server for its session list without attaching.
pub fn list_sessions() -> color_eyre::Result<Vec<SessionInfo>> {
    if !crate::server::server_running() {
        return Ok(Vec::new());
    }
    let mut stream = connect()?;
    // A list-only connection never renders, so it sends no caps.
    hello(&mut stream, Attach::ListOnly).map(|(sessions, _)| sessions)
}

fn print_sessions(sessions: &[SessionInfo]) {
    for line in session_lines(sessions) {
        outln!("{line}");
    }
}

/// The `kludge --list` table, one string per line.
fn session_lines(sessions: &[SessionInfo]) -> Vec<String> {
    if sessions.is_empty() {
        return vec!["no kludge sessions running".into()];
    }
    let mut out = vec![format!(
        "{:<5} {:<10} {:<8} {:<8} {:<12} {}",
        "ID", "STATE", "BUFFERS", "AGE", "TAB", "DIRECTORY"
    )];
    for s in sessions {
        out.push(format!(
            "{:<5} {:<10} {:<8} {:<8} {:<12} {}",
            s.id,
            if s.attached { "attached" } else { "detached" },
            s.buffers,
            format_age(s.age_secs),
            s.active_tab,
            s.cwd.display()
        ));
    }
    out
}

/// `42s` / `7m` / `3h12m` / `2d4h` — short enough for a table column.
fn format_age(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
        _ => format!("{}d{}h", secs / 86_400, (secs % 86_400) / 3600),
    }
}

/// The full attach path: connect -> Hello -> Welcome (settings) -> raw
/// mode + the alternate screen -> the terminal's answers (picker, glyph
/// widths) -> Caps (the size read then) -> Attached, then the paint loop.
/// `first` is sent right after `Attached` (`ClientMsg::OpenTab` /
/// `ClientMsg::OpenFiles`), before any key. Returns the session's exit
/// code.
///
/// 8.20.0: the size `Caps` carries is read last, right before it is sent,
/// and the input thread reports every size the tty has after that
/// ([`input_loop`]). Through 8.19.1 the size was read first, before the
/// server's start, the handshake and the probes (2 s and more with a
/// terminal that answers nothing - a Ply pane before its window shows),
/// and a resize in that time was lost: nothing listened for SIGWINCH
/// before the input thread's first poll, so the session drew at the
/// pane's first size (80x24) in a corner of the window for good.
fn attach(how: Attach, first: Option<ClientMsg>) -> color_eyre::Result<i32> {
    ensure_server_running()?;
    let mut stream = connect()?;
    let (_, settings) = hello(&mut stream, how)?;

    // Raw mode and the alternate screen before any probe (8.20.0): the
    // image probe's reader can outlive its timeout and put back the
    // termios it found when it started - raw now, never cooked with echo
    // (`probe_terminal`). Keys typed before this point are drained by the
    // probes, never echoed over a frame. The setting that decides whether
    // to probe the images at all came with Welcome.
    let _ = ratatui::init();
    let mut terminal = match client_terminal() {
        Ok(t) => t,
        Err(e) => {
            ratatui::restore();
            return Err(e.into());
        }
    };
    let (picker, glyph_widths) = crate::probe_terminal(&settings.image_protocol);
    let (cols, rows) = terminal_size();
    let caps = TermCaps {
        cols,
        rows,
        image_protocol: protocol_name(picker.protocol_type()),
        font_size: picker.font_size(),
        bracketed_paste: true,
        glyph_widths,
    };
    if let Err(e) = send_caps(&mut stream, caps) {
        ratatui::restore();
        return Err(e);
    }
    if let Some(msg) = first
        && let Err(e) = kludge_ipc::write_msg(&mut stream, &msg)
    {
        ratatui::restore();
        return Err(e.into());
    }

    let writer: SharedWriter = match stream.try_clone() {
        Ok(w) => Arc::new(Mutex::new(w)),
        Err(e) => {
            ratatui::restore();
            return Err(e.into());
        }
    };
    let gate = Arc::new(InputGate::default());
    let (input_writer, input_gate) = (writer.clone(), gate.clone());
    if let Err(e) = std::thread::Builder::new()
        .name("kludge-client-input".into())
        .spawn(move || input_loop(input_writer, input_gate, (cols, rows)))
    {
        ratatui::restore();
        return Err(e.into());
    }

    let mut reader = io::BufReader::with_capacity(256 * 1024, stream);
    let result = paint_loop(&mut terminal, &mut reader, &writer, &gate);
    // The tty goes back to the shell: nothing may read it after this.
    gate.stop();
    ratatui::restore();
    result.map_err(Into::into)
}

/// The client's terminal: crossterm over a buffered stdout, so a frame
/// leaves in one write instead of std's 1 KiB line-buffer chunks (a
/// terminal that paints between two chunks shows half a frame).
pub(crate) type ClientTerminal = Terminal<CrosstermBackend<BufWriter<Stdout>>>;

/// The buffered terminal over the screen `ratatui::init` set up (raw
/// mode, the alternate screen, the panic hook).
fn client_terminal() -> io::Result<ClientTerminal> {
    Terminal::new(CrosstermBackend::new(BufWriter::with_capacity(
        256 * 1024,
        stdout(),
    )))
}

/// The socket's write half, shared: the input thread sends the keys, the
/// paint loop an op's result or a switch reply - one whole message at a
/// time under the lock.
type SharedWriter = Arc<Mutex<UnixStream>>;

/// Write one message and flush, under the writer's lock.
fn send(writer: &SharedWriter, msg: &ClientMsg) -> io::Result<()> {
    let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
    kludge_ipc::write_msg(&mut *w, msg)?;
    w.flush()
}

/// How long the input thread waits on the tty before it looks at its
/// gate: the latency of handing the tty to a `ClientOp`, never a key's.
const INPUT_POLL: Duration = Duration::from_millis(50);

/// Lets the paint loop take the tty back from the input thread: a
/// [`ClientOp`] runs a child on it, and the loop's end restores it.
#[derive(Default)]
struct InputGate {
    state: Mutex<GateState>,
    cv: Condvar,
}

#[derive(Default)]
struct GateState {
    /// The paint loop wants the tty.
    paused: bool,
    /// The input thread is between reads and will not read until resumed
    /// (or it has exited).
    parked: bool,
    stop: bool,
    /// Why the input thread ended early (the tty failed), for the paint
    /// loop to return.
    failed: Option<io::Error>,
}

impl InputGate {
    fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stop the input thread reading; returns once it is parked.
    fn pause(&self) {
        let mut s = self.lock();
        s.paused = true;
        self.cv.notify_all();
        while !s.parked {
            s = self.cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Let it read again.
    fn resume(&self) {
        let mut s = self.lock();
        s.paused = false;
        self.cv.notify_all();
    }

    /// End it; returns once it reads no more.
    fn stop(&self) {
        self.lock().stop = true;
        self.pause();
    }

    /// The input thread, before each poll: parks while paused; false
    /// once stopped.
    fn checkpoint(&self) -> bool {
        let mut s = self.lock();
        while s.paused && !s.stop {
            s.parked = true;
            self.cv.notify_all();
            s = self.cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.stop {
            s.parked = true;
            self.cv.notify_all();
            return false;
        }
        s.parked = false;
        true
    }

    /// The input thread is gone: nothing will read the tty again.
    fn exited(&self) {
        let mut s = self.lock();
        s.parked = true;
        self.cv.notify_all();
    }

    /// Why the input thread ended, once.
    fn take_failure(&self) -> Option<io::Error> {
        self.lock().failed.take()
    }
}

/// The tty's size now, or `None` when it cannot be read or reads `0x0`
/// (a pty whose size was never set).
fn tty_size() -> Option<(u16, u16)> {
    crossterm::terminal::size()
        .ok()
        .filter(|&(c, r)| c > 0 && r > 0)
}

/// The size to report when the tty's is `now` and the server was last
/// told `sent`: `Some(now)` when they differ.
fn size_to_report(sent: (u16, u16), now: Option<(u16, u16)>) -> Option<(u16, u16)> {
    now.filter(|&n| n != sent)
}

/// The input thread: every tty event straight to the server, as it comes
/// (the paint loop is not woken for a key). A tty that fails ends it and
/// closes the socket, so the paint loop's read returns and reports it.
///
/// `sent` is the size the server was told (`Caps`). After every poll -
/// an event or the 50 ms timeout - the tty's size is read again and a
/// change goes up as `ClientMsg::Resize` (8.20.0): a SIGWINCH that came
/// before crossterm listened for it (the first poll installs its handler)
/// or was otherwise missed costs at most one poll, never the session's
/// whole life at the old size. One `ioctl` per poll.
fn input_loop(writer: SharedWriter, gate: Arc<InputGate>, sent: (u16, u16)) {
    input_loop_with(
        writer,
        gate,
        sent,
        |wait| match crossterm::event::poll(wait) {
            Ok(false) => Ok(None),
            Ok(true) => crossterm::event::read().map(Some),
            Err(e) => Err(e),
        },
        tty_size,
    )
}

/// [`input_loop`] over an event source (`next(wait)`: an event, `None`
/// after `wait` with none) and a size source - the tests' way in.
fn input_loop_with(
    writer: SharedWriter,
    gate: Arc<InputGate>,
    mut sent: (u16, u16),
    mut next: impl FnMut(Duration) -> io::Result<Option<crossterm::event::Event>>,
    size: impl Fn() -> Option<(u16, u16)>,
) {
    struct Exit(Arc<InputGate>);
    impl Drop for Exit {
        fn drop(&mut self) {
            self.0.exited();
        }
    }
    let _exit = Exit(gate.clone());
    let fail = |e: io::Error| {
        gate.lock().failed = Some(e);
        let w = writer.lock().unwrap_or_else(|e| e.into_inner());
        let _ = w.shutdown(std::net::Shutdown::Both);
    };
    while gate.checkpoint() {
        let msg = match next(INPUT_POLL) {
            Ok(None) => None,
            Ok(Some(crossterm::event::Event::Resize(cols, rows))) => {
                let (cols, rows) = if cols > 0 && rows > 0 {
                    (cols, rows)
                } else {
                    terminal_size()
                };
                sent = (cols, rows);
                Some(ClientMsg::Resize { cols, rows })
            }
            Ok(Some(ev)) => Some(ClientMsg::Input(ev)),
            Err(e) => return fail(e),
        };
        // A write that fails means the server went; the paint loop's
        // read says so.
        if let Some(msg) = msg
            && send(&writer, &msg).is_err()
        {
            return;
        }
        if let Some((cols, rows)) = size_to_report(sent, size()) {
            sent = (cols, rows);
            if send(&writer, &ClientMsg::Resize { cols, rows }).is_err() {
                return;
            }
        }
    }
}

/// True when another message is already waiting: buffered, or on the
/// socket (a `poll` with no wait).
fn more_waiting(reader: &io::BufReader<UnixStream>) -> bool {
    use std::os::fd::AsRawFd;
    if !reader.buffer().is_empty() {
        return true;
    }
    let mut fd = libc::pollfd {
        fd: reader.get_ref().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd for a socket this process owns; no wait.
    unsafe { libc::poll(&mut fd, 1, 0) > 0 }
}

/// Paint frames and run the ops the server asks for. It sleeps in the
/// socket read, so a frame is painted the moment it lands - until 8.1 it
/// polled the tty for 16 ms between drains, and every frame answering a
/// key waited it out; keys go up from the input thread directly.
fn paint_loop(
    terminal: &mut ClientTerminal,
    reader: &mut io::BufReader<UnixStream>,
    writer: &SharedWriter,
    gate: &InputGate,
) -> io::Result<i32> {
    let _ = execute!(stdout(), crossterm::event::EnableBracketedPaste);
    let gone = || {
        let _ = execute!(stdout(), crossterm::event::DisableBracketedPaste);
    };
    // The client keeps its own copy of the screen so it can repaint
    // after a `Redraw`, and so a resize doesn't leave stale cells.
    let (cols, rows) = terminal_size();
    let mut screen = Buffer::empty(Rect::new(0, 0, cols, rows));
    let mut cursor: Option<(u16, u16)> = None;

    loop {
        // Take everything already here, then paint once: a burst of
        // frames (or a frame and its skip map) costs one paint.
        let mut dirty = false;
        loop {
            let msg = match kludge_ipc::read_msg::<_, ServerMsg>(reader) {
                Ok(msg) => msg,
                // The server went away - or the tty failed and the input
                // thread closed the socket to say so.
                Err(_) => {
                    gone();
                    return match gate.take_failure() {
                        Some(e) => Err(e),
                        None => Ok(0),
                    };
                }
            };
            match msg {
                ServerMsg::Frame {
                    cells,
                    cursor: cur,
                    cursor_visible,
                    skip,
                } => {
                    // A fresh draw clears last frame's skip marks: the
                    // image may have moved or gone. A cells-less
                    // follow-up (skip map only) leaves them alone.
                    if !cells.is_empty() {
                        for y in 0..screen.area.height {
                            for x in 0..screen.area.width {
                                screen[(x, y)].skip = false;
                            }
                        }
                    }
                    for (x, y, c) in cells {
                        if screen.area.contains(Position::new(x, y)) {
                            screen[(x, y)] = c.to_cell();
                        }
                    }
                    for (x, y) in skip {
                        if screen.area.contains(Position::new(x, y)) {
                            screen[(x, y)].skip = true;
                        }
                    }
                    if let Some(c) = cur {
                        cursor = cursor_visible.then_some(c);
                    }
                    dirty = true;
                }
                // A full repaint follows: after an attach, a resize (the
                // input thread sent the size; the screen takes it here)
                // or an op.
                ServerMsg::Redraw => {
                    let (cols, rows) = terminal_size();
                    if (cols, rows) != (screen.area.width, screen.area.height) {
                        screen = Buffer::empty(Rect::new(0, 0, cols, rows));
                        let _ = terminal.resize(Rect::new(0, 0, cols, rows));
                    } else {
                        screen.reset();
                    }
                    let _ = terminal.clear();
                    dirty = true;
                }
                ServerMsg::RunOnClient { id, op } => {
                    // The child gets the tty: the input thread stops
                    // reading it first, and starts again after.
                    gate.pause();
                    let outcome = run_op(terminal, op);
                    gate.resume();
                    send(
                        writer,
                        &ClientMsg::OpResult {
                            id,
                            success: outcome.success,
                            stdout: outcome.stdout,
                        },
                    )?;
                    // The child scribbled over the screen; ask for
                    // everything back.
                    screen.reset();
                    let _ = terminal.clear();
                }
                ServerMsg::Quit { code } => {
                    gone();
                    return Ok(code);
                }
                // The session switcher picked another session: answer on
                // this connection; the server's reader moves it.
                msg @ ServerMsg::SwitchTo { .. } => {
                    if let Some(reply) = switch_reply(&msg) {
                        send(writer, &reply)?;
                    }
                }
                ServerMsg::Welcome { .. }
                | ServerMsg::Attached { .. }
                | ServerMsg::Refused { .. }
                | ServerMsg::Ended { .. }
                | ServerMsg::Status(_)
                | ServerMsg::ConfigPutOk { .. }
                | ServerMsg::EnvPutOk { .. }
                | ServerMsg::EnvEditOk(_)
                | ServerMsg::BundleImportOk { .. }
                | ServerMsg::DbOpOk { .. }
                | ServerMsg::KgIndexed(_)
                | ServerMsg::HttpImportOk { .. }
                | ServerMsg::HttpCurlImported(_)
                | ServerMsg::HttpUrlImported(_)
                | ServerMsg::HttpEntryDeleted { .. }
                | ServerMsg::HttpProviderSaved { .. }
                | ServerMsg::HttpFlowsAdopted(_)
                | ServerMsg::DebugSetEnded { .. }
                | ServerMsg::DebugSetRelaunched { .. }
                | ServerMsg::DebugSetClosed { .. }
                | ServerMsg::DebugSetHolders { .. }
                | ServerMsg::DebugProjectStopped { .. }
                | ServerMsg::NoteAdded { .. } => {}
            }
            if !more_waiting(reader) {
                break;
            }
        }
        if dirty {
            blit(terminal, &screen, cursor)?;
        }
    }
}

/// What the client answers a [`ServerMsg::SwitchTo`] with.
pub(crate) fn switch_reply(msg: &ServerMsg) -> Option<ClientMsg> {
    match msg {
        ServerMsg::SwitchTo { id } => Some(ClientMsg::Switch(*id)),
        _ => None,
    }
}

/// Copy our mirror of the server's screen onto the real terminal.
///
/// Inside a synchronized update (DEC mode 2026): a terminal that knows it
/// keeps the old screen until the whole frame is in, so a scroll never
/// shows half old rows and half new; one that doesn't ignores it.
fn blit(
    terminal: &mut ClientTerminal,
    screen: &Buffer,
    cursor: Option<(u16, u16)>,
) -> io::Result<()> {
    crossterm::queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
    terminal.draw(|frame| {
        let area = frame.area();
        let buf = frame.buffer_mut();
        for y in 0..area.height.min(screen.area.height) {
            for x in 0..area.width.min(screen.area.width) {
                buf[(x, y)] = screen[(x, y)].clone();
            }
        }
        if let Some((cx, cy)) = cursor {
            frame.set_cursor_position(Position::new(cx, cy));
        }
    })?;
    execute!(terminal.backend_mut(), EndSynchronizedUpdate)?;
    Ok(())
}

/// Run a [`ClientOp`] against this terminal and report the outcome.
fn run_op(terminal: &mut ClientTerminal, op: ClientOp) -> crate::frontend::OpOutcome {
    use crate::frontend::{OpOutcome, run_fzf, suspend_and_run, suspend_to_shell};
    match op {
        ClientOp::SuspendAndRun {
            program,
            args,
            cwd,
            env,
        } => OpOutcome {
            success: suspend_and_run(terminal, &program, &args, &cwd, &env).unwrap_or(false),
            stdout: None,
        },
        ClientOp::ShellSuspend { shell, cwd, env } => OpOutcome {
            success: suspend_to_shell(terminal, &shell, &cwd, &env).unwrap_or(false),
            stdout: None,
        },
        ClientOp::FzfSelect {
            producer,
            fzf_args,
            cwd,
        } => {
            let sel = run_fzf(terminal, &producer, &fzf_args, &cwd).unwrap_or(None);
            OpOutcome {
                success: sel.is_some(),
                stdout: sel,
            }
        }
    }
}

fn connect() -> io::Result<UnixStream> {
    UnixStream::connect(paths::socket_path()?)
}

/// Send `Hello` and read `Welcome`: the session list and the settings
/// the client needs before it touches its tty.
fn hello(
    stream: &mut UnixStream,
    attach: Attach,
) -> color_eyre::Result<(Vec<SessionInfo>, ClientSettings)> {
    kludge_ipc::write_msg(
        stream,
        &ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            binary_version: env!("CARGO_PKG_VERSION").to_string(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            shell: std::env::var("SHELL").unwrap_or_else(|_| "sh".into()),
            attach,
        },
    )?;
    stream.flush()?;
    match kludge_ipc::read_msg::<_, ServerMsg>(stream)? {
        ServerMsg::Welcome { sessions, client } => Ok((sessions, client)),
        ServerMsg::Refused { reason } => match mismatch_line(&reason, env!("CARGO_PKG_VERSION")) {
            Some(line) => Err(color_eyre::eyre::Report::new(Mismatch(line))),
            None => Err(color_eyre::eyre::eyre!(reason)),
        },
        other => Err(color_eyre::eyre::eyre!(
            "unexpected reply to Hello: {other:?}"
        )),
    }
}

/// The running server speaks another protocol (8.15, K4): a server left
/// running across an upgrade. Its `Display` is the one plain line every
/// entry point prints after `kludge: ` - never a color-eyre report.
/// Interactive entry points exit 1 on it (`main`), control calls 3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch(pub String);

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Mismatch {}

/// The mismatch in `err`'s chain, if it is one.
pub fn mismatch_of(err: &color_eyre::Report) -> Option<&Mismatch> {
    err.chain().find_map(|e| e.downcast_ref::<Mismatch>())
}

/// The plain line for a server's refusal of `Hello` when it is a protocol
/// mismatch, `None` for any other refusal. Every server since the
/// handshake's `binary_version` says `protocol mismatch: server speaks vN
/// (kludge X), ...`: `the running server is X and this is <ours>; run:
/// kludge server restart`. An older wording without the version says the
/// protocol it speaks, or only that it refused.
pub fn mismatch_line(reason: &str, ours: &str) -> Option<String> {
    let rest = reason.strip_prefix("protocol mismatch")?;
    const RESTART: &str = "run: kludge server restart";
    let speaks = rest
        .split_once("server speaks ")
        .map(|(_, s)| s)
        .unwrap_or_default();
    let version = speaks
        .split_once("(kludge ")
        .and_then(|(before, s)| {
            // Only the server's own `(kludge X)`, before the client's part.
            (!before.contains(',')).then_some(s)
        })
        .and_then(|s| s.split_once(')'))
        .map(|(v, _)| v.trim())
        .filter(|v| {
            !v.is_empty()
                && v.chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
        });
    if let Some(v) = version {
        return Some(format!(
            "the running server is {v} and this is {ours}; {RESTART}"
        ));
    }
    let proto: String = speaks
        .strip_prefix('v')
        .unwrap_or_default()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some(if proto.is_empty() {
        format!(
            "the running server does not speak this kludge's protocol (this is {ours}); {RESTART}"
        )
    } else {
        format!(
            "the running server speaks protocol v{proto} and this is {ours} (v{PROTOCOL_VERSION}); {RESTART}"
        )
    })
}

/// Send the probed `Caps` and read `Attached`.
fn send_caps(stream: &mut UnixStream, term: TermCaps) -> color_eyre::Result<SessionId> {
    kludge_ipc::write_msg(stream, &ClientMsg::Caps(term))?;
    stream.flush()?;
    match kludge_ipc::read_msg::<_, ServerMsg>(stream)? {
        ServerMsg::Attached { session_id } => Ok(session_id),
        ServerMsg::Refused { reason } => Err(color_eyre::eyre::eyre!(reason)),
        other => Err(color_eyre::eyre::eyre!(
            "unexpected reply to Caps: {other:?}"
        )),
    }
}

/// Start a detached server if none is listening, then wait for it.
///
/// This is what makes `kludge` behave like `emacsclient -a ''`: the
/// first terminal of the day pays the startup cost, every one after it
/// attaches instantly.
pub fn ensure_server_running() -> color_eyre::Result<()> {
    if crate::server::server_running() {
        return Ok(());
    }
    // Files never moved to ~/.klugutils/data/kludge: say so where the
    // terminal is, then start on the new folder (nothing is moved). Asked
    // before `socket_path` makes the new folder's `run/`.
    if let Some(line) = crate::legacy_store::unmigrated_line() {
        eprintln!("{line}");
    }
    // Surface an unusable socket path here rather than letting the
    // detached daemon fail on `bind` — its error would go to the log
    // while the caller saw nothing but a timeout.
    paths::socket_path()?;
    // A store this build cannot read: say so here, not after the
    // detached daemon refused it (its error goes to the log).
    crate::legacy_store::refuse_legacy_store()?;
    // 7.0: the store's key here, where the terminal is - a refusal is
    // its one line and exit 1 (the fatal hook), not a daemon dying in the
    // log - and a plaintext store is encrypted before the daemon opens it.
    // 7.1: the key itself goes to the daemon over a pipe (`key_handoff`):
    // the Keychain may prompt here, where the terminal is, never there.
    let key = kludge_storage::resolve_key(&kludge_storage::default_db_path())
        .map_err(|e| color_eyre::eyre::eyre!("open the store: {e}"))?;
    spawn_daemon(&key)?;
    drop(key);

    // Wait for the socket to answer. Startup opens the store and may load
    // an embedding model, so give it room — but not forever.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if crate::server::server_running() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The daemon is detached, so whatever killed it went to the log and
    // nowhere the user can see. Quote the tail rather than making them
    // go find it.
    let log = paths::server_log_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "~/.kludge/server.log".into());
    Err(match last_server_error() {
        Some(reason) => color_eyre::eyre::eyre!(
            "the kludge server failed to start:\n  {reason}\n\nFull log: {log}"
        ),
        None => color_eyre::eyre::eyre!(
            "timed out waiting for the kludge server to start - see {log}"
        ),
    })
}

/// Pull the most recent error out of the server log.
///
/// The log accumulates across runs, so this walks backwards for the
/// last `Error:`-prefixed block and returns the message under it —
/// which is the line `color_eyre` writes for whatever aborted startup.
fn last_server_error() -> Option<String> {
    let path = paths::server_log_path().ok()?;
    last_error_in(&std::fs::read_to_string(path).ok()?)
}

/// [`last_server_error`] over the log's text.
fn last_error_in(text: &str) -> Option<String> {
    // 7.1: the daemon's lines are stamped (`<stamp> ERROR Error: ...`).
    let lines: Vec<&str> = text.lines().map(kludge_log::strip_stamp).collect();
    let idx = lines.iter().rposition(|l| l.trim_start().starts_with("Error:"))?;
    // color_eyre renders `Error:` then an indented, ANSI-coloured
    // `   0: <message>` on the next non-empty line.
    lines[idx + 1..]
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| strip_ansi(l.trim()).trim_start_matches("0: ").to_string())
}

/// Drop ANSI colour codes so a logged error reads cleanly when we
/// re-print it.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Skip to the end of the escape sequence.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Fork off `kludge server --daemonize`, fully detached from this tty.
/// `key` crosses on a pipe (`--key-fd`, `key_handoff`), never argv or env.
fn spawn_daemon(key: &kludge_storage::DbKey) -> color_eyre::Result<()> {
    let exe = std::env::current_exe()?;
    let log_path = paths::server_log_path()?;
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let log = o.open(&log_path)?;

    #[cfg(unix)]
    let key_fd = crate::key_handoff::hand_over(key)?;
    #[cfg(unix)]
    let mut cmd = crate::key_handoff::daemon_command(&exe, &key_fd);
    #[cfg(not(unix))]
    let mut cmd = {
        let _ = key;
        let mut c = std::process::Command::new(exe);
        c.arg("server").arg("--daemonize");
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);

    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        // New session: the daemon must not die when this terminal
        // closes, and must not be in our foreground process group
        // (where it would take SIGINT along with us).
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    cmd.spawn()?;
    Ok(())
}

/// Ask a running server to shut down, and wait until it has.
///
/// Waiting matters: the server gives its sessions up to five seconds to
/// checkpoint on the way out, so it is still answering the socket for a
/// while after the signal. A `restart` that didn't wait would find the
/// dying server still listening and never start a new one.
pub fn stop_server() -> color_eyre::Result<()> {
    // Nothing listening means nothing to stop — whatever server.json
    // says. A daemon that died uncleanly leaves the file behind, and
    // its pid may since have been handed to an unrelated process.
    // `install.sh` runs this automatically, so guessing wrong here
    // would mean the installer SIGTERMs your build or your editor.
    if !crate::server::server_running() {
        if let Ok(meta) = paths::server_meta_path() {
            if meta.exists() {
                let _ = std::fs::remove_file(&meta);
                outln!("no kludge server running (cleared stale {})", meta.display());
                return Ok(());
            }
        }
        outln!("no kludge server running");
        return Ok(());
    }
    let Some(meta) = crate::server::server_meta() else {
        outln!("kludge server is running but has no metadata file; leaving it alone");
        return Ok(());
    };
    // Belt and braces: the pid must actually be a kludge process.
    if !pid_is_kludge(meta.pid) {
        return Err(color_eyre::eyre::eyre!(
            "server.json names pid {} but that isn't a kludge process - not sending SIGTERM. \
             Remove {} if the daemon is gone.",
            meta.pid,
            paths::server_meta_path()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ));
    }
    #[cfg(unix)]
    unsafe {
        // SIGTERM lets the server checkpoint sessions and tear its
        // socket down on the way out.
        libc::kill(meta.pid as libc::pid_t, libc::SIGTERM);
    }
    outln!("stopping kludge server (pid {})...", meta.pid);
    if wait_for_server_stopped(Duration::from_secs(10)) {
        outln!("kludge server stopped");
        Ok(())
    } else {
        Err(color_eyre::eyre::eyre!(
            "kludge server (pid {}) did not stop within 10s",
            meta.pid
        ))
    }
}

/// Does `pid` belong to a kludge binary? Checks the process's command
/// name so a recycled pid can never be mistaken for our daemon.
fn pid_is_kludge(pid: u32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output();
    match out {
        Ok(o) if o.status.success() => comm_is_kludge(&String::from_utf8_lossy(&o.stdout)),
        _ => false,
    }
}

/// Is `comm` (what `ps -o comm=` prints: the binary's name, or its path
/// on macOS) a kludge binary? `kludge`, `kludge-dev`, ... and `kl` - the
/// second name `scripts/install.sh` links, under which `kl` auto-starts
/// the daemon as `kl server --daemonize`. Through v5.8.1 only `kludge*`
/// counted, so `kludge server stop` / `restart` (and the install
/// script's stop) refused a server a `kl` had started.
fn comm_is_kludge(comm: &str) -> bool {
    comm.trim()
        .rsplit('/')
        .next()
        .is_some_and(|n| n == "kl" || n.starts_with("kludge"))
}

/// Poll until nothing is listening, or `timeout` elapses.
fn wait_for_server_stopped(timeout: Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if !crate::server::server_running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !crate::server::server_running()
}

/// `kludge server status [--json]` (the `cli_out` contract): an unknown
/// flag or a word is a usage error (exit 2); `--json` prints
/// [`status_json`]'s object, or `{"server": null}` and exit 1 when no
/// server runs; plain, the text.
pub fn server_status_cmd(args: &[String]) -> color_eyre::Result<()> {
    let fetch = || -> color_eyre::Result<serde_json::Value> {
        Ok(status_json(
            &fetch_status()?,
            crate::server::server_meta().as_ref(),
        ))
    };
    match status_cmd(args, crate::server::server_running(), fetch)? {
        None => server_status(),
        Some(out) => crate::cli_out::exit(out.emit()),
    }
}

/// [`server_status_cmd`] up to what it prints: `None` for the text
/// (no `--json`), else the [`crate::cli_out::Out`] - a usage error, `{"server":
/// null}` (exit 1) with `running` false, or what `fetch` answers.
pub(crate) fn status_cmd(
    args: &[String],
    running: bool,
    fetch: impl FnOnce() -> color_eyre::Result<serde_json::Value>,
) -> color_eyre::Result<Option<crate::cli_out::Out>> {
    use crate::cli_out::{Args, Out, Usage};
    const USAGE: &str = "kludge server status [--json]";
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    if let Err(Usage(why)) = a.positionals(0, 0) {
        return Ok(Some(Out::usage_error(
            USAGE,
            format!("server status: {why}"),
        )));
    }
    if !json {
        return Ok(None);
    }
    if !running {
        let mut out = Out::data(true, serde_json::json!({"server": null}), String::new());
        out.failed = true;
        return Ok(Some(out));
    }
    Ok(Some(Out::data(true, fetch()?, String::new())))
}

/// `kludge server status --json`: the server's own object
/// (`ServerStatus::json`) with `server: {pid, version, protocol}` first
/// (from `server.json`; `null` fields when it can't be read).
pub(crate) fn status_json(
    st: &ServerStatus,
    meta: Option<&crate::server::ServerMeta>,
) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    out.insert(
        "server".into(),
        serde_json::json!({
            "pid": meta.map(|m| m.pid),
            "version": meta.map(|m| m.version.clone()),
            "protocol": meta.map(|m| m.protocol),
        }),
    );
    if let Ok(serde_json::Value::Object(rest)) = serde_json::from_str(&st.json) {
        out.extend(rest);
    }
    serde_json::Value::Object(out)
}

/// Print whether a server is up, and what it's running.
pub fn server_status() -> color_eyre::Result<()> {
    if !crate::server::server_running() {
        outln!("kludge server: not running");
        return Ok(());
    }
    match crate::server::server_meta() {
        Some(m) => outln!(
            "kludge server: running (pid {}, kludge {}, protocol v{})",
            m.pid, m.version, m.protocol
        ),
        None => outln!("kludge server: running"),
    }
    let st = fetch_status()?;
    for line in status_lines(&st) {
        outln!("{line}");
    }
    print_sessions(&st.sessions);
    for line in built_tab_lines(&st.sessions) {
        outln!("{line}");
    }
    Ok(())
}

/// One line per session naming the tabs it has built (tabs are built on
/// first visit), under the `kludge server status` table.
fn built_tab_lines(sessions: &[SessionInfo]) -> Vec<String> {
    sessions
        .iter()
        .map(|s| {
            let tabs = if s.built_tabs.is_empty() {
                "none".to_string()
            } else {
                s.built_tabs.join(" ")
            };
            format!("  session {} tabs built: {tabs}", s.id)
        })
        .collect()
}

/// The summary lines `kludge server status` prints above the table.
pub(crate) fn status_lines(st: &ServerStatus) -> Vec<String> {
    let attached = st.sessions.iter().filter(|s| s.attached).count();
    let detached = st.sessions.len() - attached;
    let threads = if st.threads == 0 {
        "unknown".to_string()
    } else {
        st.threads.to_string()
    };
    // `state`'s first line is the state word, the rest one line per
    // vector table (the wire type unchanged).
    let mut state_lines = st.model.state.lines();
    let state = state_lines.next().unwrap_or("");
    let model = match st.model.last_used_secs {
        Some(age) => format!(
            "{}, {state}, last used {} ago",
            st.model.backend,
            format_age(age)
        ),
        None => format!("{}, {state}", st.model.backend),
    };
    let mut out = vec![
        format!("  sessions: {attached} attached, {detached} detached"),
        format!("  embeddings: {model}"),
    ];
    out.extend(state_lines.map(|l| format!("    {l}")));
    out.push(format!("  threads: {threads}"));
    if !st.store.is_empty() {
        out.push(format!("  store: {}", st.store));
    }
    // The index line, then the in-process LLM's (one per `\n`).
    for line in st.index.lines().filter(|l| !l.trim().is_empty()) {
        out.push(format!("  {line}"));
    }
    out
}
fn protocol_name(p: ProtocolType) -> String {
    match p {
        ProtocolType::Kitty => "kitty",
        ProtocolType::Sixel => "sixel",
        ProtocolType::Iterm2 => "iterm2",
        ProtocolType::Halfblocks => "halfblocks",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use kludge_ipc::ModelStatus;

    use super::*;

    /// The input thread hands the tty over: after `pause` returns it
    /// reads nothing until `resume`; after `stop` it is gone. (The
    /// thread here counts passes where the real one polls the tty.)
    #[test]
    fn the_input_gate_parks_resumes_and_stops_the_reader() {
        let gate = Arc::new(InputGate::default());
        let passes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (g, p) = (gate.clone(), passes.clone());
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let reader = std::thread::spawn(move || {
            while g.checkpoint() {
                p.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = tx.send(());
                std::thread::yield_now();
            }
            g.exited();
        });
        let load = || passes.load(std::sync::atomic::Ordering::SeqCst);
        rx.recv().unwrap();
        gate.pause();
        let parked = load();
        // Parked: whatever the reader had queued is all there is.
        while rx.try_recv().is_ok() {}
        for _ in 0..1000 {
            std::thread::yield_now();
        }
        assert_eq!(load(), parked, "a paused reader reads nothing");
        gate.resume();
        rx.recv().unwrap();
        assert!(load() > parked, "resumed");
        gate.stop();
        reader.join().unwrap();
        // A stop of a reader already gone returns too.
        gate.stop();
    }

    /// 8.20.0, the quarter-size paint: the tty grew between the size
    /// `Caps` carried and the input thread's start (the Ply window opening
    /// on a pane spawned at 80x24), and the SIGWINCH was lost. The input
    /// thread reports the size it finds, once; a resize event is reported
    /// once (not again by the size check); a `0x0` read reports nothing;
    /// a later change goes up too; keys still pass.
    #[test]
    fn the_input_thread_reports_a_size_the_server_was_never_told() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let (a, b) = UnixStream::pair().unwrap();
        let writer: SharedWriter = Arc::new(Mutex::new(a));
        let gate = Arc::new(InputGate::default());
        let size = Arc::new(Mutex::new(Some((200u16, 60u16))));
        let (events_tx, events_rx) = std::sync::mpsc::channel::<Event>();
        let (g, s) = (gate.clone(), size.clone());
        let thread = std::thread::spawn(move || {
            input_loop_with(
                writer,
                g,
                (80, 24),
                |wait| Ok(events_rx.recv_timeout(wait).ok()),
                move || *s.lock().unwrap(),
            )
        });
        let mut r = io::BufReader::new(b);
        let mut next = || kludge_ipc::read_msg::<_, ClientMsg>(&mut r).unwrap();
        assert!(
            matches!(
                next(),
                ClientMsg::Resize {
                    cols: 200,
                    rows: 60
                }
            ),
            "the size the server never heard of"
        );
        // A SIGWINCH crossterm did see: one Resize, the size check agrees.
        *size.lock().unwrap() = Some((120, 40));
        events_tx.send(Event::Resize(120, 40)).unwrap();
        assert!(matches!(
            next(),
            ClientMsg::Resize {
                cols: 120,
                rows: 40
            }
        ));
        // An unreadable size sends nothing; a key passes.
        *size.lock().unwrap() = None;
        events_tx
            .send(Event::Key(KeyEvent::new(
                KeyCode::Char('j'),
                KeyModifiers::NONE,
            )))
            .unwrap();
        assert!(
            matches!(next(), ClientMsg::Input(Event::Key(k)) if k.code == KeyCode::Char('j')),
            "no second Resize 120x40 before the key"
        );
        // A later change no event announced.
        *size.lock().unwrap() = Some((150, 45));
        assert!(matches!(
            next(),
            ClientMsg::Resize {
                cols: 150,
                rows: 45
            }
        ));
        gate.stop();
        thread.join().unwrap();
        assert_eq!(size_to_report((80, 24), Some((80, 24))), None);
        assert_eq!(size_to_report((80, 24), None), None);
        assert_eq!(size_to_report((80, 24), Some((81, 24))), Some((81, 24)));
    }

    /// The start failure is still found in a stamped log (7.1).
    #[test]
    fn the_last_error_is_read_through_the_stamps() {
        let log = "2026-11-05T14:00:00.000000Z ERROR Error: \n   0: old failure\n\
                   2026-11-05T15:00:00.000000Z  INFO kludge server 7.1.0 listening\n\
                   2026-11-05T15:01:00.000000Z ERROR Error: \n\n   0: \x1b[31mthe store stays closed\x1b[0m\n";
        assert_eq!(last_error_in(log).as_deref(), Some("the store stays closed"));
        assert_eq!(last_error_in("Error: \n   0: unstamped\n").as_deref(), Some("unstamped"));
        assert_eq!(last_error_in("2026-11-05T15:00:00Z  INFO fine\n"), None);
    }

    /// The stop guard takes a server started under either installed
    /// name, as a bare name or a path, and nothing else.
    #[test]
    fn the_stop_guard_knows_both_installed_names() {
        for ok in [
            "kludge",
            "kludge\n",
            "/Users/x/.local/bin/kludge",
            "kludge-dev",
            "kl",
            "/Users/x/.local/bin/kl\n",
        ] {
            assert!(comm_is_kludge(ok), "{ok:?}");
        }
        for no in ["", "klaus", "k", "/usr/bin/ssh", "zsh", "kludge/"] {
            assert!(!comm_is_kludge(no), "{no:?}");
        }
    }

    fn info(id: SessionId, attached: bool, buffers: u32, age_secs: u64) -> SessionInfo {
        SessionInfo {
            id,
            cwd: "/tmp/proj".into(),
            active_tab: "Editor".into(),
            attached,
            age_secs,
            buffers,
            built_tabs: vec!["editor".into()],
        }
    }

    #[test]
    fn list_shows_state_buffers_and_age() {
        let lines = session_lines(&[info(1, true, 3, 42), info(2, false, 0, 7_300)]);
        assert!(
            lines[0].contains("STATE") && lines[0].contains("BUFFERS") && lines[0].contains("AGE")
        );
        assert!(
            lines[1].contains("attached") && lines[1].contains(" 3 ") && lines[1].contains("42s")
        );
        assert!(lines[2].contains("detached") && lines[2].contains("2h01m"));
        assert_eq!(
            session_lines(&[]),
            vec!["no kludge sessions running".to_string()]
        );
    }

    /// Plan test 5 (client half): the picker is built from the
    /// Welcome's settings. `halfblocks` must not touch the tty (this
    /// test has none), and yields the halfblocks protocol.
    #[test]
    fn picker_comes_from_the_welcome_settings() {
        let settings = ClientSettings {
            image_protocol: "halfblocks".into(),
        };
        let picker = crate::build_picker(&settings.image_protocol);
        assert_eq!(protocol_name(picker.protocol_type()), "halfblocks");
        // A terminal that answers nothing (8.20.0): no probe, halfblocks
        // or the protocol the setting names.
        for (setting, want) in [
            ("auto", "halfblocks"),
            ("halfblocks", "halfblocks"),
            ("kitty", "kitty"),
            (" Sixel ", "sixel"),
        ] {
            let p = crate::picker_without_probe(setting);
            assert_eq!(protocol_name(p.protocol_type()), want, "{setting}");
        }
        assert_eq!(crate::probe_plan("halfblocks"), crate::ProbePlan::Skip);
        assert_eq!(crate::probe_plan(" HalfBlocks "), crate::ProbePlan::Skip);
        assert_eq!(crate::probe_plan("auto"), crate::ProbePlan::Probe(None));
        assert_eq!(crate::probe_plan(""), crate::ProbePlan::Probe(None));
        assert_eq!(
            crate::probe_plan("kitty"),
            crate::ProbePlan::Probe(Some(ProtocolType::Kitty))
        );
        assert_eq!(
            crate::probe_plan("iterm"),
            crate::ProbePlan::Probe(Some(ProtocolType::Iterm2))
        );
        assert_eq!(crate::probe_plan("bogus"), crate::ProbePlan::Probe(None));
    }

    #[test]
    fn ages_stay_short() {
        assert_eq!(format_age(5), "5s");
        assert_eq!(format_age(600), "10m");
        assert_eq!(format_age(3_660), "1h01m");
        assert_eq!(format_age(90_000), "1d1h");
    }

    #[test]
    fn status_names_sessions_model_and_threads() {
        let st = ServerStatus {
            sessions: vec![
                info(1, true, 1, 1),
                info(2, false, 0, 1),
                info(3, false, 0, 1),
            ],
            model: ModelStatus {
                backend: "bundled bge-small-en-v1.5 (384-dim)".into(),
                state: "resident".into(),
                last_used_secs: Some(90),
            },
            threads: 14,
            store: "/home/u/.kludge/kludge.db (65536 bytes)".into(),
            index: "index upgraded to 5.1 (5 repos, 2m 10s)".into(),
            json: String::new(),
        };
        let built = built_tab_lines(&st.sessions);
        assert_eq!(built[0], "  session 1 tabs built: editor");
        let mut lazy = info(4, true, 0, 1);
        lazy.built_tabs = vec!["editor".into(), "git".into()];
        assert!(built_tab_lines(&[lazy])[0].ends_with("editor git"));
        let lines = status_lines(&st);
        assert!(lines[0].contains("1 attached, 2 detached"));
        assert_eq!(
            lines[1],
            "  embeddings: bundled bge-small-en-v1.5 (384-dim), resident, last used 1m ago"
        );
        assert!(lines[2].contains("14"));
        assert_eq!(lines[3], "  store: /home/u/.kludge/kludge.db (65536 bytes)");
        assert_eq!(lines[4], "  index upgraded to 5.1 (5 repos, 2m 10s)");
        // The LLM's line rides on the index field, one line each.
        let two = ServerStatus {
            index: "index: up to date (2 roots)\nllm: qwen3-4b resident (metal), 2.4 GB".into(),
            ..st
        };
        let lines = status_lines(&two);
        assert_eq!(lines[4], "  index: up to date (2 roots)");
        assert_eq!(lines[5], "  llm: qwen3-4b resident (metal), 2.4 GB");
        // The vector tables ride on the state, indented under it.
        let tables = ServerStatus {
            model: ModelStatus {
                backend: "bundled bge-small-en-v1.5 (384-dim)".into(),
                state: "failed: ort init\nnotes/items  3 rows  768-dim  nomic-embed-text  \
                        MISMATCH - waiting: ort init"
                    .into(),
                last_used_secs: None,
            },
            ..two
        };
        let lines = status_lines(&tables);
        assert_eq!(
            lines[1],
            "  embeddings: bundled bge-small-en-v1.5 (384-dim), failed: ort init"
        );
        assert_eq!(
            lines[2],
            "    notes/items  3 rows  768-dim  nomic-embed-text  MISMATCH - waiting: ort init"
        );
        assert!(lines[3].starts_with("  threads: "));
    }
}
