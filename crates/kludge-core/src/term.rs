use std::{
    io::{Read, Write},
    sync::mpsc,
    thread,
};

use crossterm::event::{Event, KeyCode, KeyModifiers};
use kludge_tab_api::SessionCtx;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::Span,
    widgets::{Block, Borders},
};
use tui_term::widget::PseudoTerminal;

pub struct TerminalPane {
    parser: vt100::Parser,
    rx: mpsc::Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    rows: u16,
    cols: u16,
    dead: bool,
}

/// The session's shell for the pty. Shell and cwd come from the
/// session, so a pty opened by a daemon client starts in the directory
/// that client was launched from rather than the server's; its
/// environment is the server's with the session's child env (the active
/// profile's `env` part) on top - a value overrides, an empty value
/// unsets.
fn shell_command(ctx: &SessionCtx) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(ctx.shell());
    cmd.cwd(ctx.cwd());
    for (k, v) in ctx.child_env() {
        if v.is_empty() {
            cmd.env_remove(&k);
        } else {
            cmd.env(&k, &v);
        }
    }
    cmd.env("TERM", "xterm-256color");
    cmd
}

impl TerminalPane {
    pub fn spawn(rows: u16, cols: u16, ctx: &SessionCtx) -> std::io::Result<Self> {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(io_err)?;

        let cmd = shell_command(ctx);
        let child = pair.slave.spawn_command(cmd).map_err(io_err)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().map_err(io_err)?;
        let writer = pair.master.take_writer().map_err(io_err)?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::Builder::new()
            .name("kludge-pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            })?;

        Ok(Self {
            parser: vt100::Parser::new(rows, cols, 0),
            rx,
            writer,
            master: pair.master,
            child,
            rows,
            cols,
            dead: false,
        })
    }

    /// Drain any pending output from the pty into the screen parser.
    /// Returns `(output, exited)`: whether any bytes arrived - the loop
    /// counts that as a change, or a running `uv sync` froze on screen
    /// once the settle window after the keystroke closed, while the
    /// process itself finished - and whether the child has exited so
    /// the pane should close.
    pub fn pump(&mut self) -> (bool, bool) {
        let mut output = false;
        loop {
            match self.rx.try_recv() {
                Ok(bytes) => {
                    self.parser.process(&bytes);
                    output = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.dead = true;
                    break;
                }
            }
        }
        if !self.dead {
            if let Ok(Some(_)) = self.child.try_wait() {
                self.dead = true;
            }
        }
        (output, self.dead)
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let border_style = if focused {
            Style::default().fg(Color::LightMagenta)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let title = if focused {
            Span::styled(
                " terminal - Esc to hide ",
                Style::default().fg(Color::LightMagenta).bold(),
            )
        } else {
            Span::styled(
                " terminal (` to focus) ",
                Style::default().fg(Color::DarkGray),
            )
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .border_style(border_style);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let rows = inner.height.max(1);
        let cols = inner.width.max(1);
        if rows != self.rows || cols != self.cols {
            self.resize(rows, cols);
        }

        // The shell's real cursor stands in for tui-term's painted one
        // (it is only placed while the terminal has the keys).
        let screen = self.parser.screen();
        let mut cursor = tui_term::widget::Cursor::default();
        cursor.hide();
        let term = PseudoTerminal::new(screen).cursor(cursor);
        frame.render_widget(term, inner);
        if focused && !screen.hide_cursor() {
            let (row, col) = screen.cursor_position();
            kludge_tab_api::place_cursor(frame, inner, inner.x + col, inner.y + row);
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.parser.screen_mut().set_size(rows, cols);
        self.rows = rows;
        self.cols = cols;
    }

    /// The screen's text (tests).
    #[cfg(test)]
    pub(crate) fn screen_text(&self) -> String {
        self.parser.screen().contents()
    }

    pub fn handle_event(&mut self, event: &Event) {
        if self.dead {
            return;
        }
        if let Event::Paste(text) = event {
            let bytes = paste_bytes(text, self.parser.screen().bracketed_paste());
            let _ = self.writer.write_all(&bytes);
            let _ = self.writer.flush();
            return;
        }
        let Event::Key(key) = event else { return };
        if !key.is_press() {
            return;
        }
        let bytes = key_to_bytes(key.code, key.modifiers);
        if bytes.is_empty() {
            return;
        }
        let _ = self.writer.write_all(&bytes);
        let _ = self.writer.flush();
    }
}

impl Drop for TerminalPane {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What a paste writes to the pty: wrapped in the bracketed-paste
/// markers when the program asked for them (a shell, vim), so it isn't
/// run line by line; `\n` becomes `\r`, the Enter a terminal sends.
fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let body = kludge_tab_api::paste_text(text).replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{body}\x1b[201~").into_bytes()
    } else {
        body.into_bytes()
    }
}

fn io_err<E: std::fmt::Display>(e: E) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

fn key_to_bytes(code: KeyCode, mods: KeyModifiers) -> Vec<u8> {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    let mut out: Vec<u8> = Vec::new();
    if alt {
        out.push(0x1b);
    }
    match code {
        KeyCode::Char(c) => {
            if ctrl {
                let upper = c.to_ascii_uppercase();
                if ('@'..='_').contains(&upper) {
                    out.push((upper as u8) & 0x1f);
                } else if c == ' ' {
                    out.push(0);
                } else {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Backspace => out.push(0x7f),
        KeyCode::Up => out.extend_from_slice(b"\x1b[A"),
        KeyCode::Down => out.extend_from_slice(b"\x1b[B"),
        KeyCode::Right => out.extend_from_slice(b"\x1b[C"),
        KeyCode::Left => out.extend_from_slice(b"\x1b[D"),
        KeyCode::Home => out.extend_from_slice(b"\x1b[H"),
        KeyCode::End => out.extend_from_slice(b"\x1b[F"),
        KeyCode::PageUp => out.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => out.extend_from_slice(b"\x1b[6~"),
        KeyCode::Delete => out.extend_from_slice(b"\x1b[3~"),
        KeyCode::Insert => out.extend_from_slice(b"\x1b[2~"),
        KeyCode::F(n) => {
            let seq: &[u8] = match n {
                1 => b"\x1bOP",
                2 => b"\x1bOQ",
                3 => b"\x1bOR",
                4 => b"\x1bOS",
                5 => b"\x1b[15~",
                6 => b"\x1b[17~",
                7 => b"\x1b[18~",
                8 => b"\x1b[19~",
                9 => b"\x1b[20~",
                10 => b"\x1b[21~",
                11 => b"\x1b[23~",
                12 => b"\x1b[24~",
                _ => b"",
            };
            out.extend_from_slice(seq);
        }
        _ => {}
    }
    if out.len() == 1 && alt {
        out.clear();
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_paste_reaches_the_pty_bracketed_when_the_program_asked() {
        assert_eq!(paste_bytes("a\nb", false), b"a\rb");
        assert_eq!(paste_bytes("a\r\nb", true), b"\x1b[200~a\rb\x1b[201~");
    }

    use super::*;

    /// `pump` reports output as it arrives and the exit when the shell
    /// ends - the loop paints on the first and closes the pane on the
    /// second. (A `uv sync` used to freeze on screen: output never
    /// counted as a change once the keystroke's settle window closed.)
    #[test]
    fn pump_reports_output_then_exit() {
        use crossterm::event::KeyEvent;
        let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
        let mut t = TerminalPane::spawn(10, 40, &ctx).expect("pty");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let wait = |t: &mut TerminalPane, want_exit: bool| -> bool {
            while std::time::Instant::now() < deadline {
                let (output, exited) = t.pump();
                if (want_exit && exited) || (!want_exit && output) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        for c in "echo marker-42\n".chars() {
            let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
            t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
        assert!(wait(&mut t, false), "output after the command");
        let mut seen = false;
        while std::time::Instant::now() < deadline && !seen {
            t.pump();
            seen = t.parser.screen().contents().contains("marker-42");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(seen, "the echo reached the screen");
        for c in "exit\n".chars() {
            let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
            t.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
        assert!(wait(&mut t, true), "exit reported");
    }

    /// The pty's shell gets the session's child env: a value is set, an
    /// empty value unsets, and `TERM` stays ours.
    #[test]
    fn the_shell_gets_the_session_child_env() {
        let ctx = SessionCtx::new(std::env::temp_dir(), "sh".into());
        ctx.set_child_env(vec![
            ("KLUDGE_TERM_T".into(), "from-profile".into()),
            ("HOME".into(), String::new()),
            ("TERM".into(), "dumb".into()),
        ]);
        let cmd = shell_command(&ctx);
        assert_eq!(
            cmd.get_env("KLUDGE_TERM_T"),
            Some(std::ffi::OsStr::new("from-profile"))
        );
        assert_eq!(cmd.get_env("HOME"), None, "empty = unset");
        assert_eq!(
            cmd.get_env("TERM"),
            Some(std::ffi::OsStr::new("xterm-256color"))
        );
        let other = SessionCtx::new(std::env::temp_dir(), "sh".into());
        assert_eq!(shell_command(&other).get_env("KLUDGE_TERM_T"), None);
    }
}
