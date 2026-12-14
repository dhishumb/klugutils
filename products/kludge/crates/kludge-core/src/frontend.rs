//! What a session needs from "a terminal", abstracted so the session
//! loop is written once.
//!
//! Two implementations:
//!
//! - [`LocalFrontend`] — a real tty in this process. Standalone mode
//!   (`kludge --standalone`).
//! - `WireFrontend` (in `server::session`) — a ratatui backend that
//!   ships cell diffs to an attached client, and bounces tty-bound work
//!   back to it.
//!
//! Keeping standalone on the same loop as the daemon is deliberate: a
//! separate legacy path would rot the moment the daemon path grew a
//! feature.

use std::io;
use std::io::{Stdout, Write, stdout};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use kludge_ipc::{ClientOp, NormalizingBackend, SessionId, SessionInfo};
use ratatui::Terminal;
use ratatui::backend::{Backend, CrosstermBackend};

use crate::app::App;

/// What the session switcher asks the server to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOp {
    /// Move this client to session `id` (it must be detached).
    Switch(SessionId),
    /// Start a session in `cwd` and move this client to it.
    New { cwd: std::path::PathBuf, shell: String },
    /// End session `id` (a detached one) for good.
    End(SessionId),
}

/// The answer standalone gives every [`SessionOp`].
pub const NEEDS_DAEMON: &str =
    "switching sessions needs the server: run kludge without --standalone";

/// Result of a [`ClientOp`] that ran against a real terminal.
#[derive(Debug, Clone, Default)]
pub struct OpOutcome {
    /// Child exited zero.
    pub success: bool,
    /// Captured stdout, for `FzfSelect`. `None` when cancelled.
    pub stdout: Option<String>,
}

pub trait Frontend {
    /// Paint the app. Skipped entirely while [`Frontend::attached`] is
    /// false — a detached session has nowhere to draw.
    fn draw(&mut self, app: &mut App) -> io::Result<()>;

    /// Wait up to `timeout` for the next input event.
    ///
    /// Returning `Ok(None)` means "nothing happened, keep looping" —
    /// the loop still ticks background work on every pass, which is how
    /// async results surface without a keystroke.
    fn next_event(&mut self, timeout: Duration) -> io::Result<Option<Event>>;

    /// True when an input event is already waiting, so
    /// [`Frontend::next_event`] would return it at once. The loop skips a
    /// frame for it (a held key outrunning the draws). Never blocks.
    fn input_pending(&mut self) -> bool {
        false
    }

    /// Run something that needs a real tty: suspend to a shell, run an
    /// installer, drive `fzf`.
    fn run_op(&mut self, op: ClientOp) -> io::Result<OpOutcome>;

    /// False when no client is currently painting this session.
    /// Detached sessions keep running; they just don't render.
    fn attached(&self) -> bool {
        true
    }

    /// True once after the client's connection ended (a pane closed, a
    /// client killed or quit) - not a switch to another session - or after
    /// a client that switched away from here disconnected while nobody is
    /// on this session (8.19.1). Clears on read; an attach clears it too.
    fn take_client_gone(&mut self) -> bool {
        false
    }

    /// True once when a full repaint is owed — after a client attaches
    /// or the terminal resized — so the shell draws even if nothing
    /// else changed. Clears on read.
    fn redraw_requested(&mut self) -> bool {
        false
    }

    /// A tab the client asked to bring forward (`ClientMsg::OpenTab`),
    /// with the targets to hand it (`Tab::open_target`), once. Standalone
    /// has no client to ask.
    fn take_open_tab(&mut self) -> Option<(String, Vec<String>)> {
        None
    }

    /// The files an edit-session client asked for (`ClientMsg::OpenFiles`,
    /// `kludge <file>`), once. Standalone has no client to ask.
    fn take_open_files(&mut self) -> Option<Vec<kludge_ipc::OpenFileTarget>> {
        None
    }

    /// The server's sessions, for the session switcher; `None` with no
    /// server (standalone: this process is the only session).
    fn sessions(&mut self) -> Option<Vec<SessionInfo>> {
        None
    }

