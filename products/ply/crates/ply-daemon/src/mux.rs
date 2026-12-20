use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use ply_mux::{PaneTree, Rect, leaves, to_wire};
use ply_protocol::{LayoutSnapshot, PROTOCOL_VERSION, PaneId, RunPlace, RunSplit, SplitDir};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{Mutex, broadcast};

use crate::handoff::{Framed, HandoffPane, HandoffSession, Manifest};
use crate::pty_adopt::{AdoptedChild, AdoptedMaster};
use crate::storage::{HistoryRow, ReplaySnapshot, Storage};

const SESSION_EVENT_CAPACITY: usize = 1024;

/// Scrollback rows persisted per pane. `Term` keeps more than this in
/// memory for a live attach; this is what survives the daemon, and it is
/// the one number trading disk (and redb write time) for how far back you
/// can scroll after a restart.
const REPLAY_MAX_HISTORY_ROWS: usize = 1000;
/// A wide pane full of dense output can still encode large, so a dump past
/// this is retried with far less history rather than written as-is.
const REPLAY_MAX_BYTES: usize = 256 * 1024;
const REPLAY_TRIM_HISTORY_ROWS: usize = 200;

/// Set while `hot_swap` gathers the manifest (see `Pane::spawn_with`).
static SWAPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set once plyd has begun to stop (SIGTERM, SIGINT, or exiting for a
/// client of another release). From then on nothing is deleted from disk:
/// shells dying around a stop are the stop, not the user ending a session.
pub static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long an ended session stays on disk before it is deleted
/// (`end_session`). A logout, a reboot or the service stopping kills the
/// shells and plyd in the same sweep, in no fixed order; shells that die
/// first must not take their sessions' saved layouts with them. Twice the
/// time a stopping plyd is given to save (`SHUTDOWN_DEADLINE`, 5 s): a
/// sweep that kills the shells reaches plyd well within it, and a stop
/// that begins meanwhile cancels the delete. The cost is only that `ply
/// ls` lists the session, as saved, that much longer.
const END_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// `END_GRACE`, or `PLYD_END_GRACE_MS` for a test that can't wait it out.
fn end_grace() -> std::time::Duration {
    std::env::var("PLYD_END_GRACE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or(END_GRACE)
}

/// Whether an ended session's saved layout may go now, once its grace is
/// up: not while plyd is stopping or swapping (the shells' deaths may be
/// that), and not when a session by that name is live again (attached to
/// since, from that very layout: it is that session's now).
fn may_forget_ended(stopping: bool, swapping: bool, live_again: bool) -> bool {
    !stopping && !swapping && !live_again
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Bytes the pane's reader fed to the daemon-side terminal. `seq` is
    /// the pane's screen sequence after the feed (see `Pane::seq`).
    Output {
        pane: PaneId,
        seq: u64,
        bytes: Vec<u8>,
    },
    /// The pane's terminal is now `rows × cols`. Published from the same
    /// critical section as the resize, so a client resizes its replica at
    /// exactly the point in the output stream the daemon did.
    Resized {
        pane: PaneId,
        seq: u64,
        rows: u16,
        cols: u16,
    },
    /// The layout changed; each client pulls its own view via
    /// `Session::snapshot_for`.
    Layout,
    /// A pane arrived from elsewhere with a screen already full of
    /// output. New panes need no replay — they have nothing on them yet —
    /// but a moved one would render blank until it happened to print
    /// again, so its clients are told to re-render it.
    PaneAdopted(PaneId),
    PaneExit(PaneId, Option<i32>),
    /// Something was started in the session for the user to see
    /// (`run_in`); attached windows come forward.
    Raise,
    /// The session's last shell exited and the session is gone, from the
    /// mux and from disk (`end_session`). Its windows close.
    Ended,
    /// The pane's program finished a command, rang the bell or sent a
    /// notification. The supervisor decides what it becomes
    /// (`notices`); clients don't see this event itself.
    Notice {
        pane: PaneId,
        what: crate::notices::Happened,
    },
    /// `ply inspect` asks each window for its replica of `pane`. Sent on
    /// the pane's own event handle with its term locked, right after the
    /// daemon read that term, so every window sees it after exactly the
    /// output the daemon's answer reflects.
    InspectReplica {
        pane: PaneId,
        req: u64,
    },
}

/// A pane's screen as `Term::dump_state` renders it, with the size it was
/// rendered for and the sequence it reflects (`Pane::seq`).
pub struct ScreenDump {
    pub pane: PaneId,
    pub seq: u64,
    pub rows: u16,
    pub cols: u16,
    pub bytes: Vec<u8>,
}

/// The optional half of `Pane::spawn_with`, so the common spawns can say
/// what they mean and leave the rest alone.
#[derive(Default)]
pub struct SpawnOpts<'a> {
    /// Run this instead of the user's `$SHELL`.
    pub argv_override: Option<Vec<String>>,
    pub extra_env: &'a [(String, String)],
    /// Where the process starts; `$HOME` if it no longer exists.
    pub cwd: Option<std::path::PathBuf>,
    /// A `Term::dump_scrollback` blob to paint before the process runs.
    pub replay: Option<&'a [u8]>,
}

/// Publish on whichever session currently owns the pane. A poisoned lock
/// would mean a panic while retargeting; dropping the event is better than
/// taking the reader thread down with it.
fn send_event(events: &Arc<std::sync::Mutex<broadcast::Sender<SessionEvent>>>, ev: SessionEvent) {
    if let Ok(tx) = events.lock() {
        let _ = tx.send(ev);
    }
}

type ChildSlot = Arc<std::sync::Mutex<Option<Box<dyn portable_pty::Child + Send + Sync>>>>;

/// After the daemon's term parsed something: the client's parser answers
/// queries and renders images; ours just keeps state (and skips images as
/// they arrive: `Term::keep_images`), so drop those side channels, and
/// take what the program wants the user told. However many bells, one: it
/// is the same "come and look".
fn drain_side_channels(t: &mut ply_term::Term) -> (Vec<ply_term::Notice>, bool) {
    let _ = t.take_responses();
    let _ = t.drain_kitty_images();
    let notices = t.take_notices();
    let bell = t.take_bells() > 0;
    (notices, bell)
}

type ActivitySlot = Arc<std::sync::Mutex<crate::notices::Activity>>;

/// Stamp what a pane just did on its `Activity`: printed something (when
/// `printed`), and finished a command if the shell said so.
fn stamp_activity(
    activity: &ActivitySlot,
    now: std::time::Instant,
    printed: bool,
    notices: &[ply_term::Notice],
) {
    let done = notices
        .iter()
        .any(|n| matches!(n, ply_term::Notice::Done { .. }));
    if !printed && !done {
        return;
    }
    let mut a = activity.lock().unwrap_or_else(|p| p.into_inner());
    if printed {
        a.output(now);
    }
    if done {
        a.done(now);
    }
}

fn publish_notices(
    events: &Arc<std::sync::Mutex<broadcast::Sender<SessionEvent>>>,
    id: PaneId,
    notices: Vec<ply_term::Notice>,
    bell: bool,
) {
    let bell = bell.then_some(crate::notices::Happened::Bell);
    for what in notices.into_iter().map(Into::into).chain(bell) {
        send_event(events, SessionEvent::Notice { pane: id, what });
    }
}

/// The PTY reader: a blocking thread (portable-pty is sync) that feeds the
/// daemon-side terminal and publishes `Output`. When the PTY closes it
/// reaps the child and publishes `PaneExit` — unless the slot is already
/// empty, which means the exit was announced already (an adopted pane
/// whose process died during a hot-swap).
fn start_reader(
    id: PaneId,
    mut reader: Box<dyn std::io::Read + Send>,
    term: Arc<std::sync::Mutex<ply_term::Term>>,
    seq: Arc<AtomicU64>,
    events: Arc<std::sync::Mutex<broadcast::Sender<SessionEvent>>>,
    child_slot: ChildSlot,
    activity: ActivitySlot,
) -> Result<()> {
    std::thread::Builder::new()
        .name(format!("plyd-pty-reader-{}", id.0))
        .spawn(move || {
            // 32 KiB reads; when a read comes back full there is
            // almost certainly more queued (a `cat`, a build log), so
            // keep reading up to the coalesce cap before publishing —
            // one frame on the socket instead of dozens. A short read
            // (an echoed keystroke, a prompt) publishes immediately,
            // so interactive latency is untouched.
            const READ_BUF: usize = 32 * 1024;
            const COALESCE_CAP: usize = 256 * 1024;
            let mut buf = vec![0u8; READ_BUF];
            loop {
                match std::io::Read::read(&mut reader, &mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut chunk = buf[..n].to_vec();
                        let mut last = n;
                        while last == READ_BUF && chunk.len() < COALESCE_CAP {
                            match std::io::Read::read(&mut reader, &mut buf) {
                                Ok(0) => break,
                                Ok(m) => {
                                    chunk.extend_from_slice(&buf[..m]);
                                    last = m;
                                }
                                Err(_) => break,
                            }
                        }
                        // Feed and publish under one lock: a dump
                        // taken between the two would include the
                        // chunk yet precede its event, and a client
                        // resyncing from that dump would apply the
                        // chunk twice (see `Pane::seq`).
                        let mut t = match term.lock() {
                            Ok(t) => t,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        t.feed(&chunk);
                        let (notices, bell) = drain_side_channels(&mut t);
                        stamp_activity(&activity, std::time::Instant::now(), true, &notices);
                        let seq = seq.fetch_add(1, Ordering::AcqRel) + 1;
                        send_event(
                            &events,
                            SessionEvent::Output {
                                pane: id,
                                seq,
                                bytes: chunk,
                            },
                        );
                        publish_notices(&events, id, notices, bell);
                    }
                    Err(_) => break,
                }
            }
            // Reader closed — reap the child and announce.
            let taken = match child_slot.lock() {
                Ok(mut guard) => guard.take(),
                Err(_) => None,
            };
            if let Some(mut c) = taken {
                let status = c.wait().ok().map(|s| s.exit_code() as i32);
                send_event(&events, SessionEvent::PaneExit(id, status));
            }
        })
        .context("spawn pty reader thread")?;
    Ok(())
}

pub struct Pane {
    pub id: PaneId,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    child: ChildSlot,
    /// The daemon's own view of the pane's screen, fed from the PTY
    /// reader. On attach (or when a client falls behind) we send
    /// `term.dump_state()` — a clean re-render — instead of raw output
    /// bytes, so a client never starts mid-escape-sequence.
    pub term: Arc<std::sync::Mutex<ply_term::Term>>,
    /// Where this pane's output goes. Behind a handle the reader thread
    /// re-reads on every chunk, rather than a `Sender` cloned once at
    /// spawn, because a pane can be moved to a different session while
    /// its process keeps running — and its output has to follow it.
    events: Arc<std::sync::Mutex<broadcast::Sender<SessionEvent>>>,
    /// Screen sequence: bumped, with `term` locked, by every feed and
    /// resize, and stamped on the event that publishes it. A dump taken
    /// under the same lock records the sequence it reflects, so a client
    /// that resyncs from the dump can drop the events still queued behind
    /// it instead of applying them a second time. Feeding and publishing
    /// outside one lock was how a lagged client's screen drifted from the
    /// daemon's — and an Ink app (Claude Code, Copilot) repaints only the
    /// lines it thinks changed, so the drift never healed.
    seq: Arc<AtomicU64>,
    /// Spawned as the user's shell rather than a command (`ply run`, the
    /// AI sidecar). Only a shell can be `idle`. A pane adopted across a
    /// hot-swap is taken to be one; the manifest doesn't say.
    shell: bool,
    /// When it last printed and was typed into, for telling that a busy
    /// program has gone quiet (`notices::Activity`). Starts over at a
    /// hot-swap: the manifest doesn't carry it.
    activity: ActivitySlot,
}

impl Pane {
    pub fn spawn(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
    ) -> Result<Self> {
        Self::spawn_with(id, rows, cols, events_tx, SpawnOpts::default())
    }

    /// `Pane::spawn` in a specific directory (falls back to `$HOME` if
    /// the path no longer exists).
    pub fn spawn_in(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
        cwd: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        Self::spawn_with(
            id,
            rows,
            cols,
            events_tx,
            SpawnOpts {
                cwd,
                ..Default::default()
            },
        )
    }

    /// `Pane::spawn_in` for a pane coming back from disk: `replay` is the
    /// `Term::dump_scrollback` blob saved before the daemon stopped, and it
    /// is painted into the pane's screen before the new shell writes a
    /// byte. The shell itself is new — only the picture of the old one is
    /// restored.
    pub fn spawn_restored(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
        cwd: Option<std::path::PathBuf>,
        replay: Option<&[u8]>,
    ) -> Result<Self> {
        Self::spawn_with(
            id,
            rows,
            cols,
            events_tx,
            SpawnOpts {
                cwd,
                replay,
                ..Default::default()
            },
        )
    }

    /// `Pane::spawn` variant taking everything optional at once: an `argv`
    /// override and extra env vars (the AI sidecar launches `ply-ai`
    /// instead of `$SHELL` this way, without forking the entire spawn
    /// path), a starting directory, and a screen to restore.
    pub fn spawn_with(
        id: PaneId,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
        opts: SpawnOpts<'_>,
    ) -> Result<Self> {
        let SpawnOpts {
            argv_override,
            extra_env,
            cwd,
            replay,
        } = opts;
        // A pane spawned while a hot-swap is gathering its manifest would
        // miss it and lose its shell at the exec. Refuse it instead; the
        // swap takes milliseconds, and a refused split leaves nothing
        // behind.
        if SWAPPING.load(Ordering::Acquire) {
            anyhow::bail!("plyd is switching to a new build; try again in a moment");
        }
        // `[shell]` from ~/.ply/config.toml. Re-read per spawn so a config
        // edit applies to the next pane without bouncing the daemon.
        let cfg = ply_config::load(&ply_config::default_path());
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("openpty failed")?;

        let shell = cfg
            .shell
            .program
            .clone()
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "/bin/sh".into());
        let shell_name = std::path::Path::new(&shell)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let use_override = argv_override.is_some();
        // On Apple Silicon, wrap the spawn in `/usr/bin/arch -arm64`. Why:
        // portable-pty uses Rust's std::process::Command (fork+exec) and
        // doesn't call `posix_spawnattr_setbinpref_np`, so when it execs
        // a universal binary that has `arm64e + x86_64` slices but no
        // plain `arm64` slice (notably `/bin/zsh` and `/bin/bash`),
        // dyld picks x86_64 → Rosetta — which then breaks `brew install`
        // (homebrew refuses x86_64 callers from its arm64 prefix) and
        // any other tool that sniffs the running arch. Prepending
        // `arch -arm64` forces an arm64-class child explicitly. The
        // override path (used by ply-ai etc.) doesn't need this — those
        // are ply binaries already known to be arm64.
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let arch_prefix: &[&str] = &["/usr/bin/arch", "-arm64"];
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let arch_prefix: &[&str] = &[];

        let mut cmd = match argv_override {
            Some(argv) if !argv.is_empty() => {
                let mut c = CommandBuilder::new(&argv[0]);
                for a in &argv[1..] {
                    c.arg(a);
                }
                c
            }
            _ if !arch_prefix.is_empty() => {
                let mut c = CommandBuilder::new(arch_prefix[0]);
                for a in &arch_prefix[1..] {
                    c.arg(a);
                }
                c.arg(&shell);
                c
            }
            _ => CommandBuilder::new(&shell),
        };
        // Login shell: on by default on macOS so `/etc/zprofile` runs
        // `path_helper` and PATH matches Terminal.app / Ghostty. `[shell]
        // login = false` opts out; `PLY_LOGIN_SHELL=1` forces it on.
        if !use_override && (cfg.shell.login || std::env::var("PLY_LOGIN_SHELL").is_ok()) {
            cmd.arg("-l");
        }
        // Diagnostic escape hatch: skip every rc file. Useful for isolating
        // rendering bugs in heavy prompts (powerlevel10k etc.) from the
        // terminal emulator itself.
        if !use_override && std::env::var("PLY_NO_RC").is_ok() {
            match shell_name {
                "zsh" => {
                    cmd.arg("--no-rcs");
                    cmd.arg("--no-globalrcs");
                }
                "bash" => {
                    cmd.arg("--noprofile");
                    cmd.arg("--norc");
                }
                "fish" => {
                    cmd.arg("--no-config");
                }
                _ => {}
            }
        }
        // Start where the user expects: the directory the split came from
        // or the saved one on restore, never wherever plyd was launched.
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let start_dir = cwd
            .filter(|p| p.is_dir())
            .or(home)
            .unwrap_or_else(|| std::path::PathBuf::from("/"));
        cmd.cwd(start_dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Let user shells / prompt frameworks detect that they're running
        // inside ply — useful for conditionally hiding prompt segments.
        cmd.env("PLY", "1");
        // Most image-preview / TUI tools env-sniff `TERM_PROGRAM` to decide
        // whether to use the Kitty graphics protocol. Plyterm's implementation
        // is feature-complete (transmit + a=p / a=d / a=q / cell coverage /
        // X+Y offsets / LRU), so we advertise as a known supporter. Ghostty
        // is the closest match behaviour-wise — its graphics support is
        // Kitty-spec, it's not as widely fingerprinted as Kitty itself
        // (which some tools probe for kitten-specific features we don't
        // have), and we already share its dracula-ish defaults. Tools that
        // truly need to know it's ply check `PLY=1` which we still set.
        // `KITTY_WINDOW_ID` is the other common env-sniff target — present
        // on any Kitty-spec terminal — so we set it too.
        //
        // The masquerade can be turned off via `PLY_TERM_PROGRAM=ply`
        // (or any other value). Useful when a shell rc has a Ghostty
        // integration block that conflicts with ply — drop back to
        // `ply` to keep the env clean at the cost of image-preview
        // tools needing manual configuration.
        let term_program = std::env::var("PLY_TERM_PROGRAM").unwrap_or_else(|_| "ghostty".into());
        cmd.env("TERM_PROGRAM", &term_program);
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if term_program == "ghostty" || std::env::var("PLY_KITTY_HINT").is_ok() {
            cmd.env("KITTY_WINDOW_ID", "ply");
        }
        // Shell integration (OSC 7 cwd + OSC 133 prompt marks) via a ZDOTDIR
        // shim; `[shell] integration = false` turns it off.
        if !use_override && cfg.shell.integration {
            for (k, v) in crate::shell_integration::env_for(shell_name) {
                cmd.env(k, v);
            }
        }
        // Strip a few env vars that bleed in from whichever terminal launched
        // ply, so the child shell starts close to a clean macOS Terminal.app
        // / iTerm baseline. These specifically trigger node-version prompt
        // segments to render unnecessarily.
        for v in [
            "NVM_DIR",
            "NVM_BIN",
            "NVM_INC",
            "NVM_CD_FLAGS",
            "NVM_RC_VERSION",
            "NODE_VERSION",
            "NODENV_VERSION",
            "NODENV_ROOT",
            "NODENV_SHELL",
            "NODENV_HOOK_PATH",
            "PNPM_HOME",
            "PYENV_VERSION",
            "PYENV_SHELL",
            "RBENV_VERSION",
            "RBENV_SHELL",
            "GOENV_VERSION",
        ] {
            // CommandBuilder inherits the parent env; explicitly unset.
            cmd.env_remove(v);
        }
        // Caller-supplied env (used by the AI sidecar to pass
        // `PLY_AI_PROVIDER` / `PLY_AI_SEED` to `ply-ai`).
        for (k, v) in extra_env {
            cmd.env(k, v);
        }

        let child = pair.slave.spawn_command(cmd).context("spawn shell")?;
        drop(pair.slave);

        let writer = pair.master.take_writer().context("take writer")?;
        let reader = pair.master.try_clone_reader().context("clone reader")?;

        let mut term = ply_term::Term::new(rows, cols);
        term.keep_images(false);
        let term = Arc::new(std::sync::Mutex::new(term));
        // Paint the restored screen in before the reader thread is spawned,
        // so the new shell's first prompt lands on top of the old one
        // rather than racing it.
        if let Some(bytes) = replay
            && !bytes.is_empty()
            && let Ok(mut t) = term.lock()
        {
            t.feed(bytes);
            let _ = t.take_responses();
            let _ = t.drain_kitty_images();
        }
        // After the replay: only commands this shell runs are history, and
        // only what it does now is news.
        if let Ok(mut t) = term.lock() {
            let _ = t.take_bells();
            t.record_commands(true);
            t.record_notices(true);
        }
        let child_slot: ChildSlot = Arc::new(std::sync::Mutex::new(Some(child)));
        let events = Arc::new(std::sync::Mutex::new(events_tx));
        let seq = Arc::new(AtomicU64::new(0));
        let activity = ActivitySlot::default();
        start_reader(
            id,
            reader,
            term.clone(),
            seq.clone(),
            events.clone(),
            child_slot.clone(),
            activity.clone(),
        )?;

        Ok(Self {
            id,
            writer: Arc::new(Mutex::new(writer)),
            master: Arc::new(Mutex::new(pair.master)),
            child: child_slot,
            term,
            events,
            seq,
            shell: !use_override,
            activity,
        })
    }

    /// Rebuild a pane from a hot-swap manifest entry: the PTY master and
    /// the process are the ones the previous image had (inherited across
    /// `execv`), the screen is its `dump_state`. Nothing is spawned.
    ///
    /// A process that already exited — reaped by the old image (pid 0),
    /// or dead by the time we look — is announced with `PaneExit` here,
    /// on `events_tx`, so the caller must already be listening on it.
    pub fn adopt(
        id: PaneId,
        events_tx: broadcast::Sender<SessionEvent>,
        entry: &HandoffPane,
    ) -> Result<Self> {
        // SAFETY: the manifest names fds this image inherited and nothing
        // else in it has opened; each is adopted once (the caller dedups).
        let master = unsafe { AdoptedMaster::from_raw_fd(entry.master_fd) }
            .with_context(|| format!("pane {id}: master fd {}", entry.master_fd))?;
        let writer = master.take_writer().context("take writer")?;
        let reader = master.try_clone_reader().context("clone reader")?;

        let mut term = ply_term::Term::new(entry.rows.max(1), entry.cols.max(1));
        term.keep_images(false);
        term.feed(&entry.screen);
        let _ = term.take_responses();
        let _ = term.drain_kitty_images();
        let _ = term.take_bells();
        term.record_commands(true);
        term.record_notices(true);
        // The screen can't say a command is running; the manifest can, so
        // one that ran across the swap still reports when it ends.
        if entry.running_ms > 0 {
            let cmd = Some(entry.running_cmd.clone()).filter(|c| !c.is_empty());
            term.set_running_command(Some((entry.running_ms, cmd)));
        }
        let term = Arc::new(std::sync::Mutex::new(term));

        let events = Arc::new(std::sync::Mutex::new(events_tx));
        let mut child: Option<Box<dyn portable_pty::Child + Send + Sync>> = None;
        let mut exited = None;
        if entry.child_pid > 0 {
            let mut c = AdoptedChild::new(entry.child_pid)?;
            match portable_pty::Child::try_wait(&mut c) {
                Ok(None) => child = Some(Box::new(c)),
                Ok(Some(s)) => exited = Some(Some(s.exit_code() as i32)),
                // Not our child (ECHILD): someone reaped it; never signal
                // a pid we can't vouch for.
                Err(_) => exited = Some(None),
            }
        } else {
            exited = Some(None);
        }
        if let Some(status) = exited {
            tracing::info!(pane = %id, ?status, "adopted pane's process is gone");
            send_event(&events, SessionEvent::PaneExit(id, status));
        }
        let child_slot: ChildSlot = Arc::new(std::sync::Mutex::new(child));
        let seq = Arc::new(AtomicU64::new(entry.seq));
        let activity = ActivitySlot::default();
        start_reader(
            id,
            reader,
            term.clone(),
            seq.clone(),
            events.clone(),
            child_slot.clone(),
            activity.clone(),
        )?;
        Ok(Self {
            id,
            writer: Arc::new(Mutex::new(writer)),
            master: Arc::new(Mutex::new(Box::new(master))),
            child: child_slot,
            term,
            events,
            seq,
            shell: true,
            activity,
        })
    }

    /// The fd and pid a hot-swap hands to the next image. The pid is 0
    /// once the reader has reaped the child.
    async fn handoff_handles(&self) -> Option<(i32, i32)> {
        let fd = self.master.lock().await.as_raw_fd()?;
        let pid = self
            .child
            .lock()
            .ok()?
            .as_ref()
            .and_then(|c| c.process_id())
            .map_or(0, |p| p as i32);
        Some((fd, pid))
    }

    /// Release a synchronized update (DEC 2026) the program has held past
    /// the timeout. The reader only parses when bytes arrive, so a
    /// program that sent BSU and then stalled left the daemon's term
    /// holding the frame: dumps for an attach or resync showed the screen
    /// without it, and an `OSC 133 D` inside it never became a notice.
    /// Windows flush their own replicas on their idle tick; this is the
    /// daemon's. No output event: no new bytes, and the replicas release
    /// the same bytes themselves.
    pub fn flush_expired_sync(&self) -> bool {
        let Ok(mut t) = self.term.lock() else {
            return false;
        };
        if !t.flush_expired_sync() {
            return false;
        }
        let (notices, bell) = drain_side_channels(&mut t);
        stamp_activity(&self.activity, std::time::Instant::now(), false, &notices);
        publish_notices(&self.events, self.id, notices, bell);
        true
    }

    /// Whether a busy stretch is open on this pane (`Activity::pending`):
    /// only then does the tick need `[notify]` and `check_quiet`.
    pub fn busy(&self) -> bool {
        self.activity.lock().map(|a| a.pending()).unwrap_or(false)
    }

    /// The session's tick: if this pane's busy stretch has ended in
    /// quiet (`Activity::check`) and its foreground isn't the shell at
    /// its prompt, publish `Happened::Quiet` for the supervisor to
    /// decide on, like any other notice. Returns what it published.
    pub fn check_quiet(
        &self,
        now: std::time::Instant,
        cfg: &ply_config::Notify,
    ) -> Option<crate::notices::Happened> {
        let ran = self
            .activity
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .check(now, cfg)?;
        // Only now, once per stretch, ask the OS what is running. A shell
        // in front is at its prompt — this pane's own (`idle`), or one
        // started in it — and its commands are the prompt marks' to
        // report. The name also covers `status` missing the terminal's
        // lock, which reads as not idle.
        let st = self.status();
        if st.idle || is_shell(&st.process) {
            return None;
        }
        let what = crate::notices::Happened::Quiet {
            process: Some(st.process).filter(|p| !p.is_empty()),
            ms: ran.as_millis() as u64,
        };
        send_event(
            &self.events,
            SessionEvent::Notice {
                pane: self.id,
                what: what.clone(),
            },
        );
        Some(what)
    }

    /// `ply inspect`: the daemon's term state for this pane, and the
    /// question to every window put in the pane's output stream at the
    /// same point (the term stays locked across both, as the reader's
    /// feed-and-publish does). Returns the lines and the sequence they
    /// reflect. Reads only.
    pub fn inspect_and_ask(&self, req: u64) -> Option<(Vec<(String, String)>, u64)> {
        let t = self.term.lock().ok()?;
        let lines = t.inspect();
        let seq = self.seq.load(Ordering::Acquire);
        send_event(
            &self.events,
            SessionEvent::InspectReplica { pane: self.id, req },
        );
        Some((lines, seq))
    }

    /// The pane's screen sequence (`seq`): changes on every feed.
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    /// A clean re-render of the screen, with the size it was rendered for
    /// and the sequence it reflects, taken under the term lock so no feed
    /// or resize can slip between the three.
    pub fn dump(&self) -> Option<ScreenDump> {
        let t = self.term.lock().ok()?;
        let (rows, cols) = t.size();
        Some(ScreenDump {
            pane: self.id,
            seq: self.seq.load(Ordering::Acquire),
            rows,
            cols,
            bytes: t.dump_state(),
        })
    }

    /// Point this pane's output at a different session's event bus. Called
    /// when the pane is moved; the PTY, the child and the screen are
    /// untouched, only where the bytes are published changes.
    pub fn retarget(&self, tx: broadcast::Sender<SessionEvent>) {
        if let Ok(mut slot) = self.events.lock() {
            *slot = tx;
        }
    }

    /// Working directory of the pane's foreground process (the shell, or
    /// whatever it is running). Best-effort: `None` if the PTY is gone
    /// or the OS won't tell us.
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        let master = self.master.try_lock().ok()?;
        let fd = master.as_raw_fd()?;
        // Foreground process group of the terminal, falling back to the
        // child we spawned. The group leader's pid is the group id.
        let fg = unsafe { libc::tcgetpgrp(fd) };
        let pid = if fg > 0 {
            fg
        } else {
            master.process_group_leader()?
        };
        drop(master);
        proc_cwd(pid)
    }

    pub async fn write_input(&self, bytes: &[u8]) -> std::io::Result<()> {
        // Before the shell sees it: the first key at a prompt marks where
        // its input starts, for history (`Term::note_typed`). `try_lock`,
        // because a key must never wait behind a reader feeding output;
        // a miss only costs that one prompt.
        if let Ok(mut t) = self.term.try_lock() {
            t.note_typed(bytes);
        }
        // What the program prints back now is an answer, not work.
        self.activity
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .input(std::time::Instant::now());
        let mut w = self.writer.lock().await;
        // The PTY writer is a plain blocking fd. If the child has stopped
        // draining its input the write blocks; keep that off the async
        // worker so other panes keep flowing.
        tokio::task::block_in_place(|| {
            w.write_all(bytes)?;
            w.flush()
        })
    }

    /// The reader thread has already reaped the child (EOF on the PTY).
    pub fn has_exited(&self) -> bool {
        self.child
            .lock()
            .map(|slot| slot.is_none())
            .unwrap_or(false)
    }

    pub async fn resize(&self, rows: u16, cols: u16) {
        // Resize and publish under the term lock, as the reader does with
        // output, so a client applies the resize at the same point in the
        // stream the daemon did: bytes on either side of it wrap and
        // clamp identically on both ends. The `Layout` that follows is
        // computed when the client's pump gets to it, which can be after
        // a further resize — it cannot be what sizes the replica.
        if let Ok(mut t) = self.term.lock() {
            t.resize(rows, cols);
            let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
            send_event(
                &self.events,
                SessionEvent::Resized {
                    pane: self.id,
                    seq,
                    rows,
                    cols,
                },
            );
        }
        let m = self.master.lock().await;
        let _ = m.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Close the pane the way a terminal does when its window goes away:
    /// SIGHUP to the foreground job and to the pane's own process, and
    /// SIGKILL only if something is still there after `CLOSE_GRACE`.
    /// Returns at once; the pane leaves the layout when its process exits.
    ///
    /// The grace is for programs that tidy up on hangup. Issei, run from a
    /// pane by `ply run`, puts the user's `.env` back on SIGHUP; portable-
    /// pty's own kill gave it 200 ms before SIGKILL, which ⌘w on such a
    /// pane cut short. The foreground job is signalled too because a shell
    /// that dies of SIGHUP does not always pass it on to a job it started.
    pub fn kill(&self) {
        let Some(own) = self.child_pid() else {
            return; // already exited and reaped
        };
        let fg = self.foreground_pgrp().filter(|&g| g != own);
        if let Some(g) = fg {
            unsafe { libc::killpg(g, libc::SIGHUP) };
        }
        unsafe { libc::kill(own, libc::SIGHUP) };
        let child = self.child.clone();
        let _ = std::thread::Builder::new()
            .name(format!("plyd-close-{}", self.id.0))
            .spawn(move || {
                let deadline = std::time::Instant::now() + CLOSE_GRACE;
                while std::time::Instant::now() < deadline {
                    // The reader reaps the child and empties the slot.
                    if child.lock().map(|c| c.is_none()).unwrap_or(true) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                if let Some(g) = fg {
                    unsafe { libc::killpg(g, libc::SIGKILL) };
                }
                if let Ok(mut guard) = child.lock()
                    && let Some(c) = guard.as_mut()
                {
                    let _ = c.kill();
                }
            });
    }

    /// SIGHUP to the terminal's foreground job when it is a process group
    /// other than the pane's own process, as `kill` sends it; for plyd's
    /// clean stop (`hang_up_jobs`).
    pub fn hang_up_job(&self) {
        let Some(own) = self.child_pid() else {
            return;
        };
        if let Some(g) = self.foreground_pgrp().filter(|&g| g != own) {
            unsafe { libc::killpg(g, libc::SIGHUP) };
        }
    }

    /// The pane's own process (the shell, or the command `ply run`
    /// started), while it is running.
    fn child_pid(&self) -> Option<libc::pid_t> {
        let guard = self.child.lock().ok()?;
        let pid = guard.as_ref()?.process_id()?;
        Some(pid as libc::pid_t)
    }

    /// The terminal's foreground process group: the shell at its prompt,
    /// or whatever job it is running.
    fn foreground_pgrp(&self) -> Option<libc::pid_t> {
        let master = self.master.try_lock().ok()?;
        let fd = master.as_raw_fd()?;
        match unsafe { libc::tcgetpgrp(fd) } {
            g if g > 0 => Some(g),
            _ => None,
        }
    }

    /// What the pane is running right now, for `ply ls`.
    pub fn status(&self) -> PaneStatus {
        let own = self.child_pid();
        let fg = self.foreground_pgrp();
        let pid = fg.or(own);
        let process = pid.and_then(proc_name).unwrap_or_default();
        // A shell at its prompt owns the terminal itself; while it runs a
        // job, the job's group does.
        let idle = self.shell && own.is_some() && fg == own && is_shell(&process);
        PaneStatus {
            cwd: pid.and_then(proc_cwd),
            process,
            idle,
            started: own.and_then(proc_started),
        }
    }
}

/// How long `Pane::kill` waits after SIGHUP before it uses SIGKILL.
const CLOSE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// See `Pane::status`.
pub struct PaneStatus {
    pub cwd: Option<std::path::PathBuf>,
    pub process: String,
    pub idle: bool,
    /// Unix seconds the pane's own process (its shell) started, from the
    /// OS, so a hot-swap doesn't reset it: `ply daemon shells --before`.
    pub started: Option<u64>,
}

/// Whether a process name is an interactive shell: the user's `$SHELL`
/// or one of the usual ones. A login shell's `-zsh` counts.
fn is_shell(name: &str) -> bool {
    let name = name.trim_start_matches('-');
    if name.is_empty() {
        return false;
    }
    let own = std::env::var("SHELL").ok();
    let own = own
        .as_deref()
        .and_then(|s| std::path::Path::new(s).file_name())
        .and_then(|n| n.to_str());
    own == Some(name)
        || matches!(
            name,
            "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "mksh" | "tcsh" | "csh" | "nu"
        )
}

/// One window (tab): its own pane tree, focus, zoom and sync state. Panes
/// themselves live in `Session::panes`; a pane belongs to exactly one
/// window's tree.
pub struct Window {
    pub name: String,
    pub tree: PaneTree,
    pub focused: PaneId,
    pub zoomed: Option<PaneId>,
    pub sync: bool,
    /// Panes shown above the tree at their own rects (not in `tree`).
    pub floating: Vec<FloatPane>,
    pub floating_visible: bool,
    /// Last preset applied via `layout`, so `layout next` can cycle.
    pub preset: Option<ply_protocol::LayoutPreset>,
    /// dwm tiling. While set, `retile` keeps the tree in master shape
    /// after every change: a new pane (split, embed, move-in) becomes
    /// the master, closing one closes the gap, and `promote` is dwm's
    /// zoom. Persisted; `layout master` toggles it, any other preset
    /// clears it.
    pub master: bool,
    /// dwm's nmaster: how many panes the master column holds while
    /// `master` is set. Starts from `[layout] masters` when the tiling
    /// comes on; `masters +` / `masters -` move it. Never below 1.
    pub masters: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct FloatPane {
    pub pane: PaneId,
    pub rect: Rect,
}

impl Window {
    /// A one-pane window tiled the way `[layout]` says. Reads the config
    /// file, like `place` does, so an edit applies to the next tab.
    fn new(name: String, pane: PaneId) -> Self {
        let cfg = ply_config::load(&ply_config::default_path());
        Self::with_defaults(name, pane, &cfg.layout)
    }

    fn with_defaults(name: String, pane: PaneId, defaults: &ply_config::Layout) -> Self {
        Self {
            name,
            tree: PaneTree::single(pane),
            focused: pane,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            preset: None,
            master: defaults.tiling == ply_config::Tiling::Master,
            masters: defaults.masters.max(1),
        }
    }

    /// Keep a master-layout window in shape. Runs from `apply_layout`,
    /// which every mutation path reaches before it persists or
    /// broadcasts, so no caller has to remember it.
    fn retile(&mut self) {
        if self.master {
            self.tree.retile_master(self.nmaster());
        }
    }

    fn nmaster(&self) -> usize {
        usize::from(self.masters.max(1))
    }

    /// Put a pane into the tree: into the dwm order of a master-layout
    /// window — at the bottom of the stack unless `[layout] new_pane =
    /// "master"` puts it at the head — else split off `anchor` in
    /// `dir`. False if `anchor` isn't tiled.
    fn place(&mut self, anchor: PaneId, new: PaneId, dir: SplitDir) -> bool {
        if self.master {
            if !self.leaves().contains(&anchor) {
                return false;
            }
            // Re-read per arrival, like `[shell]` per spawn, so a config
            // edit applies to the next pane without bouncing the daemon.
            let cfg = ply_config::load(&ply_config::default_path());
            match cfg.layout.new_pane {
                ply_config::NewPane::Master => self.tree.insert_master(new, self.nmaster()),
                ply_config::NewPane::Stack => self.tree.insert_last(new, self.nmaster()),
            }
            true
        } else {
            self.tree.split(anchor, new, dir)
        }
    }

    /// `place` for `ply run --split`: in a manually tiled window the new
    /// pane goes on the side and at the share asked for; a dwm window
    /// puts it in dwm order, as it does every arrival.
    fn place_run(&mut self, anchor: PaneId, new: PaneId, split: RunSplit) -> bool {
        if self.master {
            return self.place(anchor, new, split.dir);
        }
        let share = split.size.map(|pct| f32::from(pct) / 100.0);
        self.tree
            .split_placed(anchor, new, split.dir, split.before, share)
    }

    /// Tiled panes only.
    fn leaves(&self) -> Vec<PaneId> {
        leaves(&self.tree)
    }

    /// Tiled and floating panes.
    pub fn all_panes(&self) -> Vec<PaneId> {
        let mut v = self.leaves();
        v.extend(self.floating.iter().map(|f| f.pane));
        v
    }

    fn contains(&self, pane: PaneId) -> bool {
        self.all_panes().contains(&pane)
    }

    /// The panes a window on this tab has on screen: the zoomed one
    /// alone, else every tiled pane but a stack's collapsed members; the
    /// floats while their layer is up. What "looking at" means for a
    /// notice (`notices`).
    pub fn shown_panes(&self) -> Vec<PaneId> {
        let mut v: Vec<PaneId> = match self.zoomed {
            Some(z) => vec![z],
            None => self
                .tree
                .layout(Rect::new(0, 0, 200, 100))
                .into_iter()
                .map(|(p, _)| p)
                .collect(),
        };
        if self.floating_visible {
            v.extend(self.floating.iter().map(|f| f.pane));
        }
        v
    }

    fn is_floating(&self, pane: PaneId) -> bool {
        self.floating.iter().any(|f| f.pane == pane)
    }

    /// Keep a float inside the window and at least a few cells big.
    fn clamp_float(rect: Rect, win: Rect) -> Rect {
        let w = rect.w.clamp(4, win.w.max(4));
        let h = rect.h.clamp(2, win.h.max(2));
        let x = rect.x.min(win.w.saturating_sub(w));
        let y = rect.y.min(win.h.saturating_sub(h));
        Rect::new(x, y, w, h)
    }

    /// Where a new float goes: 60% of the window, centred, cascaded a
    /// little per existing float.
    fn next_float_rect(&self, win: Rect) -> Rect {
        let w = (win.w as u32 * 3 / 5).max(20).min(win.w as u32) as u16;
        let h = (win.h as u32 * 3 / 5).max(6).min(win.h as u32) as u16;
        let n = (self.floating.len() as u16 % 6) * 2;
        let x = (win.w.saturating_sub(w)) / 2 + n;
        let y = (win.h.saturating_sub(h)) / 2 + n;
        Self::clamp_float(Rect::new(x, y, w, h), win)
    }

    /// Tiled layout (zoom-aware).
    fn tiled_layout(&self, rect: Rect) -> Vec<(PaneId, Rect)> {
        match self.zoomed {
            Some(z) if self.leaves().contains(&z) => vec![(z, rect)],
            _ => self.tree.layout(rect),
        }
    }

    /// The rects actually shown: tiled, then visible floats (drawn on top).
    fn effective_layout(&self, rect: Rect) -> Vec<(PaneId, Rect)> {
        let mut v = self.tiled_layout(rect);
        if self.floating_visible {
            for f in &self.floating {
                let r = Self::clamp_float(f.rect, rect);
                v.push((f.pane, Rect::new(rect.x + r.x, rect.y + r.y, r.w, r.h)));
            }
        }
        v
    }

    fn snapshot(&self) -> ply_protocol::WindowSnapshot {
        ply_protocol::WindowSnapshot {
            name: self.name.clone(),
            tree: to_wire(&self.tree),
            focused: self.focused,
            zoomed: self.zoomed.filter(|z| self.leaves().contains(z)),
            sync: self.sync,
            floating: self
                .floating
                .iter()
                .map(|f| ply_protocol::FloatSnapshot {
                    pane: f.pane,
                    x: f.rect.x,
                    y: f.rect.y,
                    w: f.rect.w,
                    h: f.rect.h,
                })
                .collect(),
            floating_visible: self.floating_visible,
            master: self.master,
            masters: self.masters,
        }
    }
}

pub struct Session {
    #[allow(dead_code)]
    pub name: String,
    /// Tab order. Never empty.
    pub windows: Vec<Window>,
    pub active: usize,
    pub panes: HashMap<PaneId, Arc<Pane>>,
    pub cols: u16,
    pub rows: u16,
    pub events_tx: broadcast::Sender<SessionEvent>,
    /// User-set labels per pane (empty entries means "no override").
    pub pane_names: HashMap<PaneId, String>,
    /// Set by `delete` / `clear_all`. The supervisor and periodic flush
    /// still hold this session while its shells die; without the flag
    /// their final save would resurrect the deleted layout on disk.
    pub deleted: bool,
    /// Window size of every attached client, by connection id. The
    /// session runs at the smallest of them (tmux semantics) so a second,
    /// smaller window doesn't cut off what the first one shows.
    pub client_sizes: HashMap<u64, (u16, u16)>,
    /// What each attached client is looking at. Two windows on one
    /// session can sit on different ply windows / panes; `active` and
    /// `Window::focused` remain the session default (last activity),
    /// used for new attaches and persistence.
    pub client_focus: HashMap<u64, PaneId>,
    /// Unix seconds of the last attach or keystroke (`ply ls --json`);
    /// 0 until there is one. Not persisted.
    pub last_used: u64,
    /// Adopted across a hot-swap while the state was locked, so with no
    /// saved layout to rebuild from: every pane got a tab of its own. The
    /// real layout is still on disk; nothing writes over it until
    /// `relayout_pending` puts it back once the state opens.
    pub layout_pending: bool,
    /// Made fresh while the state was locked (a cold start that couldn't
    /// read the key): its panes are new, and whatever is saved under this
    /// name was never read. Comes with `layout_pending`, so the one new
    /// tab doesn't save over the saved ones; once the state opens they
    /// are respawned beside it.
    pub created_locked: bool,
    /// What each window was on before `ply run` opened a tab and took
    /// its focus there (`run_in`), by a pane of that tab: when the tab
    /// goes, a window still on it goes back there (`go_back`), not to
    /// whichever tab slid into its place. Not persisted: a cold start or
    /// a hot-swap forgets it, and the tab closes as any other.
    pub returns: HashMap<PaneId, RunReturn>,
}

/// Where to go back to when a tab `ply run` opened goes (`Session::
/// returns`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunReturn {
    /// Each window on the session then, and the pane it had.
    pub clients: Vec<(u64, PaneId)>,
    /// The session's own focus then (what a window attaching later gets).
    pub default: PaneId,
}

impl Session {
    pub fn touch(&mut self) {
        self.last_used = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
    }

    /// The pane this client is looking at: its own focus while that pane
    /// exists, else the session default.
    pub fn focused_for(&self, conn: u64) -> PaneId {
        self.client_focus
            .get(&conn)
            .copied()
            .filter(|p| self.window_of(*p).is_some())
            .unwrap_or_else(|| self.focused())
    }

    pub fn active_for(&self, conn: u64) -> usize {
        self.window_of(self.focused_for(conn))
            .unwrap_or_else(|| self.active.min(self.windows.len().saturating_sub(1)))
    }

    pub fn win_for(&self, conn: u64) -> &Window {
        &self.windows[self.active_for(conn)]
    }

    pub fn win_for_mut(&mut self, conn: u64) -> &mut Window {
        let i = self.active_for(conn);
        &mut self.windows[i]
    }

    /// Whether a window with the keyboard focus has `pane` on screen:
    /// on its tab, or in its peek.
    pub fn seen(&self, pane: PaneId, notices: &crate::notices::Notices) -> bool {
        self.client_sizes
            .keys()
            .any(|c| self.looked_at(*c, notices).contains(&pane))
    }

    /// Clear the marks of every pane a focused window on this session
    /// shows: they have been seen.
    pub fn clear_seen(&self, notices: &crate::notices::Notices) {
        let shown: Vec<PaneId> = self
            .client_sizes
            .keys()
            .flat_map(|c| self.looked_at(*c, notices))
            .collect();
        if !shown.is_empty() {
            notices.clear(&shown);
        }
    }

    /// What window `conn` shows the user right now: nothing while it is
    /// in the background, else its tab's panes on screen and the pane its
    /// peek shows, if that is one of this session's (a peek names a pane
    /// of its own session; a stale one from before a switch is ignored).
    fn looked_at(&self, conn: u64, notices: &crate::notices::Notices) -> Vec<PaneId> {
        if !notices.is_focused(conn) {
            return Vec::new();
        }
        let mut v = self.win_for(conn).shown_panes();
        if let Some(p) = notices.peeked(conn)
            && self.window_of(p).is_some()
        {
            v.push(p);
        }
        v
    }

    /// A desktop notice for `pane` of this session, with where it is.
    pub fn notice_for(
        &self,
        pane: PaneId,
        kind: ply_protocol::NoticeKind,
    ) -> Option<ply_protocol::Notice> {
        let wi = self.window_of(pane)?;
        let w = &self.windows[wi];
        let index = w.all_panes().iter().position(|p| *p == pane)?;
        Some(ply_protocol::Notice {
            session: self.name.clone(),
            tab: wi as u32,
            tab_name: w.name.clone(),
            pane,
            pane_index: index as u32 + 1,
            pane_name: self.pane_names.get(&pane).cloned().unwrap_or_default(),
            kind,
        })
    }

    /// Focus `pane` for this client; the session default follows.
    /// Returns false if the pane doesn't exist.
    pub fn set_focus(&mut self, conn: u64, pane: PaneId) -> bool {
        let Some(wi) = self.window_of(pane) else {
            return false;
        };
        self.client_focus.insert(conn, pane);
        self.active = wi;
        let w = &mut self.windows[wi];
        w.focused = pane;
        // Focusing a stacked pane brings it to the front of its stack.
        w.tree.set_stack_active(pane);
        // A zoomed window renders exactly one pane, so the zoom has to
        // follow the focus — otherwise focusing a neighbour leaves the old
        // pane on screen and types into one the user can't see. Floats are
        // drawn over the zoom, so they don't take it with them.
        if w.zoomed.is_some() && !w.is_floating(pane) {
            w.zoomed = Some(pane);
        }
        true
    }

    pub fn set_active(&mut self, conn: u64, wi: usize) -> bool {
        if wi >= self.windows.len() {
            return false;
        }
        let pane = self.windows[wi].focused;
        self.set_focus(conn, pane)
    }

    /// Clients that were on a pane that just went away move to `to`.
    fn refocus_clients(&mut self, from: PaneId, to: PaneId) {
        for f in self.client_focus.values_mut() {
            if *f == from {
                *f = to;
            }
        }
    }

    /// The layout as one client sees it: its own window and focus.
    pub fn snapshot_for(&self, conn: u64) -> LayoutSnapshot {
        let mut snap = self.snapshot();
        let focused = self.focused_for(conn);
        let active = self.active_for(conn);
        if let Some(w) = snap.windows.get_mut(active) {
            w.focused = focused;
            snap.tree = w.tree.clone();
        }
        snap.active = active;
        snap.focused = focused;
        snap
    }

    /// Record a client's window size; returns true if the session's
    /// effective size changed.
    pub fn set_client_size(&mut self, conn: u64, cols: u16, rows: u16) -> bool {
        self.client_sizes.insert(conn, (cols.max(1), rows.max(1)));
        self.recompute_size()
    }

    /// Forget a client; returns true if the effective size changed.
    pub fn drop_client(&mut self, conn: u64) -> bool {
        self.client_focus.remove(&conn);
        if self.client_sizes.remove(&conn).is_none() {
            return false;
        }
        self.recompute_size()
    }

    fn recompute_size(&mut self) -> bool {
        let Some((cols, rows)) = self
            .client_sizes
            .values()
            .copied()
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
        else {
            return false;
        };
        let changed = cols != self.cols || rows != self.rows;
        self.cols = cols;
        self.rows = rows;
        changed
    }

    pub fn rect(&self) -> Rect {
        Rect::new(0, 0, self.cols, self.rows)
    }

    pub fn win(&self) -> &Window {
        &self.windows[self.active.min(self.windows.len().saturating_sub(1))]
    }

    pub fn focused(&self) -> PaneId {
        self.win().focused
    }

    /// Index of the window holding `pane`.
    pub fn window_of(&self, pane: PaneId) -> Option<usize> {
        self.windows.iter().position(|w| w.contains(pane))
    }

    /// Panes of the active window that keyboard input should reach: all
    /// of them when sync is on, else just `pane`.
    pub fn input_targets(&self, pane: PaneId) -> Vec<PaneId> {
        let Some(w) = self.window_of(pane).map(|i| &self.windows[i]) else {
            return vec![pane];
        };
        if w.sync { w.leaves() } else { vec![pane] }
    }

    /// Take a dead pane out of whichever window holds it. A window whose
    /// last pane dies is removed (unless it is the only window — then the
    /// session keeps its empty shell slot, as before, and the supervisor
    /// ends the session once nothing in it runs: `is_spent`). Returns
    /// whether the layout changed.
    pub fn remove_pane(&mut self, id: PaneId) -> bool {
        let Some(wi) = self.window_of(id) else {
            self.panes.remove(&id);
            self.returns.remove(&id);
            self.pane_names.remove(&id);
            return false;
        };
        if let Some(fi) = self.windows[wi].floating.iter().position(|f| f.pane == id) {
            self.windows[wi].floating.remove(fi);
            self.panes.remove(&id);
            // Its label goes with it: kept, it was saved and sent in every
            // layout for the session's whole life.
            self.pane_names.remove(&id);
            let w = &mut self.windows[wi];
            let next = w
                .floating
                .first()
                .filter(|_| w.floating_visible)
                .map(|f| f.pane)
                .or_else(|| leaves(&w.tree).first().copied())
                .unwrap_or(id);
            if w.focused == id {
                w.focused = next;
            }
            self.refocus_clients(id, next);
            // The tab stays, as below for a tiled pane.
            if let Some(r) = self.returns.remove(&id)
                && next != id
            {
                self.returns.insert(next, r);
            }
            return true;
        }
        let closed_in_tree = self.windows[wi].tree.close(id);
        if !closed_in_tree {
            if self.windows.len() == 1 {
                return false;
            }
            // The window goes, and so does everything else in it. Floats
            // left in `panes` with no window pointing at them would be
            // running processes that no layout can ever show — the same
            // sweep `close_window` does.
            let doomed = self.windows[wi].all_panes();
            let was_active = self.active == wi;
            self.windows.remove(wi);
            for &other in &doomed {
                if let Some(p) = self.panes.remove(&other)
                    && other != id
                {
                    p.kill();
                }
                self.pane_names.remove(&other);
            }
            if self.active >= self.windows.len() {
                self.active = self.windows.len() - 1;
            } else if self.active > wi {
                self.active -= 1;
            }
            self.go_back(&doomed, was_active, None);
            return true;
        }
        self.panes.remove(&id);
        self.pane_names.remove(&id);
        let w = &mut self.windows[wi];
        let next = leaves(&w.tree).first().copied().unwrap_or(id);
        if w.focused == id {
            w.focused = next;
        }
        if w.zoomed == Some(id) {
            w.zoomed = None;
        }
        self.refocus_clients(id, next);
        // The tab stays (its other panes): where to go back to when it
        // goes moves to one of them.
        if let Some(r) = self.returns.remove(&id)
            && next != id
        {
            self.returns.insert(next, r);
        }
        true
    }

    /// A tab whose panes were `doomed` is gone: if `ply run` opened it
    /// (`returns`), each window that came there from another tab and is
    /// still on it (its focus one of `doomed`; `closer`, the window that
    /// closed it, in any case) goes back to the pane it had, when that
    /// pane is still there; so does the session's own focus when the tab
    /// was its active one. Any other window, and a pane gone meanwhile,
    /// is left as the removal put it.
    fn go_back(&mut self, doomed: &[PaneId], was_active: bool, closer: Option<u64>) {
        let mut found = None;
        for d in doomed {
            if let Some(r) = self.returns.remove(d) {
                found.get_or_insert(r);
            }
        }
        let Some(r) = found else { return };
        let mut moved = false;
        for (conn, prev) in r.clients {
            let on_it = closer == Some(conn)
                || self
                    .client_focus
                    .get(&conn)
                    .is_some_and(|p| doomed.contains(p));
            if on_it && self.client_sizes.contains_key(&conn) && self.set_focus(conn, prev) {
                moved = true;
            }
        }
        if was_active
            && !moved
            && let Some(wi) = self.window_of(r.default)
        {
            self.active = wi;
        }
    }

    /// Nothing in this session runs any more: every pane it holds has
    /// exited (the last one stays in the only tab's slot, `remove_pane`).
    /// Not a session already deleted. One whose real layout is still on
    /// disk unread (`layout_pending`) ends too, so its window closes
    /// rather than sit on a dead pane, but `end_session` leaves what is
    /// saved under its name alone: those tabs were never brought back.
    pub fn is_spent(&self) -> bool {
        !self.deleted && self.panes.values().all(|p| p.has_exited())
    }

    /// `RenamePane`: label a pane of this session, trimmed and cut to
    /// `PANE_LABEL_MAX` chars; an empty name takes the label away. A
    /// label for an id that is not one of its panes is not kept: before,
    /// it was saved and sent in every layout with nothing to show it on,
    /// for the session's life, and the name had no length limit.
    pub fn label_pane(&mut self, pane: PaneId, name: &str) {
        let label = pane_label(name);
        if label.is_empty() {
            self.pane_names.remove(&pane);
        } else if self.panes.contains_key(&pane) {
            self.pane_names.insert(pane, label.to_string());
        }
    }

    /// Take a live pane out of this session, keeping it alive, for a move
    /// into another window or session. Unlike `remove_pane` the `Arc` is
    /// handed back rather than dropped, so the PTY and the process on the
    /// other end of it survive the journey.
    ///
    /// Refuses to move the last pane of a single-window session: the move
    /// would leave a session with nothing in it, which is worse than
    /// telling you no.
    pub fn detach_pane(&mut self, id: PaneId) -> Result<(Arc<Pane>, Option<String>)> {
        self.check_detachable(id)?;
        let pane = self
            .panes
            .get(&id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no such pane: {id}"))?;
        // Before `remove_pane`, which forgets it: the label moves with the
        // pane.
        let name = self.pane_names.get(&id).cloned();
        if !self.remove_pane(id) {
            anyhow::bail!("can't move a session's only pane");
        }
        Ok((pane, name))
    }

    /// Would `detach_pane` succeed? Checked up front so a refused move
    /// does nothing at all — in particular, so it doesn't create the
    /// target session first and then decline to use it.
    pub fn check_detachable(&self, id: PaneId) -> Result<()> {
        let Some(wi) = self.window_of(id) else {
            anyhow::bail!("no such pane: {id}");
        };
        let w = &self.windows[wi];
        let last_tiled = !w.is_floating(id) && w.leaves() == [id];
        if last_tiled && self.windows.len() == 1 {
            anyhow::bail!("can't move a session's only pane");
        }
        if last_tiled && !w.floating.is_empty() {
            // Taking the last tiled pane removes the window, and the window
            // takes its floats with it — killing shells is not what "move"
            // means.
            anyhow::bail!("tab {} would close and lose its floating panes", wi + 1);
        }
        Ok(())
    }

    /// Take in a pane from elsewhere, splitting it into `window`'s focused
    /// pane. Side by side, like `⌘d` — a moved pane arrives the way a new
    /// one would, and `⌘p space` or move mode rearranges it from there.
    pub fn adopt_pane(
        &mut self,
        pane: Arc<Pane>,
        window: usize,
        name: Option<String>,
    ) -> Result<()> {
        let wi = window.min(self.windows.len().saturating_sub(1));
        let Some(w) = self.windows.get_mut(wi) else {
            anyhow::bail!("session has no windows");
        };
        let id = pane.id;
        // The focused pane is where a new split goes — unless it's a
        // float, which isn't in the tree to be split; then the first tiled
        // pane stands in.
        let anchor = if w.is_floating(w.focused) {
            leaves(&w.tree).first().copied().unwrap_or(w.focused)
        } else {
            w.focused
        };
        if !w.place(anchor, id, SplitDir::Vertical) {
            anyhow::bail!("couldn't place the pane in tab {}", wi + 1);
        }
        w.focused = id;
        // A zoom showing some other pane would hide the arrival entirely.
        w.zoomed = None;
        self.panes.insert(id, pane);
        if let Some(n) = name {
            self.pane_names.insert(id, n);
        }
        Ok(())
    }

    /// Name for a new window: the lowest unused number.
    fn next_window_name(&self) -> String {
        let mut n = self.windows.len() + 1;
        loop {
            let name = n.to_string();
            if !self.windows.iter().any(|w| w.name == name) {
                return name;
            }
            n += 1;
        }
    }

    /// Every pane's screen, keyed by the same pane ids `snapshot` writes,
    /// so a restore can pair them up. Panes whose dump is implausibly large
    /// even after trimming are left out — losing one pane's scrollback
    /// beats a multi-megabyte write on every slow tick.
    pub fn replay_snapshot(&self) -> ReplaySnapshot {
        let panes = self
            .panes
            .iter()
            .filter_map(|(id, pane)| {
                let t = pane.term.lock().ok()?;
                let mut bytes = t.dump_scrollback(REPLAY_MAX_HISTORY_ROWS);
                if bytes.len() > REPLAY_MAX_BYTES {
                    bytes = t.dump_scrollback(REPLAY_TRIM_HISTORY_ROWS);
                }
                (bytes.len() <= REPLAY_MAX_BYTES).then_some((*id, bytes))
            })
            .collect();
        ReplaySnapshot { panes }
    }

    /// Each pane's `Term` revision. Cheap to collect, and it changes on any
    /// output at all, so the slow scrollback flush can skip a session where
    /// nothing has been printed since last time.
    pub fn pane_revisions(&self) -> HashMap<PaneId, u64> {
        self.panes
            .iter()
            .filter_map(|(id, p)| p.term.lock().ok().map(|t| (*id, t.revision())))
            .collect()
    }

    pub fn snapshot(&self) -> LayoutSnapshot {
        // Strip empty labels so the client doesn't paint blank names.
        let pane_names = self
            .pane_names
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let cwds = self
            .panes
            .iter()
            .filter_map(|(id, p)| p.cwd().map(|c| (*id, c.to_string_lossy().into_owned())))
            .collect();
        let active = self.active.min(self.windows.len().saturating_sub(1));
        LayoutSnapshot {
            tree: to_wire(&self.win().tree),
            focused: self.focused(),
            cols: self.cols,
            rows: self.rows,
            pane_names,
            cwds,
            windows: self.windows.iter().map(Window::snapshot).collect(),
            active,
            protocol: PROTOCOL_VERSION,
        }
    }

    /// Resize every window's visible panes to the session rect. All
    /// windows, not just the active one: attached clients may be looking
    /// at different windows of the same session.
    pub async fn apply_layout(&mut self) {
        for w in &mut self.windows {
            w.retile();
        }
        for w in &self.windows {
            for (pane_id, r) in w.effective_layout(self.rect()) {
                if let Some(p) = self.panes.get(&pane_id) {
                    p.resize(r.h.max(1), r.w.max(1)).await;
                }
            }
        }
    }

    /// A clean re-render of every pane's screen, for a client that is
    /// attaching or resyncing.
    pub fn screen_dumps(&self) -> Vec<ScreenDump> {
        self.panes.values().filter_map(|p| p.dump()).collect()
    }
}

pub struct Mux {
    sessions: HashMap<String, Arc<Mutex<Session>>>,
    next_pane: AtomicU64,
    storage: Arc<Storage>,
    image: SelfImage,
    /// The `Arc` this mux lives in (`Mux::shared`), for a session's
    /// supervisor to take an ended session out of it. Dangling for a bare
    /// `Mux::new`, as in unit tests: an ended session then stays listed.
    me: std::sync::Weak<Mutex<Mux>>,
    /// Pane marks and desktop notices, across every session.
    notices: Arc<crate::notices::Notices>,
}

/// The binary this daemon is running and the socket it listens on: what
/// a hot-swap needs to know about itself.
#[derive(Clone, Debug)]
pub struct SelfImage {
    /// The only file plyd ever execs. `current_exe()` at startup (on macOS
    /// the launch path, so it names the new file once an install replaces
    /// the old one); `PLYD_EXEC_PATH` overrides it, for tests.
    pub path: std::path::PathBuf,
    /// sha256 of `path` at startup. "An upgrade is available" means the
    /// file's hash is now something else.
    pub hash: Option<[u8; 32]>,
    pub listen_fd: Option<std::os::fd::RawFd>,
    /// The release this image took its panes over from, after a
    /// hot-swap. Windows of that release were attached a moment ago and
    /// reconnect on their own; see `connection::hello_verdict`.
    pub adopted_from: Option<String>,
}

impl SelfImage {
    pub fn capture(listen_fd: Option<std::os::fd::RawFd>) -> Self {
        let path = std::env::var_os("PLYD_EXEC_PATH")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("plyd"));
        let hash = file_sha256(&path);
        if hash.is_none() {
            tracing::warn!(
                ?path,
                "can't hash own binary; upgrades will be offered on every check"
            );
        }
        Self {
            path,
            hash,
            listen_fd,
            adopted_from: None,
        }
    }

    /// The path to swap to, if the file there is no longer the one this
    /// image started from. Reads the whole binary, so call it off the
    /// mux lock and only when asked (an `UpgradeDaemon`, a mismatched
    /// `Hello`).
    pub fn upgrade_available(&self) -> Option<std::path::PathBuf> {
        let now = file_sha256(&self.path)?;
        (Some(now) != self.hash).then(|| self.path.clone())
    }
}

fn file_sha256(path: &std::path::Path) -> Option<[u8; 32]> {
    use sha2::Digest;
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut f, &mut h).ok()?;
    Some(h.finalize().into())
}

impl Mux {
    pub fn new(storage: Arc<Storage>, image: SelfImage) -> Self {
        Self {
            sessions: HashMap::new(),
            next_pane: AtomicU64::new(0),
            storage,
            image,
            me: std::sync::Weak::new(),
            notices: Arc::new(crate::notices::Notices::new()),
        }
    }

    /// The daemon's mux: `new`, in the `Arc` its sessions' supervisors
    /// can reach it through.
    pub fn shared(storage: Arc<Storage>, image: SelfImage) -> Arc<Mutex<Mux>> {
        Arc::new_cyclic(|me| {
            let mut mux = Self::new(storage, image);
            mux.me = me.clone();
            Mutex::new(mux)
        })
    }

    pub fn image(&self) -> SelfImage {
        self.image.clone()
    }

    pub fn notices(&self) -> Arc<crate::notices::Notices> {
        self.notices.clone()
    }

    /// Notices that don't read the user's config file (tests).
    #[cfg(test)]
    fn with_notices(mut self, notices: crate::notices::Notices) -> Self {
        self.notices = Arc::new(notices);
        self
    }

    pub fn alloc_pane_id(&self) -> PaneId {
        PaneId(self.next_pane.fetch_add(1, Ordering::SeqCst))
    }

    /// The first of `n` consecutive pane ids, for panes spawned away from
    /// the mux lock.
    pub fn alloc_pane_ids(&self, n: usize) -> u64 {
        self.next_pane.fetch_add(n as u64, Ordering::SeqCst)
    }

    pub fn storage(&self) -> Arc<Storage> {
        self.storage.clone()
    }

    pub fn get_or_create(
        &mut self,
        name: &str,
        rows: u16,
        cols: u16,
    ) -> Result<Arc<Mutex<Session>>> {
        if let Some(s) = self.sessions.get(name) {
            return Ok(s.clone());
        }

        // The supervisor's receiver exists before any pane does, so a pane
        // that dies while the session is still being built is not missed.
        let (events_tx, sup_rx) = broadcast::channel::<SessionEvent>(SESSION_EVENT_CAPACITY);
        let saved = self.storage.load_layout(name).ok().flatten();

        let session = if let Some(saved) = saved {
            self.recreate_from_saved(name, &saved, rows, cols, events_tx.clone())?
        } else {
            self.create_fresh(name, rows, cols, SpawnOpts::default(), events_tx.clone())?
        };
        Ok(self.install_session(session, sup_rx))
    }

    /// A live session `name`, brought up from disk if it is saved there.
    /// `None` when there is no such session at all.
    pub fn get_existing(
        &mut self,
        name: &str,
        rows: u16,
        cols: u16,
    ) -> Result<Option<Arc<Mutex<Session>>>> {
        let known = self.sessions.contains_key(name)
            || self.storage.load_layout(name).ok().flatten().is_some();
        if !known {
            return Ok(None);
        }
        self.get_or_create(name, rows, cols).map(Some)
    }

    /// A new session `name` whose one shell starts in `cwd`.
    pub fn create_in(
        &mut self,
        name: &str,
        rows: u16,
        cols: u16,
        cwd: Option<std::path::PathBuf>,
    ) -> Result<Arc<Mutex<Session>>> {
        self.create_with(
            name,
            rows,
            cols,
            SpawnOpts {
                cwd,
                ..Default::default()
            },
        )
    }

    /// A new session `name` whose one pane runs what `first` says.
    pub fn create_with(
        &mut self,
        name: &str,
        rows: u16,
        cols: u16,
        first: SpawnOpts<'_>,
    ) -> Result<Arc<Mutex<Session>>> {
        let (events_tx, sup_rx) = broadcast::channel::<SessionEvent>(SESSION_EVENT_CAPACITY);
        let session = self.create_fresh(name, rows, cols, first, events_tx)?;
        Ok(self.install_session(session, sup_rx))
    }

    /// Persist a newly built session, register it, and start its
    /// supervisor and periodic flush.
    fn install_session(
        &mut self,
        session: Session,
        sup_rx: broadcast::Receiver<SessionEvent>,
    ) -> Arc<Mutex<Session>> {
        // Persist the initial layout so a daemon restart can find this session.
        persist(&self.storage, &session);

        let name = session.name.clone();
        let arc = Arc::new(Mutex::new(session));
        self.sessions.insert(name, arc.clone());

        // Supervisor: listens for PaneExit and closes the pane in the tree.
        let supervisor_arc = arc.clone();
        let storage = self.storage.clone();
        tokio::spawn(supervisor(
            supervisor_arc,
            self.me.clone(),
            storage,
            self.notices.clone(),
            sup_rx,
        ));

        // Periodic scrollback flush so reattach after a daemon crash sees recent
        // output, not just state from the last layout mutation.
        let flush_arc = arc.clone();
        let flush_storage = self.storage.clone();
        tokio::spawn(periodic_flush(
            flush_arc,
            flush_storage,
            self.notices.clone(),
        ));

        arc
    }

    fn create_fresh(
        &self,
        name: &str,
        rows: u16,
        cols: u16,
        first: SpawnOpts<'_>,
        events_tx: broadcast::Sender<SessionEvent>,
    ) -> Result<Session> {
        let pane_id = self.alloc_pane_id();
        let pane = Pane::spawn_with(pane_id, rows, cols, events_tx.clone(), first)?;
        let mut panes = HashMap::new();
        panes.insert(pane_id, Arc::new(pane));
        // Locked, "nothing saved" only means nothing could be read.
        let locked = !self.storage.is_open();
        Ok(Session {
            name: name.to_string(),
            windows: vec![Window::new("1".into(), pane_id)],
            active: 0,
            panes,
            cols,
            rows,
            events_tx,
            pane_names: HashMap::new(),
            deleted: false,
            client_sizes: HashMap::new(),
            client_focus: HashMap::new(),
            last_used: 0,
            layout_pending: locked,
            created_locked: locked,
            returns: HashMap::new(),
        })
    }

    fn recreate_from_saved(
        &self,
        name: &str,
        saved: &LayoutSnapshot,
        rows: u16,
        cols: u16,
        events_tx: broadcast::Sender<SessionEvent>,
    ) -> Result<Session> {
        // Storage always hands us at least one window (older shapes are
        // wrapped on decode).
        let Respawned {
            mut panes,
            mut windows,
            pane_names,
        } = respawn_saved(&self.storage, name, saved, rows, cols, &events_tx, || {
            self.alloc_pane_id()
        })?;
        if windows.is_empty() {
            let pane_id = self.alloc_pane_id();
            let pane = Pane::spawn(pane_id, rows, cols, events_tx.clone())?;
            panes.insert(pane_id, Arc::new(pane));
            windows.push(Window::new("1".into(), pane_id));
        }
        let active = saved.active.min(windows.len() - 1);
        Ok(Session {
            name: name.to_string(),
            windows,
            active,
            panes,
            cols,
            rows,
            events_tx,
            pane_names,
            deleted: false,
            client_sizes: HashMap::new(),
            client_focus: HashMap::new(),
            last_used: 0,
            layout_pending: false,
            created_locked: false,
            returns: HashMap::new(),
        })
    }

    /// A saved layout's windows, with every pane id passed through
    /// `mapping`: fresh ids for a restore, the identity for a hot-swap.
    /// Windows from a saved layout, with the tiling default applied
    /// once: a layout saved before dwm tiling was the default (protocol
    /// 16) comes up with every free-tiled tab in master shape, as a tab
    /// made today would, when `[layout] tiling = "master"`. A layout a
    /// current daemon saved keeps each tab as it was — a tab with the
    /// tiling turned off was turned off on purpose, and the stamp is
    /// what tells the two apart.
    fn rebuild_windows(
        saved: &LayoutSnapshot,
        saved_trees: &[PaneTree],
        mapping: &HashMap<PaneId, PaneId>,
        defaults: &ply_config::Layout,
    ) -> Vec<Window> {
        let adopt_default = saved.protocol < 16 && defaults.tiling == ply_config::Tiling::Master;
        saved
            .windows
            .iter()
            .zip(saved_trees.iter())
            .map(|(w, tree)| {
                let (master, masters) = if adopt_default && !w.master {
                    (true, defaults.masters.max(1))
                } else {
                    (w.master, w.masters.max(1))
                };
                let new_tree = remap_tree(tree, mapping);
                let ls = leaves(&new_tree);
                let focused = mapping
                    .get(&w.focused)
                    .copied()
                    .filter(|f| ls.contains(f))
                    .or_else(|| ls.first().copied())
                    .expect("window has at least one pane");
                let floating: Vec<FloatPane> = w
                    .floating
                    .iter()
                    .filter_map(|f| {
                        mapping.get(&f.pane).map(|id| FloatPane {
                            pane: *id,
                            rect: Rect::new(f.x, f.y, f.w, f.h),
                        })
                    })
                    .collect();
                let focused = mapping
                    .get(&w.focused)
                    .copied()
                    .filter(|f| floating.iter().any(|fl| fl.pane == *f))
                    .unwrap_or(focused);
                Window {
                    name: w.name.clone(),
                    tree: new_tree,
                    focused,
                    zoomed: None,
                    sync: w.sync,
                    floating,
                    floating_visible: w.floating_visible,
                    preset: None,
                    master,
                    masters,
                }
            })
            .collect()
    }

    /// The startup half of a hot-swap: rebuild every session the previous
    /// image had live, from its layout in redb and the panes in the
    /// manifest. Pane ids are kept, so a client that reconnects finds the
    /// same panes it had replicas of. Returns (panes adopted, sessions).
    ///
    /// Panes are matched to layouts through one pool for the whole
    /// manifest, not per session: redb is the source of truth for where a
    /// pane lives, and a pane moved between sessions while the manifest
    /// was being gathered is wherever the last save put it. A pane in a
    /// layout but not in the manifest gets a fresh shell, as a restore
    /// would; a pane in the manifest but in no layout (a save that failed)
    /// gets a tab of its own rather than being dropped with its process.
    pub fn adopt_from_manifest(&mut self, m: Manifest) -> (usize, usize) {
        self.image.adopted_from = Some(m.version.clone());
        let mut pool: HashMap<PaneId, (String, HandoffPane)> = HashMap::new();
        let mut fds = std::collections::HashSet::new();
        let mut names: Vec<String> = Vec::new();
        let mut handed: HashMap<String, LayoutSnapshot> = HashMap::new();
        let mut max_id = m.next_pane_id;
        for Framed(sess) in m.sessions {
            if !names.contains(&sess.name) {
                names.push(sess.name.clone());
            }
            // The layout as it was at the swap (3.0.3 on). It is what the
            // old image had live, so it wins over the state's copy, and it
            // is there even when this image can't open the state.
            if !sess.layout.is_empty() {
                match crate::storage::decode_layout(&sess.layout) {
                    Ok(l) => {
                        handed.insert(sess.name.clone(), l);
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, name = %sess.name, "handed layout unreadable")
                    }
                }
            }
            for Framed(p) in sess.panes {
                // One fd must never back two panes: both would close it.
                if !fds.insert(p.master_fd) || pool.contains_key(&PaneId(p.id)) {
                    tracing::warn!(pane = p.id, fd = p.master_fd, "duplicate pane in manifest");
                    continue;
                }
                max_id = max_id.max(p.id + 1);
                pool.insert(PaneId(p.id), (sess.name.clone(), p));
            }
        }
        let layouts: Vec<(String, Option<LayoutSnapshot>)> = names
            .into_iter()
            .map(|n| {
                let l = handed
                    .remove(&n)
                    .or_else(|| self.storage.load_layout(&n).ok().flatten());
                (n, l)
            })
            .collect();
        let layout_ids = |l: &LayoutSnapshot| -> Vec<PaneId> {
            let mut ids: Vec<PaneId> = Vec::new();
            for w in &l.windows {
                let tree = ply_mux::from_wire(&w.tree);
                for id in leaves(&tree)
                    .into_iter()
                    .chain(w.floating.iter().map(|f| f.pane))
                {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            ids
        };
        let claimed: std::collections::HashSet<PaneId> = layouts
            .iter()
            .filter_map(|(_, l)| l.as_ref())
            .flat_map(layout_ids)
            .collect();
        for id in &claimed {
            max_id = max_id.max(id.0 + 1);
        }
        self.next_pane.fetch_max(max_id, Ordering::SeqCst);

        let mut adopted = 0;
        let mut sessions = 0;
        for (name, saved) in layouts {
            let (events_tx, sup_rx) = broadcast::channel::<SessionEvent>(SESSION_EVENT_CAPACITY);
            let mut panes: HashMap<PaneId, Arc<Pane>> = HashMap::new();
            let notices = self.notices.clone();
            let mut take = |id: PaneId, entry: &HandoffPane, panes: &mut HashMap<_, _>| {
                match Pane::adopt(id, events_tx.clone(), entry) {
                    Ok(p) => {
                        adopted += 1;
                        panes.insert(id, Arc::new(p));
                        // Its mark, as the old image had it: a finished
                        // build stays marked across the swap.
                        if let Some(m) = crate::notices::mark_from_byte(entry.mark) {
                            notices.set_mark(id, m);
                        }
                    }
                    Err(e) => {
                        // One bad pane must not take the session with it:
                        // announce it gone and the supervisor closes it.
                        tracing::error!(pane = %id, error = ?e, "could not adopt pane");
                        let _ = events_tx.send(SessionEvent::PaneExit(id, None));
                    }
                }
            };
            let mut windows = Vec::new();
            let (mut cols, mut rows, mut active) = (80, 24, 0);
            let mut pane_names = HashMap::new();
            if let Some(saved) = &saved {
                (cols, rows) = (saved.cols.max(1), saved.rows.max(1));
                let replays = self.storage.load_replay(&name).ok().flatten();
                for id in layout_ids(saved) {
                    if let Some((_, entry)) = pool.remove(&id) {
                        take(id, &entry, &mut panes);
                        continue;
                    }
                    tracing::warn!(pane = %id, %name, "pane missing from manifest; respawning");
                    let cwd = saved.cwds.get(&id).map(std::path::PathBuf::from);
                    let replay = replays
                        .as_ref()
                        .and_then(|r| r.panes.get(&id))
                        .map(Vec::as_slice);
                    match Pane::spawn_restored(id, rows, cols, events_tx.clone(), cwd, replay) {
                        Ok(p) => {
                            panes.insert(id, Arc::new(p));
                        }
                        Err(e) => {
                            tracing::error!(pane = %id, error = ?e, "respawn failed");
                            let _ = events_tx.send(SessionEvent::PaneExit(id, None));
                        }
                    }
                }
                let trees: Vec<PaneTree> = saved
                    .windows
                    .iter()
                    .map(|w| ply_mux::from_wire(&w.tree))
                    .collect();
                let identity: HashMap<PaneId, PaneId> =
                    layout_ids(saved).into_iter().map(|id| (id, id)).collect();
                let defaults = ply_config::load(&ply_config::default_path()).layout;
                windows = Self::rebuild_windows(saved, &trees, &identity, &defaults);
                active = saved.active;
                pane_names = saved.pane_names.clone();
            }
            let orphans: Vec<PaneId> = pool
                .iter()
                .filter(|(id, (owner, _))| *owner == name && !claimed.contains(id))
                .map(|(id, _)| *id)
                .collect();
            for id in orphans {
                let (_, entry) = pool.remove(&id).expect("listed above");
                tracing::warn!(pane = %id, %name, "pane in no saved layout; giving it a tab");
                take(id, &entry, &mut panes);
                if panes.contains_key(&id) {
                    let n = windows.len() + 1;
                    windows.push(Window::new(n.to_string(), id));
                }
            }
            if windows.is_empty() {
                // Nothing live and nothing saved: it comes back from disk
                // (or fresh) on the next attach, as any session does.
                continue;
            }
            let session = Session {
                name: name.clone(),
                active: active.min(windows.len() - 1),
                windows,
                panes,
                cols,
                rows,
                events_tx,
                pane_names,
                deleted: false,
                client_sizes: HashMap::new(),
                client_focus: HashMap::new(),
                last_used: 0,
                layout_pending: saved.is_none() && !self.storage.is_open(),
                created_locked: false,
                returns: HashMap::new(),
            };
            self.install_session(session, sup_rx);
            sessions += 1;
        }
        (adopted, sessions)
    }

    #[allow(dead_code)]
    pub fn list_in_memory(&self) -> Vec<String> {
        self.sessions.keys().cloned().collect()
    }

    /// Snapshot of `(name, Arc<Mutex<Session>>)` for every in-memory session.
    /// Each handle is independently lockable, so the caller can drop the mux
    /// lock and then walk each session in turn.
    /// Write every session's layout + replay to disk. Used right before
    /// the daemon exits on purpose (version mismatch) so the client that
    /// spawns the replacement finds everything where it was.
    pub async fn persist_all(&self) {
        for (_, s) in self.snapshot_handles() {
            let s = s.lock().await;
            persist_with_replay(&self.storage, &s);
            record_history(&self.storage, take_history(&s));
        }
    }

    pub fn snapshot_handles(&self) -> Vec<(String, Arc<Mutex<Session>>)> {
        self.sessions
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Rename a session both in-memory and in storage. Returns:
    ///   - `Ok(true)` if the rename happened
    ///   - `Err` if `new` already exists OR `old` doesn't exist anywhere
    pub async fn rename(&mut self, old: &str, new: &str) -> Result<bool> {
        if new.is_empty() {
            anyhow::bail!("new name cannot be empty");
        }
        if old == new {
            return Ok(false);
        }
        if self.sessions.contains_key(new) {
            anyhow::bail!("a session named {new:?} is already running");
        }
        // The disk's side moves with `UPDATE OR REPLACE`, which would put
        // this session over a saved one by that name; and while the state
        // is locked there is no telling whether there is one.
        if !self.storage.is_open() {
            anyhow::bail!(
                "saved sessions are locked, and one may be named {new:?}; unlock first (palette: unlock, or ply store unlock)"
            );
        }
        if self.storage.load_layout(new).ok().flatten().is_some() {
            anyhow::bail!("a saved session is named {new:?}");
        }
        // Disk side first — preserves layout/replays even if no one is attached.
        let on_disk = self.storage.rename_session(old, new)?;
        let in_mem_arc = self.sessions.remove(old);
        if let Some(arc) = in_mem_arc.as_ref() {
            {
                let mut s = arc.lock().await;
                s.name = new.to_string();
            }
            self.sessions.insert(new.to_string(), arc.clone());
        }
        let in_mem = in_mem_arc.is_some();
        if !in_mem && !on_disk {
            anyhow::bail!("no session named {old:?}");
        }
        // Persist the renamed in-memory session immediately. If it was
        // never flushed before the rename (rename_session would have
        // returned `false`), this is the first time it lands on disk.
        // Either way, we don't want to depend on the 2s periodic flush
        // surviving a kill window.
        if let Some(arc) = in_mem_arc.as_ref() {
            let s = arc.lock().await;
            if !s.layout_pending
                && let Err(e) = self.storage.save_layout(new, &s.snapshot())
            {
                tracing::warn!(error = ?e, "save session rename");
            }
        }
        Ok(true)
    }

    /// Delete a session both in-memory and on disk. Kills any live shells
    /// belonging to its panes. Returns:
    ///   - `Ok(true)` if the session existed in memory or on disk and was
    ///     removed
    ///   - `Ok(false)` if no session by that name existed anywhere
    ///   - `Err` if the on-disk delete failed (in-memory removal still happens)
    pub async fn delete(&mut self, name: &str) -> Result<bool> {
        let in_mem_arc = self.sessions.remove(name);
        // Kill the shells so PTYs close cleanly. The supervisor lets go of
        // the session once they have all exited (`forget_deleted`).
        if let Some(arc) = in_mem_arc.as_ref() {
            let mut sess = arc.lock().await;
            sess.deleted = true;
            // The commands its shells ran are history, not the session's.
            record_history(&self.storage, take_history(&sess));
            self.notices
                .clear(&sess.panes.keys().copied().collect::<Vec<_>>());
            for pane in sess.panes.values() {
                pane.kill();
            }
            // Windows on it close, as when its last shell exits: they
            // would otherwise sit on panes that are all about to die.
            let _ = sess.events_tx.send(SessionEvent::Ended);
        }
        let in_mem = in_mem_arc.is_some();
        let on_disk = self.storage.load_layout(name).ok().flatten().is_some();
        if on_disk {
            self.storage.delete_session(name)?;
        }
        // Locked, the disk can't be read or written: a session only saved
        // there is neither found nor deleted, and "no session named" would
        // be wrong.
        if !in_mem && !self.storage.is_open() {
            anyhow::bail!(
                "saved sessions are locked; unlock first to delete one (palette: unlock, or ply store unlock)"
            );
        }
        Ok(in_mem || on_disk)
    }

    /// Drop every in-memory session (killing all shells) and wipe the
    /// on-disk layouts + replay buffers. Returns the set of names
    /// we destroyed so the connection layer can decide what to do
    /// for the still-attached client.
    pub async fn clear_all(&mut self) -> Result<Vec<String>> {
        let names: Vec<String> = self.sessions.keys().cloned().collect();
        for arc in self.sessions.values() {
            let mut sess = arc.lock().await;
            sess.deleted = true;
            record_history(&self.storage, take_history(&sess));
            self.notices
                .clear(&sess.panes.keys().copied().collect::<Vec<_>>());
            for pane in sess.panes.values() {
                pane.kill();
            }
        }
        self.sessions.clear();
        self.storage.clear_all_sessions()?;
        Ok(names)
    }
}

fn remap_tree(tree: &PaneTree, mapping: &HashMap<PaneId, PaneId>) -> PaneTree {
    match tree {
        PaneTree::Leaf(id) => PaneTree::Leaf(*mapping.get(id).unwrap_or(id)),
        PaneTree::Split { dir, ratio, a, b } => PaneTree::Split {
            dir: *dir,
            ratio: *ratio,
            a: Box::new(remap_tree(a, mapping)),
            b: Box::new(remap_tree(b, mapping)),
        },
        PaneTree::Stack { panes, active } => PaneTree::Stack {
            panes: panes
                .iter()
                .map(|id| *mapping.get(id).unwrap_or(id))
                .collect(),
            active: *active,
        },
    }
}

/// Short name of `pid`'s executable (`zsh`, `nvim`).
#[cfg(target_os = "macos")]
fn proc_name(pid: libc::pid_t) -> Option<String> {
    let mut buf = [0u8; 256];
    let n =
        unsafe { libc::proc_name(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(target_os = "linux")]
fn proc_name(pid: libc::pid_t) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim_end().to_string()).filter(|c| !c.is_empty())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn proc_name(_pid: libc::pid_t) -> Option<String> {
    None
}

/// When `pid` started, in Unix seconds.
#[cfg(target_os = "macos")]
fn proc_started(pid: libc::pid_t) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is ours and `size` its exact size; the kernel writes
    // at most that much.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    (n == size && info.pbi_start_tvsec > 0).then_some(info.pbi_start_tvsec)
}

#[cfg(target_os = "linux")]
fn proc_started(pid: libc::pid_t) -> Option<u64> {
    // Field 22 of /proc/<pid>/stat is the start in clock ticks since boot;
    // the name before it (in parentheses) may hold spaces, so count from
    // its closing one.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 1..];
    let ticks: u64 = after.split_whitespace().nth(19)?.parse().ok()?;
    let btime: u64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (hz > 0).then(|| btime + ticks / hz as u64)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn proc_started(_pid: libc::pid_t) -> Option<u64> {
    None
}

/// Save the current snapshot + replay buffers to storage. Logs (doesn't fail)
/// on errors so the daemon stays up if disk is misbehaving.
/// Current working directory of `pid`.
#[cfg(target_os = "macos")]
fn proc_cwd(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        )
    };
    if n <= 0 {
        return None;
    }
    // `vip_path` is `[[c_char; 32]; 32]` = one MAXPATHLEN NUL-terminated
    // buffer split for libc's MSRV; treat it as flat bytes.
    let raw: &[u8] = unsafe {
        std::slice::from_raw_parts(
            info.pvi_cdir.vip_path.as_ptr() as *const u8,
            std::mem::size_of_val(&info.pvi_cdir.vip_path),
        )
    };
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    if end == 0 {
        return None;
    }
    Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(
        &raw[..end],
    )))
}

