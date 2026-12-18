//! A terminal for a program under test: a pty of a given size, the
//! program's output through a `vt100` emulator into a screen grid, keys
//! written to it, the pty resized, the tty's modes read back. Knows
//! nothing about any one product - any terminal program can be driven
//! with it.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// How the terminal is made.
#[derive(Clone, Debug)]
pub struct TermOptions {
    pub rows: u16,
    pub cols: u16,
    /// Answer the status (`CSI 5 n`), cursor position (`CSI 6 n`) and
    /// device attributes (`CSI c`) questions as a real terminal does.
    /// `false`: a terminal that answers nothing - a pane before its
    /// window shows.
    pub answer_queries: bool,
}

impl Default for TermOptions {
    fn default() -> Self {
        Self {
            rows: 24,
            cols: 80,
            answer_queries: true,
        }
    }
}

/// The emulator's side: answers the questions it is asked (when
/// answering), and counts them.
struct Responder {
    answer: bool,
    out: Vec<u8>,
    answered: usize,
}

impl vt100::Callbacks for Responder {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if !self.answer || i1.is_some() {
            return;
        }
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (c, first) {
            ('n', 5) => self.out.extend_from_slice(b"\x1b[0n"),
            ('n', 6) => {
                let (r, col) = screen.cursor_position();
                self.out
                    .extend_from_slice(format!("\x1b[{};{}R", r + 1, col + 1).as_bytes());
            }
            ('c', 0) => self.out.extend_from_slice(b"\x1b[?62;22c"),
            _ => return,
        }
        self.answered += 1;
    }
}

struct State {
    parser: vt100::Parser<Responder>,
    raw: Vec<u8>,
    /// Text looked for on every screen the program draws: (text, seen).
    watches: Vec<(String, bool)>,
    eof: bool,
}