    /// This session's id under the server.
    fn session_id(&self) -> Option<SessionId> {
        None
    }

    /// Ask the server to switch / start / end a session. `Ok` is the line
    /// the switcher shows; a switch finishes when the client answers (a
    /// refusal then arrives through [`Frontend::take_session_note`]).
    fn session_op(&mut self, _op: SessionOp) -> Result<String, String> {
        Err(NEEDS_DAEMON.into())
    }

    /// A note from the server about a switch that did not happen, once.
    fn take_session_note(&mut self) -> Option<String> {
        None
    }

    /// True once this frontend can never produce input again (the tty
    /// closed, or the session was told to shut down), so the loop
    /// should exit even though the user never pressed `q`.
    fn finished(&self) -> bool {
        false
    }

    /// Called once before the loop starts.
    fn enter(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Called once after the loop exits.
    fn leave(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Standalone mode's terminal: crossterm on stdout, behind the glyph
/// normalizer the same way a daemon session's `WireBackend` is.
pub type LocalTerminal = Terminal<NormalizingBackend<CrosstermBackend<Stdout>>>;

/// Standalone mode: a real terminal owned by this process.
pub struct LocalFrontend<'t> {
    terminal: &'t mut LocalTerminal,
}

impl<'t> LocalFrontend<'t> {
    pub fn new(terminal: &'t mut LocalTerminal) -> Self {
        Self { terminal }
    }
}

impl Frontend for LocalFrontend<'_> {
    fn draw(&mut self, app: &mut App) -> io::Result<()> {
        self.terminal.draw(|frame| app.render(frame))?;
        Ok(())
    }

    fn next_event(&mut self, timeout: Duration) -> io::Result<Option<Event>> {
        if event::poll(timeout)? {
            Ok(Some(event::read()?))
        } else {
            Ok(None)
        }
    }

    fn input_pending(&mut self) -> bool {
        event::poll(Duration::ZERO).unwrap_or(false)
    }

    fn run_op(&mut self, op: ClientOp) -> io::Result<OpOutcome> {
        match op {
            ClientOp::SuspendAndRun {
                program,
                args,
                cwd,
                env,
            } => {
                let success = suspend_and_run(self.terminal, &program, &args, &cwd, &env)?;
                Ok(OpOutcome {
                    success,
                    stdout: None,
                })
            }
            ClientOp::ShellSuspend { shell, cwd, env } => {
                let success = suspend_to_shell(self.terminal, &shell, &cwd, &env)?;
                Ok(OpOutcome {
                    success,
                    stdout: None,
                })
            }
            ClientOp::FzfSelect {
                producer,
                fzf_args,
                cwd,
            } => {
                let sel = run_fzf(self.terminal, &producer, &fzf_args, &cwd)?;
                Ok(OpOutcome {
                    success: sel.is_some(),
                    stdout: sel,
                })
            }
        }
    }

    fn enter(&mut self) -> io::Result<()> {
        // Ask the terminal to deliver paste events through crossterm
        // instead of replaying each character as a fast keystroke
        // burst. HTTP / chat / editor input handlers consume these via
        // `Event::Paste(text)`. Failing to enable just means the
        // terminal stays in keystroke mode — not fatal.
        let _ = execute!(stdout(), crossterm::event::EnableBracketedPaste);
        Ok(())
    }

    fn leave(&mut self) -> io::Result<()> {
        let _ = execute!(stdout(), crossterm::event::DisableBracketedPaste);
        Ok(())
    }
}

/// Tear down the TUI, run a child to completion (with the session's
/// child `env` on top of this process's), put the TUI back.
pub fn suspend_and_run<B: Backend<Error = io::Error>>(
    terminal: &mut Terminal<B>,
    program: &str,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> io::Result<bool> {
    suspend_and_run_with(terminal, program, args, cwd, env, None)
}

/// What `!` prints before the shell starts. The subshell looks like the
/// terminal kludge was started from and no kludge key (`Esc`, `q`)
/// reaches it, so it says how to come back.
pub const SHELL_BANNER: &str =
    "kludge is suspended: this is a shell. Type `exit` (or press Ctrl-D) to go back to kludge.";

/// `!`: suspend to the session's `$SHELL`, saying first how to return
/// ([`SHELL_BANNER`]).
pub fn suspend_to_shell<B: Backend<Error = io::Error>>(
    terminal: &mut Terminal<B>,
    shell: &str,
    cwd: &Path,
    env: &[(String, String)],
) -> io::Result<bool> {
    suspend_and_run_with(terminal, shell, &[], cwd, env, Some(SHELL_BANNER))
}

fn suspend_and_run_with<B: Backend<Error = io::Error>>(
    terminal: &mut Terminal<B>,
    program: &str,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
    banner: Option<&str>,
) -> io::Result<bool> {
    disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen)?;
    if let Some(banner) = banner {
        let mut out = stdout();
        let _ = writeln!(out, "\n{banner}\n");
        let _ = out.flush();
    }

    let mut cmd = Command::new(program);
    kludge_tab_api::apply_env(&mut cmd, env);
    let exit_status = cmd.args(args).current_dir(cwd).status();
    let success = matches!(&exit_status, Ok(s) if s.success());

    // Re-enter alt screen + raw mode. If either fails, the controlling
    // tty is gone (e.g. the user closed the terminal pane while the
    // child shell was still running). Bail out instead of letting the
    // main loop spin in a half-broken state, which would keep the
    // storage lock held and prevent the next launch from starting.
    if let Err(e) = enable_raw_mode() {
        eprintln!(
            "kludge: tty raw-mode unavailable after `!` ({e}); shell must \
             have detached. Exiting cleanly so the storage lock is released."
        );
        return Err(io::Error::other(format!("tty lost after suspend: {e}")));
    }
    if let Err(e) = execute!(stdout(), EnterAlternateScreen) {
        let _ = disable_raw_mode();
        eprintln!(
            "kludge: alt-screen unavailable after `!` ({e}); shell must \
             have detached. Exiting cleanly so the storage lock is released."
        );
        return Err(io::Error::other(format!("tty lost after suspend: {e}")));
    }
    // Re-arm bracketed paste — entering the alt-screen on the return
    // trip from a child process drops it.
    let _ = execute!(stdout(), crossterm::event::EnableBracketedPaste);
    terminal.clear()?;
    Ok(success)
}

/// Tear down the TUI, run `producer | fzf`, restore, return the pick.
pub fn run_fzf<B: Backend<Error = io::Error>>(
    terminal: &mut Terminal<B>,
    producer: &[String],
    fzf_args: &[String],
    cwd: &Path,
) -> io::Result<Option<String>> {
    if producer.is_empty() {
        return Ok(None);
    }
    disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen)?;

    let result = run_fzf_inner(producer, fzf_args, cwd);

    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    let _ = execute!(stdout(), crossterm::event::EnableBracketedPaste);
    terminal.clear()?;
    result
}

/// The tty-free half of [`run_fzf`], so the client can reuse it without
/// owning a ratatui terminal.
pub fn run_fzf_inner(
    producer: &[String],
    fzf_args: &[String],
    cwd: &Path,
) -> io::Result<Option<String>> {
    let mut left = Command::new(&producer[0])
        .args(&producer[1..])
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let Some(left_out) = left.stdout.take() else {
        let _ = left.wait();
        return Ok(None);
    };

    let fzf = Command::new("fzf")
        .args(fzf_args)
        .current_dir(cwd)
        .stdin(Stdio::from(left_out))
        .stdout(Stdio::piped())
        .spawn();

    let fzf = match fzf {
        Ok(c) => c,
        Err(e) => {
            let _ = left.kill();
            let _ = left.wait();
            return Err(e);
        }
    };

    let out = fzf.wait_with_output()?;
    let _ = left.wait();
    if !out.status.success() {
        // Non-zero is the normal "user pressed Esc" path.
        return Ok(None);
    }
    let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok((!picked.is_empty()).then_some(picked))
}