#[cfg(target_os = "linux")]
fn proc_cwd(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn proc_cwd(_pid: libc::pid_t) -> Option<std::path::PathBuf> {
    None
}

fn persist(storage: &Storage, session: &Session) {
    if session.deleted || session.layout_pending {
        return;
    }
    if let Err(e) = storage.save_layout(&session.name, &session.snapshot()) {
        tracing::warn!(error = ?e, name = %session.name, "save layout failed");
    }
}

/// Layout *and* every pane's scrollback. Dumping the screens costs orders
/// of magnitude more than the layout, so this is only for the paths that
/// can afford it: the clean-shutdown save and the slow tick of
/// `periodic_flush`. Layout-only `persist` stays on the hot paths.
fn persist_with_replay(storage: &Storage, session: &Session) {
    persist(storage, session);
    if session.deleted || session.layout_pending {
        return;
    }
    if let Err(e) = storage.save_replay(&session.name, &session.replay_snapshot()) {
        tracing::warn!(error = ?e, name = %session.name, "save replay failed");
    }
}

/// The commands every pane of `session` finished since the last drain,
/// oldest first, as history rows. One `Term` lock per pane, held for a
/// `mem::take`: the PTY readers never wait on more than that. Commands
/// typed with a leading space are dropped here (zsh's
/// `hist_ignore_space`), so they never reach the disk.
fn take_history(session: &Session) -> Vec<HistoryRow> {
    let mut rows: Vec<HistoryRow> = Vec::new();
    for pane in session.panes.values() {
        rows.extend(take_pane_history(&session.name, pane));
    }
    // Panes drain in map order; interleave them by when they finished.
    rows.sort_by_key(|r| r.ts);
    rows
}

fn take_pane_history(session: &str, pane: &Pane) -> Vec<HistoryRow> {
    let done = match pane.term.lock() {
        Ok(mut t) => t.take_finished_commands(),
        Err(_) => return Vec::new(),
    };
    done.into_iter()
        .filter(|c| !c.cmd.starts_with(' ') && !c.cmd.trim().is_empty())
        .map(|c| HistoryRow {
            ts: c.ts,
            session: session.to_string(),
            cwd: c.cwd,
            dest: c.dest,
            cmd: c.cmd,
            exit: c.exit,
        })
        .collect()
}

/// Write drained history, unless `[shell] history = false` (re-read here,
/// once per non-empty flush, like `[shell]` per spawn) says to drop it.
/// The cheap tier: one small transaction per tick with new commands,
/// never on the replay path and never per command.
fn record_history(storage: &Storage, rows: Vec<HistoryRow>) {
    if rows.is_empty() {
        return;
    }
    if !ply_config::load(&ply_config::default_path()).shell.history {
        return;
    }
    let started = std::time::Instant::now();
    let n = rows.len();
    match storage.append_history(&rows) {
        Ok(()) => tracing::debug!(
            rows = n,
            us = started.elapsed().as_micros() as u64,
            "history flush"
        ),
        Err(e) => tracing::warn!(error = ?e, rows = n, "history flush failed"),
    }
}

/// Write every pane's not-yet-flushed commands now, a session at a time
/// (the mux lock only to list them). A query runs this first, so the
/// command you just ran is in the picker without waiting for the tick.
pub async fn flush_history(mux: &Arc<Mutex<Mux>>) {
    let (handles, storage) = {
        let m = mux.lock().await;
        (m.snapshot_handles(), m.storage())
    };
    if !storage.is_open() {
        return;
    }
    for (_, sess) in handles {
        let rows = take_history(&*sess.lock().await);
        record_history(&storage, rows);
    }
}

/// `ClearHistory`: what is on disk and what hasn't been flushed yet.
pub async fn clear_history(mux: &Arc<Mutex<Mux>>) -> Result<()> {
    let (handles, storage) = {
        let m = mux.lock().await;
        (m.snapshot_handles(), m.storage())
    };
    for (_, sess) in handles {
        drop(take_history(&*sess.lock().await));
    }
    storage.clear_history()
}

/// Seconds between scrollback flushes, default 30. The layout is small and
/// saved every 5s; the screens are not, so they go at a slower cadence — a
/// crash costs you the last half-minute of output, never the layout. Turn
/// it down with `PLY_REPLAY_FLUSH_SECS` to trade disk writes for losing
/// less on a hard kill (`0` is treated as 1).
fn replay_flush_interval() -> std::time::Duration {
    let secs = std::env::var("PLY_REPLAY_FLUSH_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(30)
        .max(1);
    std::time::Duration::from_secs(secs)
}

/// Re-save the layout every few seconds if anything in it moved — the
/// pane cwds change as the user `cd`s around and there's no event for
/// that. Skipped when the snapshot is byte-identical so idle sessions
/// cost nothing on disk.
///
/// On its own, slower timer the panes' scrollback is written too, so a
/// daemon that dies without running its shutdown save still comes back
/// with recent output on screen instead of bare prompts. That half is
/// gated on the panes' `Term` revisions: a session nobody has typed in
/// costs one cheap comparison and no write.
async fn periodic_flush(
    session: Arc<Mutex<Session>>,
    storage: Arc<Storage>,
    notices: Arc<crate::notices::Notices>,
) {
    let mut layout_tick = tokio::time::interval(std::time::Duration::from_secs(5));
    layout_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Start one period in, not immediately: tokio's first tick fires at
    // once, and a session that has existed for zero seconds has nothing on
    // screen worth a write.
    let replay_every = replay_flush_interval();
    let mut replay_tick =
        tokio::time::interval_at(tokio::time::Instant::now() + replay_every, replay_every);
    replay_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last: Vec<u8> = Vec::new();
    let mut last_revs: HashMap<PaneId, u64> = HashMap::new();
    // Held synchronized updates past their timeout (`Pane::
    // flush_expired_sync`). Cheap: one try per pane, and a pane holding
    // nothing costs a lock and a comparison. The same tick notices a
    // busy pane going quiet (`Pane::check_quiet`): a pane with no busy
    // stretch open costs one more lock and comparison, and `[notify]`
    // is read only when some pane has one.
    let mut sync_tick = tokio::time::interval(std::time::Duration::from_millis(500));
    sync_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = sync_tick.tick() => {
                let panes: Vec<Arc<Pane>> = {
                    let s = session.lock().await;
                    if s.deleted {
                        return;
                    }
                    s.panes.values().cloned().collect()
                };
                let now = std::time::Instant::now();
                let mut cfg = None;
                for p in panes {
                    p.flush_expired_sync();
                    if p.busy() {
                        let cfg = cfg.get_or_insert_with(|| notices.config());
                        p.check_quiet(now, cfg);
                    }
                }
            }
            _ = layout_tick.tick() => {
                let (name, snap, history) = {
                    let s = session.lock().await;
                    if s.deleted {
                        return;
                    }
                    // While the state is locked the commands wait in the
                    // terms (bounded there) for it to open.
                    let history = if storage.is_open() {
                        take_history(&s)
                    } else {
                        Vec::new()
                    };
                    if s.layout_pending {
                        drop(s);
                        record_history(&storage, history);
                        continue;
                    }
                    (s.name.clone(), s.snapshot(), history)
                };
                record_history(&storage, history);
                let Ok(bytes) = postcard::to_allocvec(&snap) else {
                    continue;
                };
                if bytes == last {
                    continue;
                }
                if let Err(e) = storage.save_layout(&name, &snap) {
                    tracing::warn!(error = ?e, %name, "periodic save_layout failed");
                } else {
                    last = bytes;
                }
            }
            _ = replay_tick.tick() => {
                let (name, replay) = {
                    let s = session.lock().await;
                    if s.deleted {
                        return;
                    }
                    if s.layout_pending {
                        continue;
                    }
                    let revs = s.pane_revisions();
                    if revs == last_revs {
                        continue;
                    }
                    last_revs = revs;
                    (s.name.clone(), s.replay_snapshot())
                };
                if let Err(e) = storage.save_replay(&name, &replay) {
                    tracing::warn!(error = ?e, %name, "periodic save_replay failed");
                }
            }
        }
    }
}