impl State {
    fn check_watches(&mut self) {
        if self.watches.iter().all(|(_, seen)| *seen) {
            return;
        }
        let text = self.parser.screen().contents();
        for (w, seen) in &mut self.watches {
            if !*seen && text.contains(w.as_str()) {
                *seen = true;
            }
        }
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panicking test thread must not hide the screen from the dump.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A copy of the screen at one moment.
#[derive(Clone)]
pub struct Shot {
    screen: vt100::Screen,
}

impl Shot {
    /// Every row, trailing blanks cut, joined by `\n`.
    pub fn text(&self) -> String {
        let (rows, cols) = self.screen.size();
        (0..rows)
            .map(|r| self.region(r, 0, 1, cols).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Row `r` (0-based), trailing blanks cut.
    pub fn row(&self, r: u16) -> String {
        let (_, cols) = self.screen.size();
        self.region(r, 0, 1, cols).trim_end().to_string()
    }

    /// The text of `height` rows from `top`, columns `left..left+width`,
    /// one line per row; a blank cell is a space.
    pub fn region(&self, top: u16, left: u16, height: u16, width: u16) -> String {
        let mut out = String::new();
        for r in top..top.saturating_add(height) {
            if r > top {
                out.push('\n');
            }
            for c in left..left.saturating_add(width) {
                match self.screen.cell(r, c) {
                    Some(cell) if cell.is_wide_continuation() => {}
                    Some(cell) if cell.has_contents() => out.push_str(cell.contents()),
                    _ => out.push(' '),
                }
            }
        }
        out
    }

    pub fn contains(&self, s: &str) -> bool {
        self.screen.contents().contains(s)
    }

    /// The first (row, column) where `s` starts, searching row by row.
    pub fn find(&self, s: &str) -> Option<(u16, u16)> {
        let (rows, cols) = self.screen.size();
        (0..rows).find_map(|r| {
            let line = self.region(r, 0, 1, cols);
            line.find(s)
                .map(|byte| (r, line[..byte].chars().count() as u16))
        })
    }

    /// The cell at (row, column) is drawn as selected: a background colour
    /// or reverse video (a list's cursor row).
    pub fn highlighted(&self, row: u16, col: u16) -> bool {
        self.screen
            .cell(row, col)
            .is_some_and(|c| c.bgcolor() != vt100::Color::Default || c.inverse())
    }

    /// The first (row, column) where `s` starts within columns
    /// `left..left+width` (a pane), searching row by row.
    pub fn find_in(&self, s: &str, left: u16, width: u16) -> Option<(u16, u16)> {
        let (rows, _) = self.screen.size();
        (0..rows).find_map(|r| {
            let line = self.region(r, left, 1, width);
            line.find(s)
                .map(|byte| (r, left + line[..byte].chars().count() as u16))
        })
    }

    /// `s` is within columns `left..left+width` and its first cell is
    /// [`Self::highlighted`] (a list's cursor on it).
    pub fn selected_in(&self, s: &str, left: u16, width: u16) -> bool {
        self.find_in(s, left, width)
            .is_some_and(|(r, c)| self.highlighted(r, c))
    }

    /// The cursor's (row, column), 0-based.
    pub fn cursor(&self) -> (u16, u16) {
        self.screen.cursor_position()
    }

    /// The emulator's (rows, columns).
    pub fn size(&self) -> (u16, u16) {
        self.screen.size()
    }

    /// The program switched to the alternate screen and has not left it.
    pub fn alternate_screen(&self) -> bool {
        self.screen.alternate_screen()
    }

    /// (rows, columns) the program painted: the lowest row and the right-
    /// most column holding a character, a background colour or reverse
    /// video. A frame drawn for 80x24 in a 200x60 pane is (24, 80).
    pub fn painted_extent(&self) -> (u16, u16) {
        let (rows, cols) = self.screen.size();
        let (mut h, mut w) = (0, 0);
        for r in 0..rows {
            for c in 0..cols {
                let Some(cell) = self.screen.cell(r, c) else {
                    continue;
                };
                let inked = (cell.has_contents() && !cell.contents().trim().is_empty())
                    || cell.bgcolor() != vt100::Color::Default
                    || cell.inverse();
                if inked {
                    h = h.max(r + 1);
                    w = w.max(c + 1);
                }
            }
        }
        (h, w)
    }

    /// The screen for a failure message: numbered rows in a frame.
    pub fn dump(&self) -> String {
        let (rows, cols) = self.screen.size();
        let (cr, cc) = self.cursor();
        let mut out = format!(
            "screen {cols}x{rows}, cursor row {cr} col {cc}, alternate screen {}\n",
            self.alternate_screen()
        );
        let bar = format!("    +{}+\n", "-".repeat(cols as usize));
        out.push_str(&bar);
        for r in 0..rows {
            out.push_str(&format!("{r:>3} |{}|\n", self.region(r, 0, 1, cols)));
        }
        out.push_str(&bar);
        out
    }
}

/// The tty's line discipline as the program left it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TtyModes {
    /// The terminal echoes what is typed.
    pub echo: bool,
    /// Line by line (cooked); `false` with `echo` false is raw.
    pub canonical: bool,
}

impl TtyModes {
    pub fn is_raw(&self) -> bool {
        !self.echo && !self.canonical
    }
}

/// A program in a pty (see the module docs). Dropping it kills the
/// program if it still runs.
pub struct Term {
    label: String,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    shared: Arc<Shared>,
    started: Instant,
}

impl Term {
    /// Start `cmd` (its environment and directory set by the caller) in a
    /// new pty.
    pub fn spawn(label: &str, cmd: CommandBuilder, opts: &TermOptions) -> Term {
        let size = PtySize {
            rows: opts.rows,
            cols: opts.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(size).expect("open a pty");
        let child = pair
            .slave
            .spawn_command(cmd)
            .unwrap_or_else(|e| panic!("{label}: spawn: {e}"));
        // Only the program holds the slave: its exit ends our reads.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer = Arc::new(Mutex::new(pair.master.take_writer().expect("pty writer")));
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                parser: vt100::Parser::new_with_callbacks(
                    opts.rows,
                    opts.cols,
                    0,
                    Responder {
                        answer: opts.answer_queries,
                        out: Vec::new(),
                        answered: 0,
                    },
                ),
                raw: Vec::new(),
                watches: Vec::new(),
                eof: false,
            }),
            changed: Condvar::new(),
        });
        let (sh, wr) = (shared.clone(), writer.clone());
        std::thread::Builder::new()
            .name(format!("scenario-read-{label}"))
            .spawn(move || {
                let mut buf = [0u8; 16384];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => 0,
                        Ok(n) => n,
                    };
                    let replies = {
                        let mut st = sh.lock();
                        if n == 0 {
                            st.eof = true;
                            sh.changed.notify_all();
                            return;
                        }
                        st.raw.extend_from_slice(&buf[..n]);
                        st.parser.process(&buf[..n]);
                        st.check_watches();
                        std::mem::take(&mut st.parser.callbacks_mut().out)
                    };
                    sh.changed.notify_all();
                    if !replies.is_empty() {
                        let mut w = wr.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = w.write_all(&replies);
                        let _ = w.flush();
                    }
                }
            })
            .expect("reader thread");
        Term {
            label: label.to_string(),
            master: pair.master,
            child,
            writer,
            shared,
            started: Instant::now(),
        }
    }

    /// Write bytes as typed (one write: the program may read them as one
    /// burst - use [`Self::keys`] for separate keys).
    pub fn send(&self, bytes: impl AsRef<[u8]>) {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(bytes.as_ref()).expect("write to the pty");
        w.flush().expect("flush the pty");
    }

    /// Each key its own write. A lone `Esc` is followed by a pause of 40 ms
    /// so it is read alone, not as the start of `Alt+<next key>` or an
    /// escape sequence - the one timing the protocol itself needs.
    pub fn keys(&self, keys: &[&str]) {
        for k in keys {
            self.send(k);
            if *k == crate::keys::ESC {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    }

    /// Type `text` one character per write.
    pub fn type_text(&self, text: &str) {
        let mut b = [0u8; 4];
        for c in text.chars() {
            self.send(c.encode_utf8(&mut b).as_bytes());
        }
    }

    /// Resize the pty (the program gets SIGWINCH) and the emulator.
    pub fn resize(&self, rows: u16, cols: u16) {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("resize the pty");
        self.shared.lock().parser.screen_mut().set_size(rows, cols);
    }

    /// The screen now.
    pub fn shot(&self) -> Shot {
        Shot {
            screen: self.shared.lock().parser.screen().clone(),
        }
    }

    /// Every byte the program wrote so far.
    pub fn raw(&self) -> Vec<u8> {
        self.shared.lock().raw.clone()
    }

    /// How many questions the terminal answered.
    pub fn answered(&self) -> usize {
        self.shared.lock().parser.callbacks().answered
    }

    /// Look for `text` on every screen drawn from now on; [`Self::seen`]
    /// says whether any had it - for "never shows" checks, which a single
    /// look at the end would miss.
    pub fn watch(&self, text: &str) {
        let mut st = self.shared.lock();
        st.watches.push((text.to_string(), false));
        st.check_watches();
    }

    pub fn seen(&self, text: &str) -> bool {
        self.shared
            .lock()
            .watches
            .iter()
            .any(|(w, seen)| w == text && *seen)
    }

    /// Wait until `pred` holds for the screen, checking at every output
    /// of the program; false at `timeout` or when the program's output
    /// ends first.
    pub fn try_wait_until(&self, timeout: Duration, pred: impl Fn(&Shot) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.lock();
        loop {
            let shot = Shot {
                screen: st.parser.screen().clone(),
            };
            if pred(&shot) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline || st.eof {
                return false;
            }
            st = self
                .shared
                .changed
                .wait_timeout(st, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// [`Self::try_wait_until`], panicking with `what`, the screen and
    /// the tty's modes when it does not hold in time.
    #[track_caller]
    pub fn wait_until(&self, what: &str, timeout: Duration, pred: impl Fn(&Shot) -> bool) {
        if !self.try_wait_until(timeout, pred) {
            panic!(
                "{}",
                self.failure(&format!("timed out after {timeout:?} waiting for: {what}"))
            );
        }
    }

    /// Wait until the screen shows `text`.
    #[track_caller]
    pub fn wait_text(&self, text: &str, timeout: Duration) {
        self.wait_until(&format!("the screen to show {text:?}"), timeout, |s| {
            s.contains(text)
        });
    }

    /// The program's output stays the same for `quiet` (no new byte),
    /// within `timeout`: the end of a redraw. For checks that something
    /// did NOT happen after an action - every positive check waits on its
    /// condition instead.
    pub fn settle(&self, quiet: Duration, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.lock();
        loop {
            let len = st.raw.len();
            let until = (Instant::now() + quiet).min(deadline);
            loop {
                let now = Instant::now();
                if now >= until || st.eof {
                    break;
                }
                st = self
                    .shared
                    .changed
                    .wait_timeout(st, until - now)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                if st.raw.len() != len {
                    break;
                }
            }
            if st.raw.len() == len || st.eof {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
    }

    /// The tty's echo / canonical flags now (read on the pty's master,
    /// which shares the slave's line discipline).
    #[track_caller]
    pub fn tty_modes(&self) -> TtyModes {
        self.try_tty_modes()
            .unwrap_or_else(|| panic!("tcgetattr: {}", std::io::Error::last_os_error()))
    }

    /// [`Self::tty_modes`]; `None` when the pty can no longer say.
    pub fn try_tty_modes(&self) -> Option<TtyModes> {
        let fd = self.master.as_raw_fd()?;
        // SAFETY: an all-zero termios is a valid value for tcgetattr to
        // fill; `fd` is the open master of this pty.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
            return None;
        }
        Some(TtyModes {
            echo: t.c_lflag & libc::ECHO != 0,
            canonical: t.c_lflag & libc::ICANON != 0,
        })
    }

    /// The program's pid.
    pub fn pid(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// Wait for the program to exit: its exit code, or `None` at
    /// `timeout`.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<u32> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Some(status.exit_code());
            }
            if Instant::now() >= deadline {
                return None;
            }
            // A poll of the child, not a wait for a condition the screen
            // could show: 20 ms between looks.
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A failure message: `what`, the label and age, the tty's modes and
    /// the screen.
    pub fn failure(&self, what: &str) -> String {
        let modes = self
            .try_tty_modes()
            .map_or_else(|| "unknown".into(), |m| format!("{m:?}"));
        let eof = self.shared.lock().eof;
        let screen = self.shot().dump();
        format!(
            "[{}] {what}\n{:.2?} after the start; tty {modes}; output ended: {eof}\n{screen}",
            self.label,
            self.started.elapsed(),
        )
    }

    /// Keep the raw output in `path` (for a failing scenario: replay it
    /// in a terminal with `cat`).
    pub fn save_raw(&self, path: &Path) {
        let _ = std::fs::write(path, self.raw());
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.wait_exit(Duration::from_secs(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, opts: &TermOptions) -> Term {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", script]);
        cmd.env_clear();
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("TERM", "xterm-256color");
        Term::spawn("sh", cmd, opts)
    }

    /// The screen, the tty's modes, the painted extent, a resize and the
    /// exit code, on a shell script instead of Kludge.
    #[test]
    fn a_program_in_the_pty_is_seen_as_a_terminal_sees_it() {
        let mut t = sh(
            r#"stty raw -echo; printf '\033[2;3Hhi\033[24;80Hz'; read -r _; stty sane; exit 7"#,
            &TermOptions {
                rows: 24,
                cols: 80,
                answer_queries: false,
            },
        );
        t.wait_until("hi and z drawn", Duration::from_secs(10), |s| {
            s.contains("hi") && s.contains("z")
        });
        let shot = t.shot();
        assert_eq!(shot.find("hi"), Some((1, 2)));
        assert_eq!(shot.painted_extent(), (24, 80));
        assert!(t.tty_modes().is_raw());
        t.resize(30, 100);
        assert_eq!(t.shot().size(), (30, 100));
        // Raw mode: no CR -> NL, so `read` needs the NL itself.
        t.send("\n");
        assert_eq!(t.wait_exit(Duration::from_secs(10)), Some(7));
    }

    /// An answering terminal answers the cursor-position question at the
    /// emulated cursor; a silent one does not.
    #[test]
    fn an_answering_terminal_answers_and_a_silent_one_does_not() {
        let script = r#"stty raw -echo; printf '\033[5;9H\033[6n'; r=$(dd bs=1 count=6 2>/dev/null); stty sane; printf '\r\ngot %s' "$(printf %s "$r" | tr -d '\033')"; sleep 5"#;
        let t = sh(script, &TermOptions::default());
        t.wait_text("got [5;9R", Duration::from_secs(10));
        assert_eq!(t.answered(), 1);
        let silent = sh(
            script,
            &TermOptions {
                answer_queries: false,
                ..TermOptions::default()
            },
        );
        assert!(silent.settle(Duration::from_millis(300), Duration::from_secs(5)));
        assert!(!silent.shot().contains("got") && silent.answered() == 0);
    }
}