/// What a pane's notice becomes (`notices::decide`): a mark when nobody
/// is looking at the pane, and a desktop notice for one window when
/// `[notify]` wants one. The config is read before the session is locked.
async fn on_notice(
    session: &Arc<Mutex<Session>>,
    notices: &crate::notices::Notices,
    pane: PaneId,
    what: crate::notices::Happened,
) {
    let cfg = notices.config();
    if !cfg.enabled {
        return;
    }
    let s = session.lock().await;
    // Gone, or moved on since (its later notices arrive on its new
    // session's bus).
    if s.window_of(pane).is_none() {
        return;
    }
    let seen = s.seen(pane, notices);
    // Any open window shows it, whichever session it is on and whether
    // or not it has the focus. With none open there is only the mark,
    // which the next window to attach is sent.
    let lead = notices.lead();
    // Asked only when a notice could go up: asking starts the clock.
    let due = !seen
        && cfg.desktop
        && lead.is_some()
        && notices.due(&what, pane, std::time::Instant::now());
    let v = crate::notices::decide(&cfg, &what, seen, due);
    if let Some(m) = v.mark {
        notices.set_mark(pane, m);
    }
    if v.desktop
        && let Some(to) = lead
        && let Some(n) = s.notice_for(pane, what.kind())
    {
        notices.desktop(to, n);
    }
}

async fn supervisor(
    session_arc: Arc<Mutex<Session>>,
    mux: std::sync::Weak<Mutex<Mux>>,
    storage: Arc<Storage>,
    notices: Arc<crate::notices::Notices>,
    mut rx: broadcast::Receiver<SessionEvent>,
) {
    loop {
        match rx.recv().await {
            Ok(SessionEvent::Notice { pane, what }) => {
                on_notice(&session_arc, &notices, pane, what).await;
            }
            // A focus, tab or zoom change can put a marked pane in front
            // of someone.
            Ok(SessionEvent::Layout) => {
                session_arc.lock().await.clear_seen(&notices);
            }
            Ok(SessionEvent::PaneExit(id, _)) => {
                notices.clear(&[id]);
                let mut s = session_arc.lock().await;
                // Its last commands go before the pane does.
                let live = match s.panes.get(&id) {
                    Some(p) => {
                        record_history(&storage, take_pane_history(&s.name, p));
                        true
                    }
                    // Closed already (a closed tab's panes), or never
                    // running (a pane a hot-swap couldn't adopt): its
                    // exit is not the session's end.
                    None => false,
                };
                let changed = s.remove_pane(id);
                if live && s.is_spent() {
                    s.deleted = true;
                    drop(s);
                    end_session(&mux, &session_arc, &storage).await;
                    return;
                }
                if forget_deleted(&mut s, &notices) {
                    return;
                }
                if !changed {
                    continue;
                }
                s.apply_layout().await;
                // Disk first: a client may act on the Layout (or the daemon may
                // die) before the commit otherwise.
                persist(&storage, &s);
                let _ = s.events_tx.send(SessionEvent::Layout);
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => break,
            Err(broadcast::error::RecvError::Lagged(_)) => {
                // We may have missed a PaneExit. Anything whose child has
                // already been reaped but is still in the tree is dead;
                // close it now rather than leave a zombie pane forever.
                let mut s = session_arc.lock().await;
                let dead: Vec<PaneId> = s
                    .panes
                    .iter()
                    .filter(|(_, p)| p.has_exited())
                    .map(|(id, _)| *id)
                    .collect();
                let mut changed = false;
                let any_dead = !dead.is_empty();
                // Their `PaneExit`s may be among what was missed: their
                // marks go here instead.
                notices.clear(&dead);
                for id in dead {
                    if let Some(p) = s.panes.get(&id) {
                        record_history(&storage, take_pane_history(&s.name, p));
                    }
                    changed |= s.remove_pane(id);
                }
                if any_dead && s.is_spent() {
                    s.deleted = true;
                    drop(s);
                    end_session(&mux, &session_arc, &storage).await;
                    return;
                }
                if forget_deleted(&mut s, &notices) {
                    return;
                }
                if changed {
                    s.apply_layout().await;
                    // Disk first: a client may act on the Layout (or the daemon may
                    // die) before the commit otherwise.
                    persist(&storage, &s);
                    let _ = s.events_tx.send(SessionEvent::Layout);
                }
            }
        }
    }
}

/// A session `delete` / `clear_all` took out of the mux, once every one
/// of its programs has exited: drop its panes (each one's pty master and
/// scrollback) and tell the supervisor to return, so the task, its
/// receiver and its hold on the session go too. `is_spent` is false for a
/// deleted session and the only tab keeps its last pane (`remove_pane`),
/// so without this the supervisor waited for good, holding all of it,
/// once per `ply delete`. A window still attached keeps only the empty
/// session until it goes. Returns whether the supervisor is done.
fn forget_deleted(s: &mut Session, notices: &crate::notices::Notices) -> bool {
    if !s.deleted || !s.panes.values().all(|p| p.has_exited()) {
        return false;
    }
    let ids: Vec<PaneId> = s.panes.keys().copied().collect();
    notices.clear(&ids);
    s.panes.clear();
    s.pane_names.clear();
    s.returns.clear();
    tracing::info!(session = %s.name, "deleted session let go");
    true
}

/// The last shell of `session` exited, and the caller has marked it
/// `deleted` (so no save brings it back) and let go of it. Out of the mux
/// at once, so attaching by its name no longer finds the dead pane, and
/// its windows are told (`Ended`) and close. Off the disk only after
/// `end_grace`, and only if plyd isn't stopping by then
/// (`may_forget_ended`): at a logout or a reboot the shells can die a
/// moment before plyd is told to stop, and deleting then would lose every
/// saved session. A plyd killed outright meanwhile leaves it on disk,
/// restorable, which is the safe way to be wrong.
///
/// Never off the disk when it ends while the state is locked, or while its
/// saved layout was never read (`layout_pending`): what is saved under
/// that name is not this session, or not all of it, and an unlock inside
/// the grace would otherwise let the delete land on it. Decided now, at
/// the end, not when the grace is up.
///
/// In phases, per the lock order: the mux alone, then the session alone.
async fn end_session(
    mux: &std::sync::Weak<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
) {
    let mut ended = None;
    if let Some(mux) = mux.upgrade() {
        let mut m = mux.lock().await;
        // By identity, not name: a rename may have moved it meanwhile, and
        // a `ply delete` taken it out already (and off the disk).
        let name = m
            .sessions
            .iter()
            .find(|(_, s)| Arc::ptr_eq(s, session))
            .map(|(n, _)| n.clone());
        if let Some(name) = name {
            m.sessions.remove(&name);
            ended = Some((Arc::downgrade(&mux), name));
        }
    }
    let saved_unread = {
        let s = session.lock().await;
        tracing::info!(session = %s.name, "last shell exited; session ended");
        let _ = s.events_tx.send(SessionEvent::Ended);
        s.layout_pending || !storage.is_open()
    };
    let Some((mux, name)) = ended else {
        return;
    };
    if saved_unread {
        tracing::info!(%name, "ended while the state is locked: what is saved under its name stays");
        return;
    }
    let storage = storage.clone();
    tokio::spawn(async move {
        tokio::time::sleep(end_grace()).await;
        let Some(mux) = mux.upgrade() else {
            return;
        };
        // Under the mux lock, as `delete` does: an attach by this name
        // either brought it back already (and keeps it) or finds it gone.
        let m = mux.lock().await;
        let forget = may_forget_ended(
            STOPPING.load(Ordering::Acquire),
            SWAPPING.load(Ordering::Acquire),
            m.sessions.contains_key(&name),
        );
        if !forget {
            tracing::info!(%name, "ended session kept on disk: plyd is stopping, or it is back");
            return;
        }
        if let Err(e) = storage.delete_session(&name) {
            tracing::warn!(error = ?e, %name, "ended session: delete from disk failed");
        }
    });
}

/// Replace this process's code with the plyd at `path`, in place: same
/// pid, same PTY masters, same children, same listening socket. Shells
/// never notice. Only returns on failure, and by then everything it did
/// is undone and the daemon keeps serving.
///
/// In phases, per the lock rules: the mux lock only to copy out handles,
/// one session lock at a time to persist it and collect its panes, and
/// no async lock at all from the moment the screens are dumped to the
/// exec (`freeze_and_exec`).
pub async fn hot_swap(
    mux: &Arc<Mutex<Mux>>,
    path: &std::path::Path,
) -> Result<std::convert::Infallible> {
    if SWAPPING.swap(true, Ordering::AcqRel) {
        return Err(SwapInProgress.into());
    }
    let err = match hot_swap_inner(mux, path).await {
        Ok(never) => match never {},
        Err(e) => e,
    };
    SWAPPING.store(false, Ordering::Release);
    tracing::error!(error = ?err, ?path, "hot-swap failed; still serving on this build");
    crate::handoff::write_status(&format!("failed {err:#}"));
    Err(err)
}

async fn hot_swap_inner(
    mux: &Arc<Mutex<Mux>>,
    path: &std::path::Path,
) -> Result<std::convert::Infallible> {
    tracing::info!(?path, "hot-swap: checking the new build");
    let p = path.to_path_buf();
    let takes_key = tokio::task::spawn_blocking(move || preflight(&p))
        .await
        .context("preflight task")??;

    let (handles, storage, image) = {
        let m = mux.lock().await;
        (m.snapshot_handles(), m.storage(), m.image())
    };
    let listen_fd = image
        .listen_fd
        .context("no listening socket to hand over")?;

    let mut gathered: Vec<Gathered> = Vec::new();
    for (name, sess) in handles {
        let s = sess.lock().await;
        if s.deleted {
            continue;
        }
        // Layout and replay first: if anything goes wrong past the exec, a
        // cold restart still has the screens.
        persist_with_replay(&storage, &s);
        // The commands not flushed yet live in the terms, which the next
        // image rebuilds from a screen dump: write them now.
        record_history(&storage, take_history(&s));
        // And the layout itself goes in the manifest, so the new image
        // rebuilds every tab and split even when it can't open the state.
        // Not a stopgap one: that session's real layout is on disk.
        let layout = if s.layout_pending {
            Vec::new()
        } else {
            postcard::to_allocvec(&s.snapshot()).unwrap_or_default()
        };
        let mut panes = Vec::with_capacity(s.panes.len());
        for pane in s.panes.values() {
            match pane.handoff_handles().await {
                Some((fd, pid)) => panes.push(Handed {
                    pane: pane.clone(),
                    fd,
                    pid,
                }),
                None => tracing::warn!(pane = %pane.id, "pane has no master fd; not handed over"),
            }
        }
        gathered.push(Gathered {
            name,
            layout,
            panes,
        });
    }
    let (next_pane_id, notices) = {
        let m = mux.lock().await;
        (m.next_pane.load(Ordering::SeqCst), m.notices())
    };
    let manifest_path = crate::handoff::path()?;
    // Holding the `Arc<Pane>`s keeps every master fd open until the exec,
    // whatever closes in the meantime: a number in the manifest must not
    // be reused by something else.
    // Only to a build that says it reads `--key-fd`: one that doesn't
    // would leave the key in a pipe every shell it starts inherits.
    let key = if takes_key { storage.key() } else { None };
    Err(freeze_and_exec(
        path,
        &manifest_path,
        listen_fd,
        next_pane_id,
        &gathered,
        &notices,
        key,
    ))
}

/// `hot_swap` was asked again while one is under way. Not a failure of
/// the swap: the caller should get out of its way, not fall back to
/// anything (least of all an exit).
#[derive(Debug)]
pub struct SwapInProgress;

impl std::fmt::Display for SwapInProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a swap is already in progress")
    }
}

impl std::error::Error for SwapInProgress {}

/// A session on its way across the exec.
struct Gathered {
    name: String,
    layout: Vec<u8>,
    panes: Vec<Handed>,
}

/// A pane on its way across the exec: its master fd and child pid, and
/// the pane itself, held so the fd stays open until the exec.
struct Handed {
    pane: Arc<Pane>,
    fd: i32,
    pid: i32,
}

/// Run `<path> --version` and insist on a plyd that understands this
/// manifest format. A truncated file, a foreign one, or a plyd from
/// before hot-swap (which would ignore `--adopt`, find the socket in use
/// and exit — taking every shell with it) is refused here, while nothing
/// has been touched yet. Returns whether it takes the state key across
/// the exec (`keyfd 1`).
fn preflight(path: &std::path::Path) -> Result<bool> {
    use std::io::Read;
    let mut child = std::process::Command::new(path)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("run {path:?} --version"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("{path:?} --version did not finish in 5s");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_string(&mut out);
    }
    if !status.success() {
        anyhow::bail!("{path:?} --version failed ({status})");
    }
    if !out.starts_with("plyd ") {
        anyhow::bail!("{path:?} is not plyd (--version said {:?})", out.trim());
    }
    let want = format!("handoff {}", crate::handoff::HANDOFF_FORMAT);
    if !out.lines().any(|l| l.trim() == want) {
        anyhow::bail!(
            "{path:?} ({}) can't adopt running panes; use `restart now`",
            out.lines().next().unwrap_or("").trim()
        );
    }
    Ok(out.lines().any(|l| l.trim() == "keyfd 1"))
}

/// The point of no return, synchronous on purpose. Every pane's term is
/// locked for the rest of the swap, so each reader thread stops before
/// feeding its next chunk: what the dump doesn't include stays in the
/// kernel's PTY buffer for the new image to read — except one chunk per
/// pane already read and not yet fed, the microsecond gap the program's
/// next repaint heals. Returns only on failure, after undoing it all.
fn freeze_and_exec(
    path: &std::path::Path,
    manifest_path: &std::path::Path,
    listen_fd: std::os::fd::RawFd,
    next_pane_id: u64,
    gathered: &[Gathered],
    notices: &crate::notices::Notices,
    key: Option<crate::keystore::Key>,
) -> anyhow::Error {
    use std::os::unix::ffi::OsStrExt;

    let mut guards = Vec::new();
    let mut sessions = Vec::with_capacity(gathered.len());
    for Gathered {
        name,
        layout,
        panes,
    } in gathered
    {
        let mut entries = Vec::with_capacity(panes.len());
        for Handed { pane, fd, pid } in panes {
            let t = match pane.term.lock() {
                Ok(t) => t,
                Err(p) => p.into_inner(),
            };
            let (rows, cols) = t.size();
            let (running_ms, running_cmd) =
                t.running_command().map_or((0, String::new()), |(ms, cmd)| {
                    (ms, cmd.unwrap_or_default().to_string())
                });
            entries.push(Framed(HandoffPane {
                id: pane.id.0,
                master_fd: *fd,
                child_pid: *pid,
                rows,
                cols,
                screen: t.dump_state(),
                seq: pane.seq.load(Ordering::Acquire),
                running_ms,
                running_cmd,
                mark: crate::notices::mark_to_byte(notices.mark_of(pane.id)),
            }));
            guards.push(t);
        }
        sessions.push(Framed(HandoffSession {
            name: name.clone(),
            panes: entries,
            layout: layout.clone(),
        }));
    }
    let fds: Vec<i32> = gathered
        .iter()
        .flat_map(|g| g.panes.iter().map(|h| h.fd))
        .chain(std::iter::once(listen_fd))
        .collect();
    let pane_count = fds.len() - 1;
    let manifest = Manifest {
        version: env!("CARGO_PKG_VERSION").into(),
        listen_fd,
        next_pane_id,
        sessions,
    };
    if let Err(e) = crate::handoff::write(manifest_path, &manifest) {
        return e.context("write handoff manifest");
    }
    let undo = |cleared: &[i32]| {
        for fd in cleared {
            let _ = crate::pty_adopt::set_cloexec(*fd);
        }
        let _ = std::fs::remove_file(manifest_path);
    };
    // Only the PTY masters and the listener (and the key pipe, below):
    // every other fd (the state db, client sockets, the runtime's kqueue)
    // closes at the exec, as it must.
    for (i, fd) in fds.iter().enumerate() {
        if let Err(e) = crate::pty_adopt::clear_cloexec(*fd) {
            undo(&fds[..i]);
            return anyhow::Error::from(e).context(format!("clear FD_CLOEXEC on fd {fd}"));
        }
    }
    // The state key, for the new image to open the state without the
    // keychain: 32 bytes in a pipe whose read end alone crosses the exec.
    // Never a file, never argv (only the fd number is there). Losing it is
    // not a failure: the new image then asks the keychain as at any start.
    let key_fd = key.and_then(|k| key_pipe(&k).ok());
    let cstr = |b: &[u8]| std::ffi::CString::new(b).map_err(anyhow::Error::from);
    let mut argv = match (
        cstr(path.as_os_str().as_bytes()),
        cstr(b"--adopt"),
        cstr(manifest_path.as_os_str().as_bytes()),
    ) {
        (Ok(a), Ok(b), Ok(c)) => vec![a, b, c],
        _ => {
            undo(&fds);
            if let Some(fd) = key_fd {
                unsafe { libc::close(fd) };
            }
            return anyhow::anyhow!("exec path contains a NUL byte");
        }
    };
    if let Some(fd) = key_fd {
        argv.push(std::ffi::CString::new("--key-fd").expect("no NUL"));
        argv.push(std::ffi::CString::new(fd.to_string()).expect("no NUL"));
    }
    let mut argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    // Block the signals plyd handles across the exec. Their handlers do not
    // survive it, and until the new image installs its own a SIGTERM (or
    // the installer's next SIGUSR1) would take the default action — kill
    // the daemon and every shell. The mask does survive exec, so they wait
    // as pending until the new image has handlers and unblocks them.
    // `Command::exec` would reset the mask; hence a bare `execv`.
    let old_mask = block_lifecycle_signals();
    tracing::info!(?path, panes = pane_count, "hot-swap: exec");
    unsafe { libc::execv(argv_ptrs[0], argv_ptrs.as_ptr()) };
    let e = std::io::Error::last_os_error();
    restore_signal_mask(&old_mask);
    undo(&fds);
    if let Some(fd) = key_fd {
        unsafe { libc::close(fd) };
    }
    drop(guards);
    anyhow::Error::from(e).context(format!("execv {path:?}"))
}

/// A pipe holding `key`, its write end closed and its read end left open
/// across exec. The 32 bytes fit the pipe buffer, so the write never
/// blocks.
fn key_pipe(key: &crate::keystore::Key) -> std::io::Result<i32> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let [r, w] = fds;
    let wrote = unsafe { libc::write(w, key.0.as_ptr() as *const libc::c_void, key.0.len()) };
    unsafe { libc::close(w) };
    if wrote != key.0.len() as isize {
        unsafe { libc::close(r) };
        return Err(std::io::Error::other("short write to the key pipe"));
    }
    if let Err(e) = crate::pty_adopt::clear_cloexec(r) {
        unsafe { libc::close(r) };
        return Err(e);
    }
    Ok(r)
}

/// The signals plyd installs handlers for: SIGTERM, SIGINT, SIGUSR1.
pub fn lifecycle_sigset() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        set
    }
}

fn block_lifecycle_signals() -> libc::sigset_t {
    let set = lifecycle_sigset();
    unsafe {
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
        old
    }
}

fn restore_signal_mask(old: &libc::sigset_t) {
    unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, old, std::ptr::null_mut());
    }
}

pub async fn split_pane(
    mux: &Arc<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    from: PaneId,
    dir: SplitDir,
    cmd: Option<Vec<String>>,
    env: Vec<(String, String)>,
    conn: u64,
) -> Result<PaneId> {
    let (new_id, storage) = {
        let m = mux.lock().await;
        (m.alloc_pane_id(), m.storage())
    };
    let events_tx = {
        let s = session.lock().await;
        s.events_tx.clone()
    };
    let (rows, cols, cwd) = {
        let s = session.lock().await;
        let cwd = s.panes.get(&from).and_then(|p| p.cwd());
        (s.rows, s.cols, cwd)
    };
    let pane = Pane::spawn_with(
        new_id,
        rows,
        cols,
        events_tx,
        SpawnOpts {
            argv_override: cmd,
            extra_env: &env,
            cwd,
            ..Default::default()
        },
    )?;
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(from) else {
        anyhow::bail!("split: pane {from} not found");
    };
    if s.windows[wi].is_floating(from) {
        // Splitting from a float cascades another float instead.
        let rect = s.windows[wi].next_float_rect(s.rect());
        s.windows[wi]
            .floating
            .push(FloatPane { pane: new_id, rect });
        s.windows[wi].floating_visible = true;
    } else if !s.windows[wi].place(from, new_id, dir) {
        anyhow::bail!("split: pane {from} not found");
    }
    s.panes.insert(new_id, Arc::new(pane));
    s.windows[wi].zoomed = None;
    s.set_focus(conn, new_id);
    s.apply_layout().await;
    // Disk first: a client may act on the Layout (or the daemon may
    // die) before the commit otherwise.
    persist(&storage, &s);
    let _ = s.events_tx.send(SessionEvent::Layout);
    Ok(new_id)
}

pub async fn close_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
) -> Result<()> {
    let kill_target = {
        let s = session.lock().await;
        s.panes.get(&pane).cloned()
    };
    // Killing the child triggers the reader to EOF; the supervisor handles
    // tree-close + layout broadcast on the resulting PaneExit. We don't mutate
    // the tree here, so requests are idempotent.
    if let Some(p) = kill_target {
        p.kill();
    } else {
        tracing::debug!(?pane, "close: pane not found");
    }
    let _ = storage;
    Ok(())
}

pub async fn focus_pane(session: &Arc<Mutex<Session>>, pane: PaneId, conn: u64) -> Result<()> {
    let mut s = session.lock().await;
    if s.set_focus(conn, pane) {
        let _ = s.events_tx.send(SessionEvent::Layout);
    }
    Ok(())
}

pub async fn focus_move(
    session: &Arc<Mutex<Session>>,
    dir: ply_protocol::FocusMove,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let mux_dir = match dir {
        ply_protocol::FocusMove::Left => ply_mux::FocusDir::Left,
        ply_protocol::FocusMove::Right => ply_mux::FocusDir::Right,
        ply_protocol::FocusMove::Up => ply_mux::FocusDir::Up,
        ply_protocol::FocusMove::Down => ply_mux::FocusDir::Down,
    };
    let rect = s.rect();
    let focused = s.focused_for(conn);
    let w = s.win_for(conn);
    // Up / down inside a stack walks the stack before leaving it.
    if !w.is_floating(focused)
        && let Some((panes, active)) = w.tree.stack_of(focused)
    {
        let next = match mux_dir {
            ply_mux::FocusDir::Up if active > 0 => Some(panes[active - 1]),
            ply_mux::FocusDir::Down if active + 1 < panes.len() => Some(panes[active + 1]),
            _ => None,
        };
        if let Some(next) = next {
            s.set_focus(conn, next);
            s.apply_layout().await;
            let _ = s.events_tx.send(SessionEvent::Layout);
            return Ok(());
        }
    }
    // In the floating layer, move among floats; otherwise among tiles.
    let candidates: Vec<(PaneId, Rect)> = if w.floating_visible && w.is_floating(focused) {
        w.effective_layout(rect)
            .into_iter()
            .filter(|(id, _)| w.is_floating(*id))
            .collect()
    } else {
        w.tiled_layout(rect)
    };
    if let Some(next) = ply_mux::neighbor_in(&candidates, focused, mux_dir) {
        s.set_focus(conn, next);
        let _ = s.events_tx.send(SessionEvent::Layout);
    }
    Ok(())
}

/// Toggle: split a stacked pane back out, or stack a plain pane with
/// its sibling.
pub async fn stack_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        anyhow::bail!("no such pane: {pane}");
    };
    if s.windows[wi].is_floating(pane) {
        anyhow::bail!("floating panes can't be stacked");
    }
    let rect = s.rect();
    let tree = &mut s.windows[wi].tree;
    let stacked = tree.stack_of(pane).is_some();
    let ok = if stacked {
        // Where the stack sits decides which way it splits out.
        let slot = tree
            .layout(rect)
            .into_iter()
            .find(|(id, _)| *id == pane)
            .map(|(_, r)| r)
            .unwrap_or(rect);
        tree.unstack(pane, slot)
    } else {
        tree.stack_with_sibling(pane)
    };
    if !ok {
        anyhow::bail!(if stacked {
            "pane is not stacked"
        } else {
            "no leaf or stack next to this pane to stack with (split first)"
        });
    }
    s.windows[wi].zoomed = None;
    s.set_focus(conn, pane);
    layout_changed(&mut s, storage).await;
    Ok(())
}

/// Spawn a shell stacked on the focused pane.
pub async fn new_stacked_pane(
    mux: &Arc<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    conn: u64,
) -> Result<()> {
    let (new_id, storage) = {
        let m = mux.lock().await;
        (m.alloc_pane_id(), m.storage())
    };
    let (rows, cols, cwd, events_tx, from) = {
        let s = session.lock().await;
        let from = s.focused_for(conn);
        let cwd = s.panes.get(&from).and_then(|p| p.cwd());
        (s.rows, s.cols, cwd, s.events_tx.clone(), from)
    };
    let pane = Pane::spawn_in(new_id, rows, cols, events_tx, cwd)?;
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(from) else {
        anyhow::bail!("focused pane vanished");
    };
    if s.windows[wi].is_floating(from) {
        anyhow::bail!("floating panes can't be stacked");
    }
    if !s.windows[wi].tree.push_stacked(from, new_id) {
        anyhow::bail!("could not stack on pane {from}");
    }
    s.panes.insert(new_id, Arc::new(pane));
    s.windows[wi].zoomed = None;
    s.set_focus(conn, new_id);
    layout_changed(&mut s, &storage).await;
    Ok(())
}

/// Move within the focused pane's stack.
pub async fn stack_cycle(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    delta: i32,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let focused = s.focused_for(conn);
    let w = s.win_for(conn);
    let Some((panes, active)) = w.tree.stack_of(focused) else {
        anyhow::bail!("focused pane is not in a stack");
    };
    let n = panes.len() as i32;
    let next = panes[((active as i32 + delta).rem_euclid(n)) as usize];
    s.set_focus(conn, next);
    layout_changed(&mut s, storage).await;
    Ok(())
}

pub async fn resize_split(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    dir: SplitDir,
    delta: f32,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        return Ok(());
    };
    if s.windows[wi].tree.resize(pane, dir, delta) {
        s.apply_layout().await;
        let _ = s.events_tx.send(SessionEvent::Layout);
        persist(storage, &s);
    }
    Ok(())
}

pub async fn resize_window(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    conn: u64,
    cols: u16,
    rows: u16,
) -> Result<()> {
    let mut s = session.lock().await;
    if !s.set_client_size(conn, cols, rows) {
        // Another client is smaller; this one just learns the session size.
        let _ = s.events_tx.send(SessionEvent::Layout);
        return Ok(());
    }
    s.apply_layout().await;
    let _ = s.events_tx.send(SessionEvent::Layout);
    persist(storage, &s);
    Ok(())
}

/// A client went away (or moved to another session): drop its size and
/// let the remaining clients grow back if it was the smallest.
pub async fn detach_client(session: &Arc<Mutex<Session>>, storage: &Arc<Storage>, conn: u64) {
    let mut s = session.lock().await;
    if s.drop_client(conn) {
        s.apply_layout().await;
        let _ = s.events_tx.send(SessionEvent::Layout);
        persist(storage, &s);
    }
}

/// Broadcast the layout after a window-level change and persist it.
async fn layout_changed(s: &mut Session, storage: &Storage) {
    s.apply_layout().await;
    persist(storage, s);
    let _ = s.events_tx.send(SessionEvent::Layout);
}

/// New window with one shell, started in the focused pane's cwd.
pub async fn new_window(
    mux: &Arc<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    conn: u64,
) -> Result<()> {
    let (new_id, storage) = {
        let m = mux.lock().await;
        (m.alloc_pane_id(), m.storage())
    };
    let (rows, cols, cwd, events_tx) = {
        let s = session.lock().await;
        let cwd = s.panes.get(&s.focused_for(conn)).and_then(|p| p.cwd());
        (s.rows, s.cols, cwd, s.events_tx.clone())
    };
    let pane = Pane::spawn_in(new_id, rows, cols, events_tx, cwd)?;
    let mut s = session.lock().await;
    s.panes.insert(new_id, Arc::new(pane));
    let name = s.next_window_name();
    s.windows.push(Window::new(name, new_id));
    let last = s.windows.len() - 1;
    s.set_active(conn, last);
    layout_changed(&mut s, &storage).await;
    Ok(())
}

/// What `ply run` asked for (`ClientMsg::RunIn`).
pub struct RunSpec {
    pub session: String,
    pub create: bool,
    pub place: RunPlace,
    pub cwd: Option<std::path::PathBuf>,
    pub title: Option<String>,
    pub cmd: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// `ply run`: start `spec.cmd` in a new tab of `spec.session`, or a split
/// of its focused pane or of a named one, without a client attached. Returns the new pane
/// the tab it is in, and how many windows are attached.
///
/// The new pane takes every attached window's focus and those windows are
/// asked to come forward: the user started this to watch it. In phases,
/// per the lock rules — check everything first so a refused run leaves
/// nothing behind, resolve the session under the mux, spawn with no lock
/// held, then insert under the session lock alone.
pub async fn run_in(mux: &Arc<Mutex<Mux>>, spec: RunSpec) -> Result<(PaneId, usize, usize)> {
    if spec.cmd.first().is_none_or(|c| c.is_empty()) {
        anyhow::bail!("nothing to run");
    }
    if let Some(dir) = &spec.cwd
        && !dir.is_dir()
    {
        anyhow::bail!("no such directory: {}", dir.display());
    }
    // A named pane to split is checked before anything is made: with it
    // in `spec.session`, that session exists and `create` makes nothing.
    if let RunPlace::SplitAt { pane, name, .. } = &spec.place {
        check_split_target(mux, *pane, &spec.session, name.as_deref()).await?;
    }
    // A missing session made for a tab is made *as* that tab: the command
    // is its only pane, not a second tab beside a shell nobody asked for.
    let make_tab = matches!(spec.place, RunPlace::Tab { .. });
    let (session, storage, made) = {
        let mut m = mux.lock().await;
        let storage = m.storage();
        match m.get_existing(&spec.session, 24, 80)? {
            Some(s) => (s, storage, false),
            None if !spec.create => anyhow::bail!("no such session: {}", spec.session),
            None if make_tab => {
                let opts = SpawnOpts {
                    argv_override: Some(spec.cmd.clone()),
                    extra_env: &spec.env,
                    cwd: spec.cwd.clone(),
                    ..Default::default()
                };
                (m.create_with(&spec.session, 24, 80, opts)?, storage, true)
            }
            None => (
                m.create_in(&spec.session, 24, 80, spec.cwd.clone())?,
                storage,
                false,
            ),
        }
    };
    let (new_id, wi, mut s) = if made {
        let mut s = session.lock().await;
        // A command that died at once may have taken the session with it.
        let gone = s.deleted;
        let Some(w) = s.windows.first_mut().filter(|_| !gone) else {
            anyhow::bail!("{} exited at once", spec.cmd[0]);
        };
        if let RunPlace::Tab {
            master: Some(master),
        } = &spec.place
        {
            w.master = *master;
        }
        let first = w.focused;
        (first, 0, s)
    } else {
        place_run(mux, &session, &spec).await?
    };
    if let Some(title) = spec.title.filter(|t| !t.is_empty()) {
        s.pane_names.insert(new_id, title);
    }
    let clients: Vec<u64> = s.client_sizes.keys().copied().collect();
    let attached = clients.len();
    // A tab of its own in a session that was there (Pluck's Debug in the
    // window the user works in): when it goes, each window goes back to
    // the tab it was on, not to the one that slides into its place.
    if !made && matches!(spec.place, RunPlace::Tab { .. }) {
        let back = RunReturn {
            clients: clients.iter().map(|&c| (c, s.focused_for(c))).collect(),
            default: s.focused(),
        };
        s.returns.insert(new_id, back);
    }
    if clients.is_empty() {
        s.active = wi;
        s.windows[wi].focused = new_id;
    }
    for conn in clients {
        s.set_focus(conn, new_id);
    }
    layout_changed(&mut s, &storage).await;
    let _ = s.events_tx.send(SessionEvent::Raise);
    Ok((new_id, wi, attached))
}

/// `run_in` into a session that was already there: spawn with no lock
/// held, then put the pane in place under the session lock, which it
/// returns still held.
async fn place_run<'a>(
    mux: &Arc<Mutex<Mux>>,
    session: &'a Arc<Mutex<Session>>,
    spec: &RunSpec,
) -> Result<(PaneId, usize, tokio::sync::MutexGuard<'a, Session>)> {
    let new_id = mux.lock().await.alloc_pane_id();
    let (rows, cols, events_tx, cwd) = {
        let s = session.lock().await;
        if let RunPlace::Split(_) = spec.place
            && s.win().is_floating(s.focused())
        {
            anyhow::bail!("the focused pane is floating; run it in a tab instead");
        }
        // Without --cwd, start where the pane it goes beside is.
        let beside = match &spec.place {
            RunPlace::SplitAt { pane, .. } => *pane,
            _ => s.focused(),
        };
        let cwd = spec
            .cwd
            .clone()
            .or_else(|| s.panes.get(&beside).and_then(|p| p.cwd()));
        (s.rows, s.cols, s.events_tx.clone(), cwd)
    };
    let pane = Pane::spawn_with(
        new_id,
        rows,
        cols,
        events_tx,
        SpawnOpts {
            argv_override: Some(spec.cmd.clone()),
            extra_env: &spec.env,
            cwd,
            ..Default::default()
        },
    )?;
    let mut s = session.lock().await;
    let wi = match &spec.place {
        RunPlace::Tab { master } => {
            let name = s.next_window_name();
            let mut w = Window::new(name, new_id);
            if let Some(master) = master {
                w.master = *master;
            }
            s.windows.push(w);
            s.windows.len() - 1
        }
        RunPlace::Split(split) | RunPlace::SplitAt { split, .. } => {
            let from = match &spec.place {
                RunPlace::SplitAt { pane, .. } => *pane,
                _ => s.focused(),
            };
            let wi = s
                .window_of(from)
                .filter(|&wi| !s.windows[wi].is_floating(from));
            match wi {
                Some(wi) if s.windows[wi].place_run(from, new_id, *split) => {
                    s.windows[wi].zoomed = None;
                    wi
                }
                _ => {
                    // The pane moved, floated or closed between the check
                    // and now.
                    pane.kill();
                    match &spec.place {
                        RunPlace::SplitAt { pane, .. } => {
                            anyhow::bail!("pane {} changed; try again", pane.0)
                        }
                        _ => anyhow::bail!("the focused pane changed; try again"),
                    }
                }
            }
        }
    };
    s.panes.insert(new_id, Arc::new(pane));
    Ok((new_id, wi, s))
}

/// `ply run --at`: is `pane` one to split beside? It must exist, be in
/// `session`, carry `name` when one is given, and be tiled.
async fn check_split_target(
    mux: &Arc<Mutex<Mux>>,
    pane: PaneId,
    session: &str,
    name: Option<&str>,
) -> Result<()> {
    let sessions = mux.lock().await.snapshot_handles();
    for (sname, sess) in sessions {
        let s = sess.lock().await;
        if !s.panes.contains_key(&pane) {
            continue;
        }
        check_pane(&s, &sname, pane, Some(session), name)?;
        if s.window_of(pane)
            .is_some_and(|wi| s.windows[wi].is_floating(pane))
        {
            anyhow::bail!("pane {} is floating; split a tiled pane", pane.0);
        }
        return Ok(());
    }
    anyhow::bail!("no such pane: {}", pane.0)
}

/// `ply close-pane`: close `pane` in whichever session holds it.
/// `session` and `name`, when given, must match, or nothing is closed:
/// pane ids start over when the daemon does, so an id a launcher read
/// before a restart may now be someone else's pane.
pub async fn close_pane_by_id(
    mux: &Arc<Mutex<Mux>>,
    pane: PaneId,
    session: Option<&str>,
    name: Option<&str>,
) -> Result<()> {
    let sessions = mux.lock().await.snapshot_handles();
    for (sname, sess) in sessions {
        let s = sess.lock().await;
        let Some(p) = s.panes.get(&pane).cloned() else {
            continue;
        };
        check_pane(&s, &sname, pane, session, name)?;
        drop(s);
        p.kill();
        return Ok(());
    }
    anyhow::bail!("no such pane: {}", pane.0)
}

/// `ply focus-pane`: bring `pane` to the front of whichever session holds
/// it — its tab active, the pane focused in every window on the session,
/// and those windows raised — so a launcher can go back to a command it
/// started instead of starting it again. The same checks as
/// `close_pane_by_id`, and a mismatch changes nothing. Returns the
/// session, the pane's 0-based tab and how many windows are attached
/// (none: the caller may open one, where the pane will have the focus).
pub async fn focus_pane_by_id(
    mux: &Arc<Mutex<Mux>>,
    pane: PaneId,
    session: Option<&str>,
    name: Option<&str>,
) -> Result<(String, usize, usize)> {
    let (sessions, storage) = {
        let m = mux.lock().await;
        (m.snapshot_handles(), m.storage())
    };
    for (sname, sess) in sessions {
        let mut s = sess.lock().await;
        if !s.panes.contains_key(&pane) {
            continue;
        }
        check_pane(&s, &sname, pane, session, name)?;
        let Some(wi) = s.window_of(pane) else {
            anyhow::bail!("pane {} is in no tab", pane.0);
        };
        let clients: Vec<u64> = s.client_sizes.keys().copied().collect();
        let attached = clients.len();
        if clients.is_empty() {
            s.active = wi;
            s.windows[wi].focused = pane;
        }
        for conn in clients {
            s.set_focus(conn, pane);
        }
        layout_changed(&mut s, &storage).await;
        let _ = s.events_tx.send(SessionEvent::Raise);
        return Ok((sname, wi, attached));
    }
    anyhow::bail!("no such pane: {}", pane.0)
}

/// Is `pane`, found in session `sname`, the one the caller means? A
/// launcher names the session and the label it gave the pane, so an id
/// from before a daemon restart can't land on someone else's pane.
fn check_pane(
    s: &Session,
    sname: &str,
    pane: PaneId,
    session: Option<&str>,
    name: Option<&str>,
) -> Result<()> {
    if let Some(want) = session
        && want != sname
    {
        anyhow::bail!("pane {} is in session {sname}, not {want}", pane.0);
    }
    if let Some(want) = name {
        let has = s.pane_names.get(&pane).map_or("", String::as_str);
        if want != has {
            anyhow::bail!("pane {} is named {has:?}, not {want:?}", pane.0);
        }
    }
    Ok(())
}

/// How long `ply inspect` waits for the windows' replicas. A window
/// answers from its event loop at once; one that doesn't (asleep, gone,
/// resyncing after a lag) is reported as missing rather than waited for.
const INSPECT_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

type ReplicaLines = Vec<(String, String)>;

/// `ply inspect` requests waiting on windows' `ReplicaState`, by request.
fn replica_waiters()
-> &'static std::sync::Mutex<HashMap<u64, tokio::sync::mpsc::UnboundedSender<ReplicaLines>>> {
    static W: std::sync::OnceLock<
        std::sync::Mutex<HashMap<u64, tokio::sync::mpsc::UnboundedSender<ReplicaLines>>>,
    > = std::sync::OnceLock::new();
    W.get_or_init(Default::default)
}

/// A window's `ReplicaState`: hand it to the `inspect_pane` waiting on
/// `req`, if it still is.
pub fn replica_answered(req: u64, lines: ReplicaLines) {
    if let Ok(w) = replica_waiters().lock()
        && let Some(tx) = w.get(&req)
    {
        let _ = tx.send(lines);
    }
}

/// `ClientMsg::InspectPane`: the daemon's term state for a pane and each
/// attached window's replica of it (`Term::inspect`). Nothing is changed:
/// the term is only read, and the windows are only asked.
pub async fn inspect_pane(
    mux: &Arc<Mutex<Mux>>,
    pane: Option<PaneId>,
    session: Option<&str>,
) -> Result<ply_protocol::PaneStateReport> {
    let sessions = mux.lock().await.snapshot_handles();
    let candidates: Vec<&(String, Arc<Mutex<Session>>)> = sessions
        .iter()
        .filter(|(n, _)| session.is_none_or(|want| want == n))
        .collect();
    if candidates.is_empty() {
        match session {
            Some(want) => anyhow::bail!("no running session named {want}"),
            None => anyhow::bail!("no session is running"),
        }
    }
    if pane.is_none() && candidates.len() > 1 {
        let mut names: Vec<&str> = candidates.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_unstable();
        anyhow::bail!(
            "{} sessions are running ({}): name one with --session, or give a pane id \
             (`ply ls --json` lists them)",
            names.len(),
            names.join(", ")
        );
    }
    let mut found = None;
    for (name, sess) in candidates {
        let s = sess.lock().await;
        let id = pane.unwrap_or_else(|| s.focused());
        if let Some(p) = s.panes.get(&id) {
            found = Some((name.clone(), p.clone(), s.client_sizes.len()));
            break;
        }
    }
    let Some((name, p, windows)) = found else {
        anyhow::bail!("no such pane: {}", pane.map_or(0, |p| p.0));
    };

    static NEXT: AtomicU64 = AtomicU64::new(1);
    let req = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    if let Ok(mut w) = replica_waiters().lock() {
        w.insert(req, tx);
    }
    let asked = p.inspect_and_ask(req);
    let mut replicas = Vec::new();
    if asked.is_some() && windows > 0 {
        let deadline = tokio::time::Instant::now() + INSPECT_WAIT;
        while replicas.len() < windows {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(lines)) => replicas.push(ply_protocol::ReplicaReport {
                    window: replicas.len() as u32 + 1,
                    lines,
                }),
                _ => break,
            }
        }
    }
    if let Ok(mut w) = replica_waiters().lock() {
        w.remove(&req);
    }
    let Some((daemon, seq)) = asked else {
        anyhow::bail!("pane {}: its screen can't be read", p.id.0);
    };
    Ok(ply_protocol::PaneStateReport {
        pane: p.id,
        session: name,
        daemon,
        replicas,
        windows: windows as u32,
        output_moved: p.seq() != seq,
    })
}

/// Longest pane label kept, in chars: a label is a tab-strip word, and
/// each one is saved and sent in every layout for as long as its pane
/// lives.
pub const PANE_LABEL_MAX: usize = 256;

/// A label as `Session::label_pane` keeps it: trimmed, and cut to
/// `PANE_LABEL_MAX` chars on a char boundary.
fn pane_label(name: &str) -> &str {
    let t = name.trim();
    match t.char_indices().nth(PANE_LABEL_MAX) {
        Some((i, _)) => t[..i].trim_end(),
        None => t,
    }
}

/// How often the slow sweep runs (`sweep`). It rides the daemon's
/// existing five-minute tick, so it wakes nothing that wasn't awake.
pub const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// The slow sweep, about hourly: let go of what plyd keeps for
/// convenience and no longer uses, by its age rule, never the user's
/// content (screens, scrollback, layouts). Each pane's term
/// (`Term::sweep`: unfinished images past their time, link targets no
/// cell points at, empty buffers' room; a pane nothing was printed to
/// since costs a comparison), the notices' rate-limit stamps past their
/// limit, and marks of panes that are nowhere any more. `now` is a
/// parameter so a test can bring its own clock.
///
/// In phases, per the lock order: the mux only to copy out the handles,
/// then one session at a time only to copy out its panes, then one term
/// lock at a time.
pub async fn sweep(mux: &Arc<Mutex<Mux>>, now: std::time::Instant) {
    let (sessions, notices) = {
        let m = mux.lock().await;
        (m.snapshot_handles(), m.notices())
    };
    let mut live = std::collections::HashSet::new();
    for (_, s) in sessions {
        let panes: Vec<Arc<Pane>> = s.lock().await.panes.values().cloned().collect();
        for p in panes {
            live.insert(p.id);
            if let Ok(mut t) = p.term.lock() {
                t.sweep(now);
            }
        }
    }
    notices.sweep(now);
    notices.keep_marks_of(&live);
}

/// Live panes per session, for `StopDaemon` to refuse on. Sessions only
/// on disk have none.
pub async fn live_panes(mux: &Arc<Mutex<Mux>>) -> Vec<(String, usize)> {
    let sessions = mux.lock().await.snapshot_handles();
    let mut out = Vec::new();
    for (name, sess) in sessions {
        let n = sess.lock().await.panes.len();
        if n > 0 {
            out.push((name, n));
        }
    }
    out
}

/// At a clean stop, after the save: hang up every pane's foreground job
/// that runs in a group of its own (`Pane::hang_up_job`). The pane's own
/// process is hung up by the system when plyd exits and its pty closes,
/// but only that process; a job it started is told only when it exits.
/// `ply __keep` (what `ply run --keep` runs) catches the hangup and waits
/// for its command, which it runs as the terminal's foreground job, so
/// both outlived `ply daemon stop --force` and every restart. Signalled
/// after the save: a pane that ends now must not change what was saved.
pub async fn hang_up_jobs(mux: &Arc<Mutex<Mux>>) {
    let sessions = mux.lock().await.snapshot_handles();
    for (_, sess) in sessions {
        let s = sess.lock().await;
        for p in s.panes.values() {
            p.hang_up_job();
        }
    }
}

/// Put back the saved layout of every session adopted while the state was
/// locked (`layout_pending`), now that it can be read: the state just
/// opened (`ply store unlock` or `recover`). Every live pane keeps its
/// process; a saved pane that has gone since is left out, and a live one
/// the layout doesn't know gets a tab of its own. A session made fresh
/// while locked has no panes the layout knows; its saved tabs are
/// respawned beside its own (`put_saved_beside`). Returns how many
/// sessions got their layout back.
pub async fn relayout_pending(mux: &Arc<Mutex<Mux>>) -> usize {
    let (handles, storage) = {
        let m = mux.lock().await;
        (m.snapshot_handles(), m.storage())
    };
    if !storage.is_open() {
        return 0;
    }
    let defaults = ply_config::load(&ply_config::default_path()).layout;
    let mut restored = 0;
    for (name, sess) in handles {
        let created_locked = {
            let s = sess.lock().await;
            s.layout_pending && s.created_locked
        };
        if created_locked {
            restored += usize::from(put_saved_beside(mux, &storage, &name, &sess).await);
            continue;
        }
        let mut s = sess.lock().await;
        if !s.layout_pending || s.created_locked {
            continue;
        }
        s.layout_pending = false;
        if let Ok(Some(saved)) = storage.load_layout(&name)
            && let Some((windows, active)) = relaid(&saved, &s, &defaults)
        {
            s.windows = windows;
            s.active = active;
            for (id, label) in saved.pane_names {
                if s.panes.contains_key(&id) {
                    s.pane_names.entry(id).or_insert(label);
                }
            }
            restored += 1;
            tracing::info!(%name, "state: put the saved layout back on the adopted panes");
        }
        layout_changed(&mut s, &storage).await;
    }
    restored
}

/// A session made while the state was locked, now that it has opened: the
/// tabs saved under its name come back ahead of the ones made since, as a
/// restore brings them back (new shells in their saved cwds, their saved
/// screens), and the live tabs keep their processes and the focus. Their
/// pane ids are reserved before the session lock is taken, so the mux lock
/// is never wanted under it. Returns whether anything saved came back.
async fn put_saved_beside(
    mux: &Arc<Mutex<Mux>>,
    storage: &Storage,
    name: &str,
    sess: &Arc<Mutex<Session>>,
) -> bool {
    // Nothing writes this name while `layout_pending` holds, so what is
    // read here is still what is saved when the session lock is retaken.
    let saved = storage.load_layout(name).ok().flatten();
    let first = match &saved {
        Some(saved) => mux.lock().await.alloc_pane_ids(saved_panes(saved).len()),
        None => 0,
    };
    let mut s = sess.lock().await;
    // Another unlock got here first.
    if !(s.layout_pending && s.created_locked) {
        return false;
    }
    s.layout_pending = false;
    s.created_locked = false;
    let mut next = first;
    let respawned = saved.map(|saved| {
        respawn_saved(storage, name, &saved, s.rows, s.cols, &s.events_tx, || {
            next += 1;
            PaneId(next - 1)
        })
    });
    let mut brought: Vec<PaneId> = Vec::new();
    let back = match respawned {
        Some(Ok(r)) if !r.windows.is_empty() => {
            let live = std::mem::take(&mut s.windows);
            let ahead = r.windows.len();
            brought.extend(r.panes.keys().copied());
            s.panes.extend(r.panes);
            s.pane_names.extend(r.pane_names);
            s.windows = r.windows;
            for mut w in live {
                // "1" again beside the saved "1": numbered tabs renumber.
                // A named one made while locked under a saved tab's name
                // keeps both, the new one as "<name> 2" (3, …): two tabs
                // of one name read as one lost.
                if w.name.parse::<usize>().is_ok() {
                    w.name = s.next_window_name();
                } else if s.windows.iter().any(|o| o.name == w.name) {
                    w.name = (2..)
                        .map(|n| format!("{} {n}", w.name))
                        .find(|c| !s.windows.iter().any(|o| o.name == *c))
                        .expect("an unused name");
                }
                s.windows.push(w);
            }
            s.active += ahead;
            tracing::info!(%name, tabs = ahead, "state: put the saved tabs back beside the new ones");
            true
        }
        Some(Ok(r)) => {
            for pane in r.panes.values() {
                pane.kill();
            }
            false
        }
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), %name, "state: couldn't respawn the saved tabs");
            false
        }
        None => false,
    };
    layout_changed(&mut s, storage).await;
    // The windows already on the session know the panes only from now:
    // their screens were painted from disk before any output, so without
    // a re-render the saved tabs show a bare prompt there and their
    // scrollback only to a window that attaches later. As a moved pane's.
    for pane in brought {
        let _ = s.events_tx.send(SessionEvent::PaneAdopted(pane));
    }
    // The respawned panes have new ids: the screens saved under the old
    // ones are rewritten now, once, rather than at the next slow tick, so
    // a hard kill in between doesn't cost them their scrollback.
    if back {
        persist_with_replay(storage, &s);
    }
    back
}

/// A saved layout's panes respawned under new ids, and its windows
/// rebuilt over them.
struct Respawned {
    panes: HashMap<PaneId, Arc<Pane>>,
    windows: Vec<Window>,
    pane_names: HashMap<PaneId, String>,
}

/// Every pane of `saved`, tiled or floating, once each, in window order.
fn saved_panes(saved: &LayoutSnapshot) -> Vec<PaneId> {
    let mut seen = std::collections::HashSet::new();
    let tiled = saved
        .windows
        .iter()
        .flat_map(|w| leaves(&ply_mux::from_wire(&w.tree)));
    let floating = saved
        .windows
        .iter()
        .flat_map(|w| w.floating.iter().map(|f| f.pane));
    tiled
        .chain(floating)
        .filter(|id| seen.insert(*id))
        .collect()
}

/// Respawn every pane of every saved window in its saved cwd, with its
/// saved screen, under an id from `fresh`, and rebuild each tree over the
/// new ids.
fn respawn_saved(
    storage: &Storage,
    name: &str,
    saved: &LayoutSnapshot,
    rows: u16,
    cols: u16,
    events_tx: &broadcast::Sender<SessionEvent>,
    mut fresh: impl FnMut() -> PaneId,
) -> Result<Respawned> {
    let mut mapping: HashMap<PaneId, PaneId> = HashMap::new();
    let mut panes: HashMap<PaneId, Arc<Pane>> = HashMap::new();
    // Keyed by the *saved* pane ids, which is what we still have here.
    let replays = storage.load_replay(name).ok().flatten();
    for old_id in saved_panes(saved) {
        let new_id = fresh();
        mapping.insert(old_id, new_id);
        let cwd = saved.cwds.get(&old_id).map(std::path::PathBuf::from);
        let replay = replays
            .as_ref()
            .and_then(|r| r.panes.get(&old_id))
            .map(Vec::as_slice);
        let pane = Pane::spawn_restored(new_id, rows, cols, events_tx.clone(), cwd, replay)?;
        panes.insert(new_id, Arc::new(pane));
    }
    let saved_trees: Vec<PaneTree> = saved
        .windows
        .iter()
        .map(|w| ply_mux::from_wire(&w.tree))
        .collect();
    let defaults = ply_config::load(&ply_config::default_path()).layout;
    let windows = Mux::rebuild_windows(saved, &saved_trees, &mapping, &defaults);
    let pane_names = saved
        .pane_names
        .iter()
        .filter_map(|(old, name)| mapping.get(old).map(|new| (*new, name.clone())))
        .collect();
    Ok(Respawned {
        panes,
        windows,
        pane_names,
    })
}

/// `saved`'s windows over the panes `s` has now, plus a tab for each live
/// pane it doesn't place. `None` when it places none of them.
fn relaid(
    saved: &LayoutSnapshot,
    s: &Session,
    defaults: &ply_config::Layout,
) -> Option<(Vec<Window>, usize)> {
    let live = |id: &PaneId| s.panes.contains_key(id);
    let mut kept = saved.clone();
    kept.windows.clear();
    let mut trees = Vec::new();
    let mut placed: std::collections::HashSet<PaneId> = std::collections::HashSet::new();
    for w in &saved.windows {
        let mut tree = ply_mux::from_wire(&w.tree);
        for id in leaves(&tree) {
            if !live(&id) {
                tree.close(id);
            }
        }
        // `close` leaves the last leaf; a window down to a dead one goes.
        let ls = leaves(&tree);
        if !ls.iter().all(live) {
            continue;
        }
        placed.extend(ls);
        placed.extend(w.floating.iter().map(|f| f.pane).filter(live));
        let mut w = w.clone();
        w.tree = to_wire(&tree);
        kept.windows.push(w);
        trees.push(tree);
    }
    if kept.windows.is_empty() {
        return None;
    }
    let identity: HashMap<PaneId, PaneId> = s.panes.keys().map(|id| (*id, *id)).collect();
    let mut windows = Mux::rebuild_windows(&kept, &trees, &identity, defaults);
    let active = saved.active.min(windows.len() - 1);
    let mut orphans: Vec<PaneId> = s
        .panes
        .keys()
        .copied()
        .filter(|id| !placed.contains(id))
        .collect();
    orphans.sort();
    for id in orphans {
        // Opened while locked, in a tab that is being restored: it goes
        // back beside the pane it shares that tab with, split the way it
        // is now. Only a pane whose tab didn't exist before gets a new one.
        if let Some((beside, dir)) = live_neighbour(s, id, &placed)
            && let Some(w) = windows
                .iter_mut()
                .find(|w| leaves(&w.tree).contains(&beside))
            && w.tree.split(beside, id, dir)
        {
            placed.insert(id);
            continue;
        }
        let n = windows.len() + 1;
        windows.push(Window::new(n.to_string(), id));
    }
    Some((windows, active))
}

/// For a pane the saved layout doesn't know: a pane in the same live tab
/// that the layout does place (the one it was split from when it can be
/// told, else the nearest before it), and the direction of that split.
fn live_neighbour(
    s: &Session,
    id: PaneId,
    placed: &std::collections::HashSet<PaneId>,
) -> Option<(PaneId, SplitDir)> {
    let w = s.windows.iter().find(|w| leaves(&w.tree).contains(&id))?;
    let order = leaves(&w.tree);
    let at = order.iter().position(|p| *p == id)?;
    let beside = order[..at]
        .iter()
        .rev()
        .chain(order[at + 1..].iter())
        .find(|p| placed.contains(p))
        .copied()?;
    Some((
        beside,
        split_dir_of(&w.tree, id).unwrap_or(SplitDir::Vertical),
    ))
}

/// The direction of the split that holds `id` directly, if any.
fn split_dir_of(tree: &PaneTree, id: PaneId) -> Option<SplitDir> {
    match tree {
        PaneTree::Split { dir, a, b, .. } => {
            let direct = |t: &PaneTree| matches!(t, PaneTree::Leaf(l) if *l == id);
            if direct(a) || direct(b) {
                Some(*dir)
            } else {
                split_dir_of(a, id).or_else(|| split_dir_of(b, id))
            }
        }
        _ => None,
    }
}

/// Move a live pane into `window` of `to_name` — another tab of the same
/// session, or a tab of a different one — with its process still running.
///
/// A pane's PTY lives in `Session::panes`, independent of which window's
/// tree points at it, so the move is bookkeeping plus one retarget: the
/// reader thread publishes through a handle, and swapping it is what makes
/// the output follow the pane to its new session's clients.
///
/// Lock discipline: mux and session locks are never held at the same
/// time. `close_window` takes a session then the mux; a handler that took
/// the mux and then a session would deadlock the daemon against it. So
/// this runs in phases — validate under the source, resolve the target
/// under the mux, then move under one session lock at a time.
pub async fn move_pane_to(
    mux: &Arc<Mutex<Mux>>,
    from: &Arc<Mutex<Session>>,
    pane: PaneId,
    to_name: &str,
    window: usize,
) -> Result<()> {
    // 1. Validate first, so a refused move creates nothing.
    let (from_name, from_tx, rows, cols, src_wi) = {
        let s = from.lock().await;
        s.check_detachable(pane)?;
        let src_wi = s.window_of(pane).expect("checked above");
        if s.name == to_name && src_wi == window.min(s.windows.len().saturating_sub(1)) {
            anyhow::bail!("pane is already in that tab");
        }
        (s.name.clone(), s.events_tx.clone(), s.rows, s.cols, src_wi)
    };
    let same_session = from_name == to_name;

    // 2. The target may only exist on disk; bring it up so there is
    //    something to move into. Sized from the source; the target's own
    //    clients correct that on their next resize.
    let (to, storage) = {
        let mut m = mux.lock().await;
        (m.get_or_create(to_name, rows, cols)?, m.storage())
    };

    // 3. Out of the source. If that emptied a tab below the chosen one,
    //    the chosen index just shifted down by one.
    let (moved, label, window) = {
        let mut s = from.lock().await;
        let before = s.windows.len();
        let (moved, label) = s.detach_pane(pane)?;
        let removed_below = same_session && s.windows.len() < before && src_wi < window;
        (
            moved,
            label,
            if removed_below { window - 1 } else { window },
        )
    };

    // 4. Retarget before adopting: between the two the pane belongs to
    //    nobody, and output published to a session that doesn't list it
    //    yet is ignored, whereas output published to the session it just
    //    left would be drawn in the wrong window. The target's layout pass
    //    resizes it.
    if !same_session {
        let to_tx = to.lock().await.events_tx.clone();
        moved.retarget(to_tx);
    }

    // 5. Into the target — or back where it came from, whole, if that
    //    fails: output pointed back at the source, name kept, original tab.
    let adopted = to
        .lock()
        .await
        .adopt_pane(moved.clone(), window, label.clone());
    if let Err(e) = adopted {
        if !same_session {
            moved.retarget(from_tx);
        }
        let mut src = from.lock().await;
        let back = src_wi.min(src.windows.len().saturating_sub(1));
        if let Err(e2) = src.adopt_pane(moved, back, label) {
            tracing::error!(error = %e2, %pane, "move failed and the pane could not be put back");
        }
        layout_changed(&mut src, &storage).await;
        return Err(e);
    }

    // 6. Tell everyone. A same-session move is one session, one layout
    //    event; only a pane arriving from *elsewhere* needs its screen
    //    replayed — its new clients have never seen it.
    if same_session {
        let mut s = from.lock().await;
        layout_changed(&mut s, &storage).await;
    } else {
        {
            let mut s = from.lock().await;
            layout_changed(&mut s, &storage).await;
        }
        let mut s = to.lock().await;
        layout_changed(&mut s, &storage).await;
        let _ = s.events_tx.send(SessionEvent::PaneAdopted(pane));
    }
    Ok(())
}

/// Close a window: kills its shells. The supervisor's PaneExit handling
/// removes the panes; the window itself goes now so the client sees the
/// tab disappear immediately. Closing the only window closes its panes
/// and leaves a fresh one, like `ply delete` would but in place.
pub async fn close_window(
    mux: &Arc<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    index: Option<usize>,
    conn: u64,
) -> Result<()> {
    let storage = mux.lock().await.storage();
    let mut s = session.lock().await;
    let wi = index.unwrap_or(s.active_for(conn));
    remove_window(mux, &storage, &mut s, wi, conn).await
}

/// `close_window`'s work, on a session the caller has locked, so a caller
/// can validate and close under the one lock. Takes the mux lock inside
/// (session, then mux: the allowed order).
async fn remove_window(
    mux: &Arc<Mutex<Mux>>,
    storage: &Storage,
    s: &mut Session,
    wi: usize,
    conn: u64,
) -> Result<()> {
    if wi >= s.windows.len() {
        anyhow::bail!("no window {wi}");
    }
    let doomed = s.windows[wi].all_panes();
    let was_viewing = s.active_for(conn) == wi;
    if s.windows.len() == 1 {
        // Replace rather than remove: a session always has a window.
        let (new_id, cwd) = {
            let m = mux.lock().await;
            (
                m.alloc_pane_id(),
                s.panes.get(&s.focused_for(conn)).and_then(|p| p.cwd()),
            )
        };
        let pane = Pane::spawn_in(new_id, s.rows, s.cols, s.events_tx.clone(), cwd)?;
        s.panes.insert(new_id, Arc::new(pane));
        s.windows[0] = Window::new("1".into(), new_id);
        s.set_active(conn, 0);
    } else {
        let was_active = s.active == wi;
        s.windows.remove(wi);
        s.active = active_after_removing(s.active, wi, s.windows.len());
        if was_viewing {
            let ni = wi.min(s.windows.len() - 1);
            s.set_active(conn, ni);
        }
        // A tab `ply run` opened: back where each window came from.
        s.go_back(&doomed, was_active, was_viewing.then_some(conn));
    }
    for id in doomed {
        if let Some(p) = s.panes.remove(&id) {
            p.kill();
        }
        s.pane_names.remove(&id);
    }
    layout_changed(s, storage).await;
    Ok(())
}

/// The active tab once tab `removed` is gone and `left` remain: it stays
/// on the same tab, or on the one that took the removed one's place.
fn active_after_removing(active: usize, removed: usize, left: usize) -> usize {
    if active >= left {
        left - 1
    } else if active > removed {
        active - 1
    } else {
        active
    }
}

pub async fn focus_window(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    index: usize,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    if index >= s.windows.len() {
        anyhow::bail!("no window {index}");
    }
    s.set_active(conn, index);
    layout_changed(&mut s, storage).await;
    Ok(())
}

pub async fn cycle_window(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    delta: i32,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let n = s.windows.len() as i32;
    let ni = ((s.active_for(conn) as i32 + delta).rem_euclid(n)) as usize;
    s.set_active(conn, ni);
    layout_changed(&mut s, storage).await;
    Ok(())
}

pub async fn rename_window(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    index: Option<usize>,
    name: String,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let wi = index.unwrap_or(s.active_for(conn));
    if wi >= s.windows.len() {
        anyhow::bail!("no window {wi}");
    }
    s.windows[wi].name = tab_name(&name)?;
    persist(storage, &s);
    let _ = s.events_tx.send(SessionEvent::Layout);
    Ok(())
}

/// A tab name as the user typed it, or why it can't be one.
fn tab_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("window name cannot be empty");
    }
    Ok(name.to_string())
}

/// Closing this would leave a session with no tabs; `close_window` would
/// put a fresh shell there instead, which is not what closing a tab of a
/// session you are not in asks for.
const ONLY_TAB: &str = "that is its only tab; delete the session instead";

/// Rename tab `index` of `session`, whichever session the asking client
/// is in. A running session goes through `rename_window`, so its clients
/// see the change; a saved one is edited on disk and stays unstarted.
pub async fn rename_window_in(
    mux: &Arc<Mutex<Mux>>,
    session: &str,
    index: usize,
    name: String,
) -> Result<()> {
    let (live, storage) = {
        let m = mux.lock().await;
        let storage = m.storage();
        match m.sessions.get(session) {
            Some(s) => (s.clone(), storage),
            // Under the mux lock, so it can't come up from disk halfway
            // through: `get_or_create` reads the layout under it too.
            None => {
                return edit_saved(&storage, session, |snap| {
                    let name = tab_name(&name)?;
                    let w = snap
                        .windows
                        .get_mut(index)
                        .with_context(|| format!("no window {index}"))?;
                    w.name = name;
                    Ok(())
                });
            }
        }
    };
    // The index is explicit, so the connection id is never read.
    rename_window(&live, &storage, Some(index), name, 0).await
}

/// Close tab `index` of `session`, whichever session the asking client is
/// in: a running session's shells end as `close_window`'s do; a saved
/// session loses the tab on disk. A session's only tab is refused.
pub async fn close_window_in(
    mux: &Arc<Mutex<Mux>>,
    session: &str,
    index: usize,
    conn: u64,
) -> Result<()> {
    let (live, storage) = {
        let m = mux.lock().await;
        let storage = m.storage();
        match m.sessions.get(session) {
            Some(s) => (s.clone(), storage),
            None => {
                return edit_saved(&storage, session, |snap| {
                    let n = snap.windows.len();
                    if index >= n {
                        anyhow::bail!("no window {index}");
                    }
                    if n == 1 {
                        anyhow::bail!(ONLY_TAB);
                    }
                    let w = snap.windows.remove(index);
                    for id in window_snapshot_panes(&w) {
                        snap.pane_names.remove(&id);
                        snap.cwds.remove(&id);
                    }
                    snap.active = active_after_removing(snap.active, index, n - 1);
                    // `tree` / `focused` mirror the active tab.
                    let a = &snap.windows[snap.active];
                    snap.tree = a.tree.clone();
                    snap.focused = a.focused;
                    Ok(())
                });
            }
        }
    };
    // Mux released before the session lock (lock order); checked and
    // closed under that one lock, so no other client can make this the
    // only tab in between.
    let mut s = live.lock().await;
    if index >= s.windows.len() {
        anyhow::bail!("no window {index}");
    }
    if s.windows.len() == 1 {
        anyhow::bail!(ONLY_TAB);
    }
    // A client not attached here has no view of this session to keep.
    let had_view = s.client_focus.contains_key(&conn);
    let r = remove_window(mux, &storage, &mut s, index, conn).await;
    if !had_view {
        s.client_focus.remove(&conn);
    }
    r
}

/// Change a saved session's layout on disk, or refuse and change nothing.
/// Called under the mux lock with no session of that name running.
fn edit_saved(
    storage: &Storage,
    session: &str,
    edit: impl FnOnce(&mut LayoutSnapshot) -> Result<()>,
) -> Result<()> {
    if !storage.is_open() {
        // `save_layout` would quietly write nothing.
        anyhow::bail!("the state is locked; unlock it first");
    }
    let mut snap = storage
        .load_layout(session)?
        .with_context(|| format!("no such session: {session}"))?;
    edit(&mut snap)?;
    storage.save_layout(session, &snap)
}

/// Every pane a saved tab holds: its tree's leaves and its floats.
pub fn window_snapshot_panes(w: &ply_protocol::WindowSnapshot) -> Vec<PaneId> {
    let mut v = leaves(&ply_mux::from_wire(&w.tree));
    v.extend(w.floating.iter().map(|f| f.pane));
    v
}

pub async fn move_window(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    index: Option<usize>,
    delta: i32,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let wi = index.unwrap_or(s.active_for(conn));
    let n = s.windows.len();
    if wi >= n || n < 2 {
        return Ok(());
    }
    let to = ((wi as i32 + delta).rem_euclid(n as i32)) as usize;
    let w = s.windows.remove(wi);
    s.windows.insert(to, w);
    if s.active == wi {
        s.active = to;
    } else if wi < s.active && to >= s.active {
        s.active -= 1;
    } else if wi > s.active && to <= s.active {
        s.active += 1;
    }
    persist(storage, &s);
    let _ = s.events_tx.send(SessionEvent::Layout);
    Ok(())
}

pub async fn toggle_zoom(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: Option<PaneId>,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let target = pane.unwrap_or(s.focused_for(conn));
    let Some(wi) = s.window_of(target) else {
        anyhow::bail!("no such pane: {target}");
    };
    let w = &mut s.windows[wi];
    w.zoomed = if w.zoomed == Some(target) {
        None
    } else {
        Some(target)
    };
    s.set_focus(conn, target);
    layout_changed(&mut s, storage).await;
    Ok(())
}

pub async fn toggle_sync(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let w = s.win_for_mut(conn);
    w.sync = !w.sync;
    persist(storage, &s);
    let _ = s.events_tx.send(SessionEvent::Layout);
    Ok(())
}

/// Move `pane` into a new window of its own (tmux break-pane).
pub async fn break_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        anyhow::bail!("no such pane: {pane}");
    };
    if let Some(fi) = s.windows[wi].floating.iter().position(|f| f.pane == pane) {
        s.windows[wi].floating.remove(fi);
    } else if !s.windows[wi].tree.close(pane) {
        anyhow::bail!("pane is already alone in its window");
    }
    {
        let w = &mut s.windows[wi];
        if w.focused == pane {
            w.focused = leaves(&w.tree).first().copied().unwrap_or(pane);
        }
        w.zoomed = None;
    }
    let name = s.next_window_name();
    s.windows.push(Window::new(name, pane));
    let last = s.windows.len() - 1;
    s.set_active(conn, last);
    layout_changed(&mut s, storage).await;
    Ok(())
}

/// Swap a pane with its neighbour (tmux swap-pane / zellij MovePane).
pub async fn swap_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    dir: Option<ply_protocol::FocusMove>,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        anyhow::bail!("no such pane: {pane}");
    };
    let rect = s.rect();
    let other = match dir {
        Some(d) => {
            let mux_dir = match d {
                ply_protocol::FocusMove::Left => ply_mux::FocusDir::Left,
                ply_protocol::FocusMove::Right => ply_mux::FocusDir::Right,
                ply_protocol::FocusMove::Up => ply_mux::FocusDir::Up,
                ply_protocol::FocusMove::Down => ply_mux::FocusDir::Down,
            };
            ply_mux::neighbor(&s.windows[wi].tree, pane, mux_dir, rect)
        }
        None => {
            let ls = s.windows[wi].leaves();
            let i = ls.iter().position(|p| *p == pane).unwrap_or(0);
            ls.get((i + 1) % ls.len()).copied()
        }
    };
    let Some(other) = other else {
        return Ok(());
    };
    if s.windows[wi].tree.swap(pane, other) {
        s.set_focus(conn, pane);
        layout_changed(&mut s, storage).await;
    }
    Ok(())
}

pub async fn toggle_floating(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let wi = s.active_for(conn);
    let focused = s.focused_for(conn);
    let w = &mut s.windows[wi];
    w.floating_visible = !w.floating_visible && !w.floating.is_empty();
    // Focus follows the layer: first float when shown, first tile when hidden.
    let next = if w.floating_visible {
        if w.is_floating(focused) {
            None
        } else {
            w.floating.first().map(|f| f.pane)
        }
    } else if w.is_floating(focused) {
        leaves(&w.tree).first().copied()
    } else {
        None
    };
    if let Some(p) = next {
        s.set_focus(conn, p);
    }
    layout_changed(&mut s, storage).await;
    Ok(())
}

/// Tiled → floating, or floating → back into the tree next to the
/// focused tile.
pub async fn float_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        anyhow::bail!("no such pane: {pane}");
    };
    let rect = s.rect();
    let w = &mut s.windows[wi];
    if let Some(fi) = w.floating.iter().position(|f| f.pane == pane) {
        // Embed: split it off the first tile (or become the tree if empty).
        w.floating.remove(fi);
        let anchor = leaves(&w.tree).first().copied();
        match anchor {
            Some(a) => {
                let layout = w.tree.layout(rect);
                let dir = layout
                    .iter()
                    .find(|(id, _)| *id == a)
                    .map(|(_, r)| {
                        if r.w >= r.h * 2 {
                            SplitDir::Vertical
                        } else {
                            SplitDir::Horizontal
                        }
                    })
                    .unwrap_or(SplitDir::Vertical);
                w.place(a, pane, dir);
            }
            None => w.tree = PaneTree::single(pane),
        }
        if w.floating.is_empty() {
            w.floating_visible = false;
        }
    } else {
        if leaves(&w.tree).len() < 2 {
            anyhow::bail!("can't float the only tiled pane");
        }
        if !w.tree.close(pane) {
            anyhow::bail!("pane is not in the tree");
        }
        let r = w.next_float_rect(rect);
        w.floating.push(FloatPane { pane, rect: r });
        w.floating_visible = true;
        w.zoomed = None;
    }
    s.set_focus(conn, pane);
    layout_changed(&mut s, storage).await;
    Ok(())
}

pub async fn new_floating_pane(
    mux: &Arc<Mutex<Mux>>,
    session: &Arc<Mutex<Session>>,
    conn: u64,
) -> Result<()> {
    let (new_id, storage) = {
        let m = mux.lock().await;
        (m.alloc_pane_id(), m.storage())
    };
    let (rows, cols, cwd, events_tx) = {
        let s = session.lock().await;
        let cwd = s.panes.get(&s.focused_for(conn)).and_then(|p| p.cwd());
        (s.rows, s.cols, cwd, s.events_tx.clone())
    };
    let pane = Pane::spawn_in(new_id, rows, cols, events_tx, cwd)?;
    let mut s = session.lock().await;
    s.panes.insert(new_id, Arc::new(pane));
    let rect = s.rect();
    let w = s.win_for_mut(conn);
    let r = w.next_float_rect(rect);
    w.floating.push(FloatPane {
        pane: new_id,
        rect: r,
    });
    w.floating_visible = true;
    s.set_focus(conn, new_id);
    layout_changed(&mut s, &storage).await;
    Ok(())
}

pub async fn move_float(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    dx: i16,
    dy: i16,
    dw: i16,
    dh: i16,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        anyhow::bail!("no such pane: {pane}");
    };
    let rect = s.rect();
    let w = &mut s.windows[wi];
    let Some(f) = w.floating.iter_mut().find(|f| f.pane == pane) else {
        anyhow::bail!("pane is not floating");
    };
    let r = f.rect;
    let nx = (r.x as i32 + dx as i32).max(0) as u16;
    let ny = (r.y as i32 + dy as i32).max(0) as u16;
    let nw = (r.w as i32 + dw as i32).max(4) as u16;
    let nh = (r.h as i32 + dh as i32).max(2) as u16;
    f.rect = Window::clamp_float(Rect::new(nx, ny, nw, nh), rect);
    layout_changed(&mut s, storage).await;
    Ok(())
}

/// Rearrange the client's window in a preset shape. `None` cycles to the
/// preset after the last one applied. For the main-* shapes the focused
/// pane becomes the main pane. `Master` is the sticky dwm mode instead:
/// it toggles, with the focused pane as the master when it comes on,
/// and any one-shot shape turns it off again.
pub async fn apply_layout_preset(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    preset: Option<ply_protocol::LayoutPreset>,
    conn: u64,
) -> Result<()> {
    use ply_protocol::LayoutPreset as LP;
    let mut s = session.lock().await;
    let wi = s.active_for(conn);
    let focused = s.focused_for(conn);
    let w = &mut s.windows[wi];
    let preset = preset.unwrap_or_else(|| w.preset.map(LP::next).unwrap_or(LP::ALL[0]));
    if preset == LP::Master {
        w.master = !w.master;
        w.preset = None;
        if w.master {
            w.masters = ply_config::load(&ply_config::default_path())
                .layout
                .masters
                .max(1);
            let n = w.nmaster();
            w.tree.make_master(focused, n);
            w.tree.retile_master(n);
            w.zoomed = None;
        }
        layout_changed(&mut s, storage).await;
        return Ok(());
    }
    w.master = false;
    w.preset = Some(preset);
    let mut ls = w.leaves();
    if ls.len() < 2 {
        return Ok(());
    }
    if matches!(preset, LP::MainVertical | LP::MainHorizontal)
        && let Some(i) = ls.iter().position(|p| *p == focused)
    {
        ls.swap(0, i);
    }
    w.tree = PaneTree::from_preset(&ls, preset);
    w.zoomed = None;
    layout_changed(&mut s, storage).await;
    Ok(())
}

/// dwm's zoom. In a master-layout window `pane` moves to the head of
/// the order (or, if it is the master already, the next pane takes
/// over); elsewhere it swaps with the first pane of the tree. Focus
/// follows the pane either way.
pub async fn promote_pane(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    pane: PaneId,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let Some(wi) = s.window_of(pane) else {
        anyhow::bail!("no such pane: {pane}");
    };
    let w = &mut s.windows[wi];
    if w.is_floating(pane) {
        anyhow::bail!("a floating pane has no place in the tiling; embed it first");
    }
    let moved = if w.master {
        let n = w.nmaster();
        w.tree.promote(pane, n)
    } else {
        match w.leaves().first().copied() {
            Some(head) => w.tree.swap(pane, head),
            None => false,
        }
    };
    if moved {
        w.zoomed = None;
        s.set_focus(conn, pane);
        layout_changed(&mut s, storage).await;
    }
    Ok(())
}

/// dwm's incnmaster: the client's window keeps `delta` more (or fewer)
/// panes in its master column, never fewer than one. Only meaningful
/// in dwm tiling, so elsewhere it says so rather than silently storing
/// a number nothing shows.
pub async fn inc_masters(
    session: &Arc<Mutex<Session>>,
    storage: &Arc<Storage>,
    delta: i32,
    conn: u64,
) -> Result<()> {
    let mut s = session.lock().await;
    let wi = s.active_for(conn);
    let w = &mut s.windows[wi];
    if !w.master {
        anyhow::bail!("masters: the tab isn't in dwm tiling; `layout master` first");
    }
    let n = (i32::from(w.masters) + delta).clamp(1, i32::from(u16::MAX)) as u16;
    if n == w.masters {
        return Ok(());
    }
    w.masters = n;
    w.zoomed = None;
    layout_changed(&mut s, storage).await;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An ended session's saved layout goes only from a daemon going on as
    /// it was: not one that has begun to stop or is swapping (the shells
    /// may have died in that same sweep), and not when the name is live
    /// again.
    #[test]
    fn an_ended_session_is_forgotten_only_by_a_daemon_still_running() {
        assert!(may_forget_ended(false, false, false));
        assert!(!may_forget_ended(true, false, false), "stopping");
        assert!(!may_forget_ended(false, true, false), "swapping");
        assert!(!may_forget_ended(false, false, true), "attached again");
        assert_eq!(END_GRACE, std::time::Duration::from_secs(10));
    }

    /// The dwm default applies once, to layouts from before it existed;
    /// a current daemon's "off" is kept.
    #[test]
    fn old_layouts_adopt_dwm_tiling_once() {
        use ply_protocol::{TreeNode, WindowSnapshot};
        let win = |n: u64, master: bool| WindowSnapshot {
            name: n.to_string(),
            tree: TreeNode::Split {
                dir: SplitDir::Horizontal,
                ratio: 0.5,
                a: Box::new(TreeNode::Leaf(PaneId(n))),
                b: Box::new(TreeNode::Leaf(PaneId(n + 10))),
            },
            focused: PaneId(n),
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master,
            masters: 1,
        };
        let snap = |protocol: u32| LayoutSnapshot {
            tree: TreeNode::Leaf(PaneId(1)),
            focused: PaneId(1),
            cols: 80,
            rows: 24,
            pane_names: HashMap::new(),
            cwds: HashMap::new(),
            windows: vec![win(1, false), win(2, true)],
            active: 0,
            protocol,
        };
        let identity: HashMap<PaneId, PaneId> = [1u64, 2, 11, 12]
            .into_iter()
            .map(|n| (PaneId(n), PaneId(n)))
            .collect();
        let trees = |s: &LayoutSnapshot| -> Vec<PaneTree> {
            s.windows
                .iter()
                .map(|w| ply_mux::from_wire(&w.tree))
                .collect()
        };
        let dwm = ply_config::Layout {
            tiling: ply_config::Tiling::Master,
            new_pane: ply_config::NewPane::Master,
            masters: 2,
        };
        // Older than the default: the free tab adopts it, with the
        // configured count; the tab already in it keeps its own count.
        let old = snap(15);
        let ws = Mux::rebuild_windows(&old, &trees(&old), &identity, &dwm);
        assert!(ws[0].master && ws[0].masters == 2);
        assert!(ws[1].master && ws[1].masters == 1);
        // Saved by a daemon that knew the default: off stays off.
        let new = snap(PROTOCOL_VERSION);
        let ws = Mux::rebuild_windows(&new, &trees(&new), &identity, &dwm);
        assert!(!ws[0].master && ws[1].master);
        // Manual tiling in the config: nothing is converted.
        let manual = ply_config::Layout {
            tiling: ply_config::Tiling::Manual,
            ..dwm
        };
        let ws = Mux::rebuild_windows(&old, &trees(&old), &identity, &manual);
        assert!(!ws[0].master && ws[1].master);
        // The tree itself is left to `retile` at the first layout pass.
        assert!(!ws[0].tree.is_master_shaped(1));
        let fresh = Window::with_defaults("3".into(), PaneId(3), &manual);
        assert!(!fresh.master);
        let fresh = Window::with_defaults("3".into(), PaneId(3), &dwm);
        assert!(fresh.master && fresh.masters == 2);
    }

    /// The old image sends each session's layout in the manifest, so a new
    /// image that can't open the state at all still rebuilds the tabs and
    /// splits: nothing is flattened, nothing waits for an unlock.
    #[tokio::test]
    async fn a_locked_swap_rebuilds_from_the_handed_layout() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (PaneId(1), PaneId(2));
        let mut tree = PaneTree::single(a);
        assert!(tree.split(a, b, SplitDir::Horizontal));
        let layout = LayoutSnapshot {
            tree: to_wire(&tree),
            focused: a,
            cols: 80,
            rows: 24,
            pane_names: [(a, "editor".to_string())].into(),
            cwds: HashMap::new(),
            windows: vec![ply_protocol::WindowSnapshot {
                name: "work".into(),
                tree: to_wire(&tree),
                focused: a,
                zoomed: None,
                sync: false,
                floating: Vec::new(),
                floating_visible: false,
                master: false,
                masters: 1,
            }],
            active: 0,
            protocol: PROTOCOL_VERSION,
        };
        // No key anywhere: the state can't be opened by this image.
        let nokeys = dir.path().join("nokeys");
        std::fs::create_dir_all(&nokeys).unwrap();
        {
            let first = crate::storage::scratch(dir.path());
            first.save_layout("s", &layout).unwrap();
        }
        let storage = Arc::new(crate::storage::Storage::open_with(
            dir.path(),
            crate::keystore::Keystore::Dir(nokeys),
            None,
        ));
        assert!(!storage.is_open());
        let ((ma, mut ca), (mb, mut cb)) = (live_pty(), live_pty());
        let pane = |id: PaneId, fd, pid| {
            Framed(HandoffPane {
                id: id.0,
                master_fd: fd,
                child_pid: pid,
                rows: 24,
                cols: 40,
                screen: Vec::new(),
                seq: 1,
                running_ms: 0,
                running_cmd: String::new(),
                mark: 0,
            })
        };
        let manifest = Manifest {
            version: "test".into(),
            listen_fd: -1,
            next_pane_id: 3,
            sessions: vec![Framed(HandoffSession {
                name: "s".into(),
                panes: vec![pane(a, ma, ca.id() as i32), pane(b, mb, cb.id() as i32)],
                layout: postcard::to_allocvec(&layout).unwrap(),
            })],
        };
        let image = SelfImage {
            path: "/nonexistent/plyd".into(),
            hash: None,
            listen_fd: None,
            adopted_from: None,
        };
        let mut mux = Mux::new(storage, image);
        assert_eq!(mux.adopt_from_manifest(manifest), (2, 1));
        let sess = mux.snapshot_handles().pop().unwrap().1;
        {
            let s = sess.lock().await;
            assert!(!s.layout_pending);
            assert_eq!(s.windows.len(), 1);
            assert_eq!(s.windows[0].name, "work");
            assert_eq!(leaves(&s.windows[0].tree), [a, b]);
            assert_eq!(s.pane_names.get(&a).map(String::as_str), Some("editor"));
        }
        for c in [&mut ca, &mut cb] {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// A hot-swap whose new image can't read the state key: the panes are
    /// adopted, each in a tab of its own, and nothing writes over the
    /// saved layout. Once the state opens, the layout is put back.
    #[tokio::test]
    async fn a_locked_swap_keeps_the_layout_for_when_the_state_opens() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (PaneId(1), PaneId(2));
        let mut tree = PaneTree::single(a);
        assert!(tree.split(a, b, SplitDir::Vertical));
        let window = ply_protocol::WindowSnapshot {
            name: "1".into(),
            tree: to_wire(&tree),
            focused: b,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: false,
            masters: 1,
        };
        let layout = LayoutSnapshot {
            tree: to_wire(&tree),
            focused: b,
            cols: 80,
            rows: 24,
            pane_names: [(b, "logs".to_string())].into(),
            cwds: HashMap::new(),
            windows: vec![window],
            active: 0,
            protocol: PROTOCOL_VERSION,
        };
        let account = crate::keystore::account_for(dir.path());
        {
            let open = crate::storage::scratch(dir.path());
            open.save_layout("s", &layout).unwrap();
        }
        // The new image's keystore can't give it the key (yet).
        let later = dir.path().join("later");
        std::fs::create_dir_all(&later).unwrap();
        let storage = Arc::new(crate::storage::Storage::open_with(
            dir.path(),
            crate::keystore::Keystore::Dir(later.clone()),
            None,
        ));
        assert!(!storage.is_open());

        let ((ma, mut ca), (mb, mut cb), (mc, mut cc)) = (live_pty(), live_pty(), live_pty());
        // `c` stands for a pane opened while the state was locked.
        let c = PaneId(3);
        let pane = |id: PaneId, fd, pid| {
            Framed(HandoffPane {
                id: id.0,
                master_fd: fd,
                child_pid: pid,
                rows: 24,
                cols: 40,
                screen: Vec::new(),
                seq: 1,
                running_ms: 0,
                running_cmd: String::new(),
                mark: 0,
            })
        };
        let manifest = Manifest {
            version: "test".into(),
            listen_fd: -1,
            next_pane_id: 4,
            sessions: vec![Framed(HandoffSession {
                layout: Vec::new(),
                name: "s".into(),
                panes: vec![
                    pane(a, ma, ca.id() as i32),
                    pane(b, mb, cb.id() as i32),
                    pane(c, mc, cc.id() as i32),
                ],
            })],
        };
        let image = SelfImage {
            path: "/nonexistent/plyd".into(),
            hash: None,
            listen_fd: None,
            adopted_from: None,
        };
        let mut m = Mux::new(storage.clone(), image);
        assert_eq!(m.adopt_from_manifest(manifest), (3, 1));
        let mux = Arc::new(Mutex::new(m));
        let sess = mux.lock().await.snapshot_handles().pop().unwrap().1;
        {
            let mut s = sess.lock().await;
            assert_eq!(s.windows.len(), 3, "one tab per pane while locked");
            assert!(s.layout_pending);
            // While locked, the user split `c` off `b`'s tab.
            s.windows.retain(|w| !leaves(&w.tree).contains(&c));
            let w = s
                .windows
                .iter_mut()
                .find(|w| leaves(&w.tree).contains(&b))
                .unwrap();
            assert!(w.tree.split(b, c, SplitDir::Horizontal));
        }
        // Still locked: nothing to put back yet.
        assert_eq!(relayout_pending(&mux).await, 0);

        // The user lets the keychain hand the key over.
        std::fs::copy(dir.path().join("keys").join(&account), later.join(&account)).unwrap();
        storage.unlock().unwrap();
        // A flush lands before the relayout does: it must not save the
        // flattened tabs over the real layout.
        persist_with_replay(&storage, &*sess.lock().await);
        assert_eq!(storage.load_layout("s").unwrap().unwrap().windows.len(), 1);
        assert_eq!(relayout_pending(&mux).await, 1);
        {
            let s = sess.lock().await;
            assert!(!s.layout_pending);
            assert_eq!(s.windows.len(), 1, "a tab of its own for {c}");
            assert_eq!(leaves(&s.windows[0].tree), [a, b, c]);
            assert_eq!(
                split_dir_of(&s.windows[0].tree, c),
                Some(SplitDir::Horizontal)
            );
            assert_eq!(s.pane_names.get(&b).map(String::as_str), Some("logs"));
        }
        // And what is saved now is that layout, not the flattened one.
        let saved = storage.load_layout("s").unwrap().unwrap();
        assert_eq!(saved.windows.len(), 1);
        for child in [&mut ca, &mut cb, &mut cc] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// A cold start that can't read the key, and a window that attaches to
    /// its last session: the session can't be read, so it is made fresh,
    /// one tab. Once the state opens, that tab must not be saved over the
    /// real ones (it was: every tab of the session, gone), and the saved
    /// tabs come back beside it.
    #[tokio::test]
    async fn a_session_made_while_locked_gets_its_saved_tabs_back() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (PaneId(1), PaneId(2), PaneId(3));
        let mut split = PaneTree::single(a);
        assert!(split.split(a, b, SplitDir::Vertical));
        let window = |name: &str, tree: &PaneTree, focused| ply_protocol::WindowSnapshot {
            name: name.into(),
            tree: to_wire(tree),
            focused,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: false,
            masters: 1,
        };
        let layout = LayoutSnapshot {
            tree: to_wire(&split),
            focused: a,
            cols: 80,
            rows: 24,
            pane_names: [(b, "logs".to_string())].into(),
            cwds: HashMap::new(),
            windows: vec![
                window("kludge", &split, a),
                window("pluck", &PaneTree::single(c), c),
            ],
            active: 0,
            protocol: PROTOCOL_VERSION,
        };
        let account = crate::keystore::account_for(dir.path());
        {
            let open = crate::storage::scratch(dir.path());
            open.save_layout("s", &layout).unwrap();
        }
        let later = dir.path().join("later");
        std::fs::create_dir_all(&later).unwrap();
        let storage = Arc::new(crate::storage::Storage::open_with(
            dir.path(),
            crate::keystore::Keystore::Dir(later.clone()),
            None,
        ));
        assert!(!storage.is_open());
        let image = SelfImage {
            path: "/nonexistent/plyd".into(),
            hash: None,
            listen_fd: None,
            adopted_from: None,
        };
        let mux = Arc::new(Mutex::new(Mux::new(storage.clone(), image)));
        let sess = mux.lock().await.get_or_create("s", 24, 80).unwrap();
        let fresh = {
            let s = sess.lock().await;
            assert_eq!(s.windows.len(), 1, "nothing could be read: one new tab");
            leaves(&s.windows[0].tree)[0]
        };
        assert_eq!(relayout_pending(&mux).await, 0, "still locked");

        std::fs::copy(dir.path().join("keys").join(&account), later.join(&account)).unwrap();
        storage.unlock().unwrap();
        // A flush lands before the relayout does: the one new tab must
        // not be saved over the two real ones.
        persist_with_replay(&storage, &*sess.lock().await);
        assert_eq!(storage.load_layout("s").unwrap().unwrap().windows.len(), 2);

        assert_eq!(relayout_pending(&mux).await, 1);
        {
            let s = sess.lock().await;
            let names: Vec<&str> = s.windows.iter().map(|w| w.name.as_str()).collect();
            assert_eq!(names, ["kludge", "pluck", "3"]);
            assert_eq!(s.active, 2, "the focus stays on the tab in use");
            assert_eq!(leaves(&s.windows[2].tree), [fresh]);
            let kludge = leaves(&s.windows[0].tree);
            assert_eq!(kludge.len(), 2);
            assert!(!kludge.contains(&fresh), "saved panes get new ids");
            assert_eq!(
                s.pane_names.get(&kludge[1]).map(String::as_str),
                Some("logs")
            );
            assert_eq!(s.panes.len(), 4);
        }
        let saved = storage.load_layout("s").unwrap().unwrap();
        assert_eq!(saved.windows.len(), 3);
        // The respawned panes have new ids, and their screens are saved
        // under those now, not at the next slow tick.
        let replay = storage.load_replay("s").unwrap().expect("no replay saved");
        {
            let s = sess.lock().await;
            assert_eq!(replay.panes.len(), s.panes.len());
            assert!(replay.panes.keys().all(|id| s.panes.contains_key(id)));
        }

        let mut s = sess.lock().await;
        s.deleted = true;
        for pane in s.panes.values() {
            pane.kill();
        }
    }

    /// A locked state with `s` saved, two tabs ("kludge" split, "pluck"),
    /// and the key kept back in `later` until the test hands it over.
    fn locked_with_saved_s(dir: &std::path::Path) -> (Arc<Storage>, std::path::PathBuf, String) {
        let (a, b, c) = (PaneId(1), PaneId(2), PaneId(3));
        let mut split = PaneTree::single(a);
        assert!(split.split(a, b, SplitDir::Vertical));
        let window = |name: &str, tree: &PaneTree, focused| ply_protocol::WindowSnapshot {
            name: name.into(),
            tree: to_wire(tree),
            focused,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: false,
            masters: 1,
        };
        let layout = LayoutSnapshot {
            tree: to_wire(&split),
            focused: a,
            cols: 80,
            rows: 24,
            pane_names: HashMap::new(),
            cwds: HashMap::new(),
            windows: vec![
                window("kludge", &split, a),
                window("pluck", &PaneTree::single(c), c),
            ],
            active: 0,
            protocol: PROTOCOL_VERSION,
        };
        let account = crate::keystore::account_for(dir);
        {
            let open = crate::storage::scratch(dir);
            open.save_layout("s", &layout).unwrap();
            open.save_layout("other", &layout).unwrap();
        }
        let later = dir.join("later");
        std::fs::create_dir_all(&later).unwrap();
        let storage = Arc::new(crate::storage::Storage::open_with(
            dir,
            crate::keystore::Keystore::Dir(later.clone()),
            None,
        ));
        assert!(!storage.is_open());
        (storage, later, account)
    }

    fn test_image() -> SelfImage {
        SelfImage {
            path: "/nonexistent/plyd".into(),
            hash: None,
            listen_fd: None,
            adopted_from: None,
        }
    }

    /// A tab made while locked under the name of a saved one: both are
    /// kept once the state opens, the new one renamed the same way every
    /// time, and the saved one keeps its name.
    #[tokio::test]
    async fn a_tab_named_like_a_saved_one_while_locked_keeps_both() {
        let dir = tempfile::tempdir().unwrap();
        let (storage, later, account) = locked_with_saved_s(dir.path());
        let mux = Arc::new(Mutex::new(Mux::new(storage.clone(), test_image())));
        let sess = mux.lock().await.get_or_create("s", 24, 80).unwrap();
        sess.lock().await.windows[0].name = "kludge".into();
        std::fs::copy(dir.path().join("keys").join(&account), later.join(&account)).unwrap();
        storage.unlock().unwrap();
        assert_eq!(relayout_pending(&mux).await, 1);
        {
            let s = sess.lock().await;
            let names: Vec<&str> = s.windows.iter().map(|w| w.name.as_str()).collect();
            assert_eq!(names, ["kludge", "pluck", "kludge 2"]);
            assert_eq!(s.panes.len(), 4, "every pane of both kept");
        }
        let saved = storage.load_layout("s").unwrap().unwrap();
        assert_eq!(saved.windows.len(), 3);
        let mut s = sess.lock().await;
        s.deleted = true;
        for pane in s.panes.values() {
            pane.kill();
        }
    }

    /// While locked nothing on disk can be read, so nothing may be renamed
    /// or deleted there: a rename could land on a saved session's name
    /// (`UPDATE OR REPLACE`), and "no session named" would be untrue. And
    /// open, a rename onto a saved session's name is refused.
    #[tokio::test]
    async fn locked_renames_and_deletes_leave_the_disk_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (storage, later, account) = locked_with_saved_s(dir.path());
        let mux = Arc::new(Mutex::new(Mux::new(storage.clone(), test_image())));
        let fresh = mux.lock().await.get_or_create("fresh", 24, 80).unwrap();
        let e = mux.lock().await.rename("fresh", "s").await.unwrap_err();
        assert!(e.to_string().contains("locked"), "{e}");
        let e = mux.lock().await.delete("other").await.unwrap_err();
        assert!(e.to_string().contains("locked"), "{e}");
        // A running session can still be deleted: memory only.
        assert!(mux.lock().await.delete("fresh").await.unwrap());

        std::fs::copy(dir.path().join("keys").join(&account), later.join(&account)).unwrap();
        storage.unlock().unwrap();
        for name in ["s", "other"] {
            assert_eq!(
                storage.load_layout(name).unwrap().unwrap().windows.len(),
                2,
                "{name} changed on disk while locked"
            );
        }
        let again = mux.lock().await.get_or_create("again", 24, 80).unwrap();
        let e = mux.lock().await.rename("again", "other").await.unwrap_err();
        assert!(e.to_string().contains("saved session"), "{e}");
        assert_eq!(
            storage.load_layout("other").unwrap().unwrap().windows.len(),
            2
        );
        assert!(mux.lock().await.rename("again", "newname").await.unwrap());
        for sess in [fresh, again] {
            let mut s = sess.lock().await;
            s.deleted = true;
            for pane in s.panes.values() {
                pane.kill();
            }
        }
    }

    /// A real PTY with `sleep` on the slave: a pane the previous image
    /// could have handed over.
    fn live_pty() -> (i32, std::process::Child) {
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::process::CommandExt;
        let (mut master, mut slave) = (0, 0);
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0);
        let slave = unsafe { OwnedFd::from_raw_fd(slave) };
        let mut cmd = std::process::Command::new("/bin/sleep");
        cmd.arg("30")
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave);
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        (master, cmd.spawn().unwrap())
    }

    /// One pane whose fd didn't survive must not cost the session its
    /// other panes: it is announced dead and closed, the rest adopted.
    #[tokio::test]
    async fn adoption_skips_a_pane_whose_fd_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let (good, bad) = (PaneId(1), PaneId(2));
        let mut tree = PaneTree::single(good);
        assert!(tree.split(good, bad, SplitDir::Vertical));
        let window = ply_protocol::WindowSnapshot {
            name: "1".into(),
            tree: to_wire(&tree),
            focused: good,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: false,
            masters: 1,
        };
        let layout = LayoutSnapshot {
            tree: to_wire(&tree),
            focused: good,
            cols: 80,
            rows: 24,
            pane_names: HashMap::new(),
            cwds: HashMap::new(),
            windows: vec![window],
            active: 0,
            protocol: PROTOCOL_VERSION,
        };
        storage.save_layout("s", &layout).unwrap();

        let (master, mut child) = live_pty();
        let pid = child.id() as i32;
        let gone = 900;
        assert_eq!(
            unsafe { libc::fcntl(gone, libc::F_GETFD) },
            -1,
            "fd {gone} is open"
        );
        let pane = |id: PaneId, fd, pid| {
            Framed(HandoffPane {
                id: id.0,
                master_fd: fd,
                child_pid: pid,
                rows: 24,
                cols: 40,
                screen: b"\x1bcbefore the swap".to_vec(),
                seq: 7,
                running_ms: 0,
                running_cmd: String::new(),
                mark: 0,
            })
        };
        let manifest = Manifest {
            version: "test".into(),
            listen_fd: -1,
            next_pane_id: 3,
            sessions: vec![Framed(HandoffSession {
                layout: Vec::new(),
                name: "s".into(),
                panes: vec![pane(good, master, pid), pane(bad, gone, 0)],
            })],
        };
        let image = SelfImage {
            path: "/nonexistent/plyd".into(),
            hash: None,
            listen_fd: None,
            adopted_from: None,
        };
        let mut mux = Mux::new(storage, image);
        assert_eq!(mux.adopt_from_manifest(manifest), (1, 1));
        assert_eq!(mux.alloc_pane_id(), PaneId(3), "ids keep increasing");

        let sess = mux.snapshot_handles().pop().unwrap().1;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            {
                let s = sess.lock().await;
                if s.windows[0].all_panes() == [good] {
                    assert_eq!(s.panes.len(), 1);
                    let screen = s.panes[&good].dump().unwrap();
                    assert!(screen.bytes.windows(6).any(|w| w == b"before"));
                    // Continues from the old image's sequence (the
                    // relayout after the close bumps it further).
                    assert!(screen.seq >= 7, "seq went back to {}", screen.seq);
                    break;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "bad pane never closed"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // The adopted pane's reader reaps it; whichever of the two waits
        // first gets the status.
        let _ = child.kill();
        let _ = child.wait();
    }

    /// A pty whose program runs `script` with `sh` (it waits for a line
    /// on its stdin first, so the test says when it prints).
    fn scripted_pty(script: &str) -> (i32, std::process::Child) {
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::process::CommandExt;
        let (mut master, mut slave) = (0, 0);
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, 0);
        let slave = unsafe { OwnedFd::from_raw_fd(slave) };
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(script)
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave);
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        (master, cmd.spawn().unwrap())
    }

    /// The notice state across a hot-swap, and the rules once adopted:
    /// a build that was running when the swap came reports its whole time
    /// and command line when it ends; a mark the old image held comes
    /// back and clears when a focused window shows its pane; and a bell
    /// from the pane that window shows marks nothing. Real escape
    /// sequences, through real ptys.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn notices_cross_a_swap_and_follow_the_focus() {
        use crate::notices::{Notices, Push};
        use ply_protocol::{Mark, NoticeKind};
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let (build, other) = (PaneId(1), PaneId(2));
        let window = |name: &str, pane: PaneId| ply_protocol::WindowSnapshot {
            name: name.into(),
            tree: to_wire(&PaneTree::single(pane)),
            focused: pane,
            zoomed: None,
            sync: false,
            floating: Vec::new(),
            floating_visible: false,
            master: false,
            masters: 1,
        };
        let layout = LayoutSnapshot {
            tree: to_wire(&PaneTree::single(build)),
            focused: build,
            cols: 80,
            rows: 24,
            pane_names: HashMap::new(),
            cwds: HashMap::new(),
            windows: vec![window("1", build), window("2", other)],
            active: 0,
            protocol: PROTOCOL_VERSION,
        };
        storage.save_layout("work", &layout).unwrap();

        let (mb, mut cb) = scripted_pty(r"read x; printf '\033]133;D;3\033\\'; sleep 30");
        let (mo, mut co) = scripted_pty(r"read x; printf '\007'; sleep 30");
        let (wb, wo) = unsafe { (libc::dup(mb), libc::dup(mo)) };
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            - 40_000;
        let pane = |id: PaneId, fd, pid, running_ms, mark| {
            Framed(HandoffPane {
                id: id.0,
                master_fd: fd,
                child_pid: pid,
                rows: 24,
                cols: 80,
                screen: b"\x1bc$ make\r\n".to_vec(),
                seq: 7,
                running_ms,
                running_cmd: if running_ms > 0 {
                    "make".into()
                } else {
                    String::new()
                },
                mark,
            })
        };
        let manifest = Manifest {
            version: "3.18.9".into(),
            listen_fd: -1,
            next_pane_id: 3,
            sessions: vec![Framed(HandoffSession {
                layout: Vec::new(),
                name: "work".into(),
                panes: vec![
                    pane(build, mb, cb.id() as i32, started, 0),
                    pane(other, mo, co.id() as i32, 0, 2),
                ],
            })],
        };
        let mut mux = Mux::new(storage, test_image())
            .with_notices(Notices::pinned(ply_config::Notify::default()));
        assert_eq!(mux.adopt_from_manifest(manifest), (2, 1));
        let notices = mux.notices();
        let sess = mux.snapshot_handles().pop().unwrap().1;
        assert_eq!(
            notices.mark_of(other),
            Some(Mark::Failed),
            "the old image's mark"
        );
        {
            let s = sess.lock().await;
            let t = s.panes[&build].term.lock().unwrap();
            assert_eq!(t.running_command(), Some((started, Some("make"))));
        }

        // A window, focused, on tab 2: `other` is seen, its mark goes.
        let mut rx = notices.subscribe();
        notices.window_attached(1);
        notices.set_focus(1, true);
        {
            let mut s = sess.lock().await;
            s.set_client_size(1, 80, 24);
            assert!(s.set_active(1, 1));
            s.clear_seen(&notices);
            assert!(s.seen(other, &notices) && !s.seen(build, &notices));
        }
        assert_eq!(notices.mark_of(other), None, "cleared on view");

        // The bell in the pane the window shows: nothing. Wait until its
        // reader has fed the chunk (and so published the notice) before
        // the build finishes, so the supervisor sees them in that order.
        let line = b"\n";
        assert_eq!(unsafe { libc::write(wo, line.as_ptr().cast(), 1) }, 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let fed = {
                let s = sess.lock().await;
                let p = &s.panes[&other];
                let _t = p.term.lock().unwrap();
                p.seq.load(Ordering::Acquire) > 7
            };
            if fed {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the bell never arrived"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // The build, in the tab nobody is looking at, ends with exit 3.
        assert_eq!(unsafe { libc::write(wb, line.as_ptr().cast(), 1) }, 1);
        let notice = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(Push::Desktop { to, notice }) => break (to, notice),
                    Ok(Push::Marks) => {}
                    Err(e) => panic!("{e:?}"),
                }
            }
        })
        .await
        .expect("a desktop notice for the build");
        assert_eq!(notice.0, 1, "to the one window");
        let n = notice.1;
        assert_eq!(
            (n.session.as_str(), n.tab, n.pane, n.pane_index),
            ("work", 0, build, 1)
        );
        let NoticeKind::Done { exit, secs, cmd } = n.kind else {
            panic!("{n:?}")
        };
        assert_eq!((exit, cmd.as_str()), (Some(3), "make"));
        assert!(
            (40..60).contains(&secs),
            "the time from before the swap: {secs}"
        );
        assert_eq!(notices.mark_of(build), Some(Mark::Failed));
        assert_eq!(
            notices.mark_of(other),
            None,
            "the seen pane's bell marked nothing"
        );

        // Showing the build's tab clears it.
        {
            let mut s = sess.lock().await;
            assert!(s.set_active(1, 0));
            s.clear_seen(&notices);
        }
        assert!(notices.marks().is_empty());
        unsafe {
            libc::close(wb);
            libc::close(wo);
        }
        for c in [&mut cb, &mut co] {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// A pane running `sleep 30`: a program, not the shell.
    fn sleeper() -> SpawnOpts<'static> {
        SpawnOpts {
            argv_override: Some(vec!["/bin/sleep".into(), "30".into()]),
            ..Default::default()
        }
    }

    /// The desktop notices `rx` has been handed so far: to whom, and
    /// from which session.
    fn desktop_pushes(
        rx: &mut broadcast::Receiver<crate::notices::Push>,
    ) -> Vec<(u64, String, PaneId)> {
        let mut v = Vec::new();
        while let Ok(p) = rx.try_recv() {
            if let crate::notices::Push::Desktop { to, notice } = p {
                v.push((to, notice.session, notice.pane));
            }
        }
        v
    }

    /// A focused window's peek is looking (`ClientMsg::Peek`): the pane it
    /// shows, on a tab the window is not on, is seen as the tab's panes
    /// are. Its mark goes, and its next notice is held back; not while
    /// the window is in the background, not once the peek closed, and a
    /// peek naming another session's pane clears nothing here.
    #[tokio::test]
    async fn a_focused_windows_peek_counts_as_looking() {
        use crate::notices::{Happened, Notices};
        use ply_protocol::Mark;
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let mut mux = Mux::new(storage, test_image())
            .with_notices(Notices::pinned(ply_config::Notify::default()));
        let here = mux.create_with("here", 24, 80, sleeper()).unwrap();
        let other = mux.create_with("other", 24, 80, sleeper()).unwrap();
        let other_pane = other.lock().await.focused();
        // A second tab of "here", which the window is not on.
        let away = mux.alloc_pane_id();
        {
            let mut s = here.lock().await;
            let tx = s.events_tx.clone();
            let pane = Pane::spawn_with(away, 24, 80, tx, sleeper()).unwrap();
            s.panes.insert(away, Arc::new(pane));
            s.windows.push(Window::new("2".into(), away));
        }
        let notices = mux.notices();
        notices.window_attached(1);
        here.lock().await.set_client_size(1, 80, 24);
        let quiet = || Happened::Quiet {
            process: Some("claude".into()),
            ms: 12_000,
        };
        let marked = || notices.mark_of(away) == Some(Mark::Done);

        on_notice(&here, &notices, away, quiet()).await;
        assert!(marked(), "a tab nobody is looking at");

        // Peeked by a window in the background: not looked at.
        notices.set_peek(1, Some(away));
        here.lock().await.clear_seen(&notices);
        assert!(marked(), "a background window's peek cleared the mark");

        // The window comes forward with the peek up: cleared, and the
        // pane's next notice is held back as for a pane on its tab.
        notices.set_focus(1, true);
        here.lock().await.clear_seen(&notices);
        assert_eq!(notices.mark_of(away), None, "cleared by the peek");
        assert!(here.lock().await.seen(away, &notices));
        on_notice(&here, &notices, away, quiet()).await;
        assert_eq!(notices.mark_of(away), None, "marked while peeked");

        // The peek closed: the pane is out of sight again.
        notices.set_peek(1, None);
        assert!(!here.lock().await.seen(away, &notices));
        on_notice(&here, &notices, away, quiet()).await;
        assert!(marked(), "a closed peek still looking");

        // A peek naming a pane of another session is not this session's
        // to clear.
        on_notice(&other, &notices, other_pane, quiet()).await;
        notices.set_peek(1, Some(other_pane));
        here.lock().await.clear_seen(&notices);
        other.lock().await.clear_seen(&notices);
        assert_eq!(notices.mark_of(other_pane), Some(Mark::Done));

        for sess in [here, other] {
            let mut s = sess.lock().await;
            s.deleted = true;
            for pane in s.panes.values() {
                pane.kill();
            }
        }
    }

    /// "No matter what tab or session I am on": a pane in a session no
    /// window is attached to, or in another session than the focused
    /// window's, or shown only by a window in the background, still goes
    /// to the desktop through some open window; the focused one when
    /// there is one. With no window open at all, the mark stays for the
    /// next one and nothing else happens.
    #[tokio::test]
    async fn a_notice_from_any_session_reaches_an_open_window() {
        use crate::notices::{Happened, Notices};
        use ply_protocol::Mark;
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let mut mux = Mux::new(storage, test_image())
            .with_notices(Notices::pinned(ply_config::Notify::default()));
        let here = mux.create_with("here", 24, 80, sleeper()).unwrap();
        let away = mux.create_with("away", 24, 80, sleeper()).unwrap();
        let here_pane = here.lock().await.focused();
        let away_pane = away.lock().await.focused();
        let notices = mux.notices();
        let mut rx = notices.subscribe();
        let quiet = || Happened::Quiet {
            process: Some("claude".into()),
            ms: 12_000,
        };

        // No window open: the mark, and no notice.
        on_notice(&away, &notices, away_pane, quiet()).await;
        assert_eq!(notices.mark_of(away_pane), Some(Mark::Done));
        assert!(desktop_pushes(&mut rx).is_empty());

        // One window, focused, on "here". "away" has no window: its pane
        // goes to that one — and the empty-handed call above didn't use
        // up the pane's turn.
        notices.window_attached(1);
        notices.set_focus(1, true);
        here.lock().await.set_client_size(1, 80, 24);
        on_notice(&away, &notices, away_pane, quiet()).await;
        assert_eq!(
            desktop_pushes(&mut rx),
            vec![(1, "away".to_string(), away_pane)]
        );

        // The pane in front of it: nothing.
        on_notice(&here, &notices, here_pane, quiet()).await;
        assert_eq!(notices.mark_of(here_pane), None);
        assert!(desktop_pushes(&mut rx).is_empty());

        // The only window in the background: even the pane it shows.
        notices.set_focus(1, false);
        on_notice(&here, &notices, here_pane, quiet()).await;
        assert_eq!(
            desktop_pushes(&mut rx),
            vec![(1, "here".to_string(), here_pane)]
        );

        // Two windows, the second on "away" and focused: "away"'s pane is
        // in front of it, "here"'s goes to it although it is on another
        // session.
        notices.window_attached(2);
        notices.set_focus(2, true);
        away.lock().await.set_client_size(2, 80, 24);
        notices.clear(&[here_pane, away_pane]);
        on_notice(&away, &notices, away_pane, quiet()).await;
        on_notice(&here, &notices, here_pane, quiet()).await;
        assert_eq!(
            desktop_pushes(&mut rx),
            vec![(2, "here".to_string(), here_pane)]
        );
        assert_eq!(notices.mark_of(away_pane), None);
        assert_eq!(notices.mark_of(here_pane), Some(Mark::Done));

        for sess in [here, away] {
            let mut s = sess.lock().await;
            s.deleted = true;
            for pane in s.panes.values() {
                pane.kill();
            }
        }
    }

    /// The tick's half, on real panes with a made-up clock: a program
    /// that printed for 12 s and went quiet is published once, named; a
    /// shell at its prompt is not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_quiet_program_is_published_and_a_shell_at_its_prompt_is_not() {
        use crate::notices::Happened;
        let cfg = ply_config::Notify::default();
        let (tx, mut rx) = broadcast::channel(64);
        let t0 = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        let ms = |n: u64| t0 + std::time::Duration::from_millis(n);
        let busy = |p: &Pane| {
            let mut a = p.activity.lock().unwrap();
            for n in (0..=12_000).step_by(500) {
                a.output(ms(n));
            }
        };

        let prog = Pane::spawn_with(PaneId(1), 24, 80, tx.clone(), sleeper()).unwrap();
        // Until it execs, the child is a copy of this test.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while prog.status().process != "sleep" {
            assert!(std::time::Instant::now() < deadline, "sleep never ran");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        busy(&prog);
        assert!(prog.busy());
        assert_eq!(prog.check_quiet(ms(16_000), &cfg), None, "not quiet yet");
        let told = prog.check_quiet(ms(17_000), &cfg);
        assert_eq!(
            told,
            Some(Happened::Quiet {
                process: Some("sleep".into()),
                ms: 12_000
            })
        );
        assert!(!prog.busy());
        assert_eq!(prog.check_quiet(ms(30_000), &cfg), None, "once");
        let mut published = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let SessionEvent::Notice { pane, what } = ev {
                published.push((pane, what));
            }
        }
        assert_eq!(published, vec![(PaneId(1), told.unwrap())]);

        // `sh` with nothing to do: the shell at its prompt.
        let mut sh = Pane::spawn_with(
            PaneId(2),
            24,
            80,
            tx.clone(),
            SpawnOpts {
                argv_override: Some(vec!["/bin/sh".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        sh.shell = true;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        // At its prompt, and the prompt printed (its own output must not
        // land among the made-up times).
        while !sh.status().idle || sh.seq() == 0 {
            assert!(std::time::Instant::now() < deadline, "sh never idle");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        busy(&sh);
        let alone = sh.activity.lock().unwrap().clone().check(ms(17_000), &cfg);
        assert!(alone.is_some(), "the times alone would tell it");
        assert_eq!(sh.check_quiet(ms(17_000), &cfg), None);
        assert!(!sh.busy(), "its stretch is over all the same");
        // Not the pane's own shell (`ply run sh`, or a shell started in
        // one), so never `idle`: a shell in front is still at a prompt.
        sh.shell = false;
        assert!(!sh.status().idle);
        let later = |n: u64| ms(60_000 + n);
        {
            let mut a = sh.activity.lock().unwrap();
            for n in (0..=12_000).step_by(500) {
                a.output(later(n));
            }
        }
        assert_eq!(sh.check_quiet(later(17_000), &cfg), None);
        for p in [&prog, &sh] {
            p.kill();
        }
    }

    /// A session with `windows` and nothing running: what `remove_pane`
    /// works on is the layout and the side maps, not the processes.
    pub(crate) fn bare_session(windows: Vec<Window>) -> Session {
        Session {
            name: "bare".into(),
            windows,
            active: 0,
            panes: HashMap::new(),
            cols: 80,
            rows: 24,
            events_tx: broadcast::channel(16).0,
            pane_names: HashMap::new(),
            deleted: false,
            client_sizes: HashMap::new(),
            client_focus: HashMap::new(),
            last_used: 0,
            layout_pending: false,
            created_locked: false,
            returns: HashMap::new(),
        }
    }

    pub(crate) fn tab(name: &str, first: u64) -> Window {
        Window::with_defaults(name.into(), PaneId(first), &ply_config::Layout::default())
    }

    /// A pane that exits while its tab stays takes its label with it, tiled
    /// or floating, and a float's "go back here" moves to a pane still in
    /// the tab, as a tiled pane's does. Before, both labels were kept, saved
    /// and sent in every layout for the session's life, and the float's
    /// return entry stayed for good.
    #[test]
    fn a_pane_that_exits_takes_its_label_and_return_with_it() {
        let (a, b, f) = (PaneId(1), PaneId(2), PaneId(3));
        let mut w = tab("1", 1);
        assert!(w.tree.split(a, b, SplitDir::Vertical));
        w.floating.push(FloatPane {
            pane: f,
            rect: Rect::new(1, 1, 10, 5),
        });
        let mut s = bare_session(vec![w, tab("2", 4)]);
        for (p, n) in [(a, "a"), (b, "b"), (f, "f"), (PaneId(4), "d")] {
            s.pane_names.insert(p, n.into());
        }
        let back = RunReturn {
            clients: vec![(7, PaneId(4))],
            default: PaneId(4),
        };
        s.returns.insert(f, back.clone());

        assert!(s.remove_pane(f));
        assert!(!s.pane_names.contains_key(&f), "the float's label kept");
        assert_eq!(s.returns.get(&a), Some(&back), "the float's return lost");
        assert!(!s.returns.contains_key(&f), "the float's return kept");

        assert!(s.remove_pane(b));
        assert!(
            !s.pane_names.contains_key(&b),
            "the tiled pane's label kept"
        );
        let left: Vec<&str> = {
            let mut v: Vec<&str> = s.pane_names.values().map(String::as_str).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(left, ["a", "d"]);
    }

    /// A label is kept only for a pane of the session, and only so long.
    #[test]
    fn a_label_is_kept_only_for_a_pane_and_only_so_long() {
        let (a, nowhere) = (PaneId(1), PaneId(77));
        let mut s = bare_session(vec![tab("1", 1)]);
        let (tx, _rx) = broadcast::channel(4);
        let p = Arc::new(Pane::spawn_with(a, 24, 80, tx, sleeper()).unwrap());
        s.panes.insert(a, p.clone());

        s.label_pane(nowhere, "ghost");
        assert!(s.pane_names.is_empty(), "a label for no pane was kept");

        s.label_pane(a, &format!("  {}  ", "é".repeat(10_000)));
        let kept = &s.pane_names[&a];
        assert_eq!(kept.chars().count(), PANE_LABEL_MAX);
        assert!(kept.chars().all(|c| c == 'é'));

        s.label_pane(a, "   ");
        assert!(
            s.pane_names.is_empty(),
            "an empty name takes the label away"
        );
        p.kill();
    }

    /// Moving a pane takes its label along (`detach_pane`), now that
    /// `remove_pane` forgets labels: even the last pane of a tab, whose
    /// label the window's removal used to drop before the move read it.
    #[tokio::test]
    async fn a_moved_pane_keeps_its_label() {
        let (tx, _rx) = broadcast::channel(16);
        let (a, b) = (PaneId(1), PaneId(2));
        let mut s = bare_session(vec![tab("1", 1), tab("2", 2)]);
        for id in [a, b] {
            let p = Pane::spawn_with(id, 24, 80, tx.clone(), sleeper()).unwrap();
            s.panes.insert(id, Arc::new(p));
        }
        s.pane_names.insert(b, "logs".into());
        let (pane, name) = s.detach_pane(b).unwrap();
        assert_eq!(name.as_deref(), Some("logs"));
        assert!(!s.pane_names.contains_key(&b));
        pane.kill();
        for p in s.panes.values() {
            p.kill();
        }
    }

    /// `ply delete` of a live session: its windows are told (`Ended`), its
    /// marks go, and once its programs have exited nothing holds it any
    /// more: not its supervisor, not its periodic flush (and so not its
    /// panes, their pty masters and scrollback). Before, the supervisor
    /// waited for good on a last pane that never leaves the only tab.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_deleted_session_is_let_go_once_its_programs_exit() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let mux = Mux::shared(storage, test_image());
        let (sess, pane) = {
            let mut m = mux.lock().await;
            let sess = m.create_with("doomed", 24, 80, sleeper()).unwrap();
            let pane = sess.lock().await.focused();
            m.notices().set_mark(pane, ply_protocol::Mark::Done);
            (sess, pane)
        };
        let mut rx = sess.lock().await.events_tx.subscribe();
        let held = Arc::downgrade(&sess);
        drop(sess);
        assert!(mux.lock().await.delete("doomed").await.unwrap());
        assert_eq!(mux.lock().await.notices().mark_of(pane), None);
        let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Ok(SessionEvent::Ended) => return true,
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return false,
                }
            }
        })
        .await;
        assert_eq!(ended, Ok(true), "a window on it was never told");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while held.upgrade().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the deleted session is still held"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// `clear_all` lets go of every session it cleared, the same way.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cleared_sessions_are_let_go_once_their_programs_exit() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let mux = Mux::shared(storage, test_image());
        let held: Vec<_> = {
            let mut m = mux.lock().await;
            ["one", "two"]
                .into_iter()
                .map(|n| Arc::downgrade(&m.create_with(n, 24, 80, sleeper()).unwrap()))
                .collect()
        };
        mux.lock().await.clear_all().await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while held.iter().any(|w| w.upgrade().is_some()) {
            assert!(
                std::time::Instant::now() < deadline,
                "a cleared session is still held"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// A supervisor that fell behind finds the panes that died meanwhile
    /// and closes them; their marks go too, since their `PaneExit` may be
    /// what it missed. Before, a mark missed that way stayed for good.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lagged_supervisor_clears_the_marks_of_the_dead() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let notices = Arc::new(crate::notices::Notices::pinned(Default::default()));
        let (tx, rx) = broadcast::channel(1);
        let (live, dead) = (PaneId(1), PaneId(2));
        let mut s = bare_session(vec![tab("1", 1), tab("2", 2)]);
        s.events_tx = tx.clone();
        let quick = SpawnOpts {
            argv_override: Some(vec!["/usr/bin/true".into()]),
            ..Default::default()
        };
        s.panes.insert(
            live,
            Arc::new(Pane::spawn_with(live, 24, 80, tx.clone(), sleeper()).unwrap()),
        );
        let gone = Arc::new(Pane::spawn_with(dead, 24, 80, tx.clone(), quick).unwrap());
        s.panes.insert(dead, gone.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !gone.has_exited() {
            assert!(std::time::Instant::now() < deadline, "true never exited");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        notices.set_mark(dead, ply_protocol::Mark::Done);
        // Push its `PaneExit` out of the one-slot channel: the supervisor
        // starts lagged.
        for _ in 0..3 {
            let _ = tx.send(SessionEvent::Raise);
        }
        let sess = Arc::new(Mutex::new(s));
        tokio::spawn(supervisor(
            sess.clone(),
            std::sync::Weak::new(),
            storage,
            notices.clone(),
            rx,
        ));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while sess.lock().await.panes.contains_key(&dead) {
            assert!(std::time::Instant::now() < deadline, "the dead pane stayed");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(notices.mark_of(dead), None, "its mark outlived it");
        let s = sess.lock().await;
        for p in s.panes.values() {
            p.kill();
        }
    }

    /// The slow sweep, with its own clock: link targets no cell points at
    /// any more go from a pane's term, a rate-limit stamp past its limit
    /// goes, and a mark of a pane that is nowhere goes; what is still in
    /// use stays.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_slow_sweep_lets_go_of_what_is_no_longer_used() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(crate::storage::scratch(dir.path()));
        let mux = Arc::new(Mutex::new(
            Mux::new(storage, test_image())
                .with_notices(crate::notices::Notices::pinned(Default::default())),
        ));
        let sess = mux.lock().await.create_with("s", 4, 20, sleeper()).unwrap();
        let pane = sess.lock().await.panes.values().next().unwrap().clone();
        {
            let mut t = pane.term.lock().unwrap();
            // Scrollback is the user's, and so are its links: a short one
            // here, so the 300 links scroll out of it and then off.
            t.set_max_history(2);
            for n in 0..300 {
                t.feed(format!("\x1b]8;;https://x.test/{n}\x1b\\L\x1b]8;;\x1b\\\r\n").as_bytes());
            }
            t.feed(b"\x1b[H\x1b[2J");
            for _ in 0..8 {
                t.feed(b"\r\n");
            }
            assert_eq!(t.link_table().0, 300, "collected before the sweep");
        }
        let notices = mux.lock().await.notices();
        let t0 = std::time::Instant::now();
        assert!(notices.attention_due(pane.id, t0));
        notices.set_mark(pane.id, ply_protocol::Mark::Done);
        notices.set_mark(PaneId(999), ply_protocol::Mark::Done);

        sweep(&mux, t0 + std::time::Duration::from_secs(3600)).await;
        assert_eq!(pane.term.lock().unwrap().link_table().0, 0, "links kept");
        assert!(notices.attention_due(pane.id, t0), "the stamp was kept");
        assert_eq!(notices.mark_of(pane.id), Some(ply_protocol::Mark::Done));
        assert_eq!(notices.mark_of(PaneId(999)), None, "a nowhere pane's mark");
        pane.kill();
    }
}
