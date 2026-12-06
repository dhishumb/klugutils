//! Desktop notices: what a window does with `ServerMsg::Notice`, a
//! command finishing or a program asking for attention in a pane nobody
//! is looking at. plyd decides that one should go up and sends it to one
//! window; this puts it on the desktop.
//!
//! - **macOS:** `osascript`'s `display notification`. The text goes in as
//!   arguments to a fixed script (`on run argv`), never spliced into the
//!   script, so nothing a program prints can become AppleScript.
//!   Notification Center lists these under Script Editor; macOS asks once
//!   whether Script Editor may notify, the first time one is sent.
//! - **Linux:** `notify-send`, when it is installed; nothing otherwise.
//!
//! Never in the way: the command runs on a thread of its own with its
//! output thrown away, is killed if it hasn't finished in
//! `RUN_TIMEOUT`, only `MAX_IN_FLIGHT` run at once, and at most
//! `MAX_PER_MINUTE` go up a minute — the rest are dropped (their marks
//! still show on the tabs). Any failure is logged and forgotten.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ply_protocol::{Notice, NoticeKind};

const RUN_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IN_FLIGHT: usize = 2;
const MAX_PER_MINUTE: usize = 6;
/// A command line longer than this is cut with `…`.
const CMD_MAX: usize = 60;

/// Runs the notifier program. The real one spawns it; tests record.
pub trait Runner: Send + Sync {
    fn run(&self, program: &str, args: &[String]);
}

/// Spawns the program detached from the window's stdio and reaps it.
pub struct SystemRunner {
    in_flight: Arc<AtomicUsize>,
    timeout: Duration,
}

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[String]) {
        if self.in_flight.load(Ordering::Acquire) >= MAX_IN_FLIGHT {
            tracing::debug!(program, "desktop notice dropped: others still running");
            return;
        }
        let child = std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!(program, error = %e, "desktop notice not sent");
                return;
            }
        };
        let in_flight = self.in_flight.clone();
        let timeout = self.timeout;
        in_flight.fetch_add(1, Ordering::AcqRel);
        let spawned = std::thread::Builder::new()
            .name("ply-notice".into())
            .spawn(move || {
                let deadline = Instant::now() + timeout;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) if Instant::now() >= deadline => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
                in_flight.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            // No thread to reap it: it is reaped when the window exits.
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Which notifier this platform has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    /// Linux and the BSDs: `notify-send`, at this path.
    NotifySend,
    None,
}

impl Platform {
    fn here() -> (Self, Option<String>) {
        if cfg!(target_os = "macos") {
            return (Platform::MacOs, Some("/usr/bin/osascript".into()));
        }
        match which("notify-send") {
            Some(p) => (Platform::NotifySend, Some(p)),
            None => (Platform::None, None),
        }
    }
}

/// `name` on `$PATH`, if it is there and executable.
fn which(name: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        })
        .map(|p| p.to_string_lossy().into_owned())
}

/// The three lines of a notice: title, where it happened, and the
/// program's own words (empty for a finished command).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub title: String,
    pub place: String,
    pub body: String,
}

/// `42s`, `3m 12s`, `1h 4m`.
pub fn duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let mut t: String = s.chars().take(max - 1).collect();
        t.push('…');
        t
    } else {
        s.to_string()
    }
}

/// What a notice says: "✓ cargo test (3m 12s)" / "✗ cargo test — exit 1
/// (3m 12s)", or "• Claude Code" with the program's text; and where:
/// "work · tab 2 · pane 1", with the user's names when there are some.
pub fn text(n: &Notice) -> Text {
    let tab_num = (n.tab + 1).to_string();
    let tab = if n.tab_name.is_empty() || n.tab_name == tab_num {
        format!("tab {tab_num}")
    } else {
        n.tab_name.clone()
    };
    let pane = if n.pane_name.is_empty() {
        format!("pane {}", n.pane_index)
    } else {
        n.pane_name.clone()
    };
    let place = format!("{} · {tab} · {pane}", n.session);
    let (title, body) = match &n.kind {
        NoticeKind::Done { exit, secs, cmd } => {
            let what = if cmd.trim().is_empty() {
                "command finished".to_string()
            } else {
                cut(cmd.trim(), CMD_MAX)
            };
            let took = duration(*secs);
            let title = match exit {
                Some(c) if *c != 0 => format!("✗ {what} — exit {c} ({took})"),
                _ => format!("✓ {what} ({took})"),
            };
            (title, String::new())
        }
        NoticeKind::Attention { title, body } => {
            let t = if title.is_empty() {
                if body.is_empty() { "Bell" } else { "Ply" }
            } else {
                title.as_str()
            };
            (format!("• {t}"), body.clone())
        }
    };
    Text { title, place, body }
}

/// The program and arguments that show `t` on `platform`, `None` where
/// there is nothing to show it with.
pub fn command(platform: Platform, t: &Text, sound: bool) -> Option<Vec<String>> {
    match platform {
        Platform::MacOs => {
            let mut show = "display notification (item 1 of argv) with title (item 2 of argv) \
                            subtitle (item 3 of argv)"
                .to_string();
            if sound {
                show.push_str(" sound name \"Glass\"");
            }
            let mut args: Vec<String> = ["-e", "on run argv", "-e", &show, "-e", "end run", "--"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            // A banner with no text at all shows the title as its body.
            let body = if t.body.is_empty() {
                t.place.clone()
            } else {
                t.body.clone()
            };
            let subtitle = if t.body.is_empty() {
                String::new()
            } else {
                t.place.clone()
            };
            args.extend([body, t.title.clone(), subtitle]);
            Some(args)
        }
        Platform::NotifySend => {
            let body = if t.body.is_empty() {
                t.place.clone()
            } else {
                format!("{}\n{}", t.body, t.place)
            };
            let mut args = vec!["--app-name=Ply".to_string()];
            if sound {
                args.push("--hint=string:sound-name:complete".into());
            }
            args.extend(["--".to_string(), t.title.clone(), body]);
            Some(args)
        }
        Platform::None => None,
    }
}

/// One window's notifier.
pub struct Notifier {
    platform: Platform,
    program: Option<String>,
    runner: Box<dyn Runner>,
    sent: VecDeque<Instant>,
}

impl Notifier {
    /// The platform's notifier, run for real.
    pub fn system() -> Self {
        let (platform, program) = Platform::here();
        Self {
            platform,
            program,
            runner: Box::new(SystemRunner {
                in_flight: Arc::new(AtomicUsize::new(0)),
                timeout: RUN_TIMEOUT,
            }),
            sent: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub fn with(platform: Platform, program: &str, runner: Box<dyn Runner>) -> Self {
        Self {
            platform,
            program: Some(program.into()),
            runner,
            sent: VecDeque::new(),
        }
    }

    /// Show `n`, unless `[notify]` says not to or too many went up in the
    /// last minute. Returns whether it was handed to the notifier.
    pub fn notify(&mut self, n: &Notice, cfg: &ply_config::Notify, now: Instant) -> bool {
        if !cfg.enabled || !cfg.desktop {
            return false;
        }
        let Some(program) = self.program.as_deref() else {
            return false;
        };
        while self
            .sent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            self.sent.pop_front();
        }
        if self.sent.len() >= MAX_PER_MINUTE {
            tracing::debug!("desktop notice dropped: {MAX_PER_MINUTE} this minute already");
            return false;
        }
        let Some(args) = command(self.platform, &text(n), cfg.sound) else {
            return false;
        };
        self.sent.push_back(now);
        self.runner.run(program, &args);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ply_protocol::PaneId;
    use std::sync::Mutex;

    fn done(exit: i32, secs: u64, cmd: &str) -> Notice {
        Notice {
            session: "work".into(),
            tab: 1,
            tab_name: "2".into(),
            pane: PaneId(4),
            pane_index: 1,
            pane_name: String::new(),
            kind: NoticeKind::Done {
                exit: Some(exit),
                secs,
                cmd: cmd.into(),
            },
        }
    }

    /// A run: the program and its arguments.
    type Run = (String, Vec<String>);

    #[derive(Default, Clone)]
    struct Record(Arc<Mutex<Vec<Run>>>);

    impl Runner for Record {
        fn run(&self, program: &str, args: &[String]) {
            self.0.lock().unwrap().push((program.into(), args.to_vec()));
        }
    }

    #[test]
    fn what_a_notice_says() {
        let t = text(&done(0, 192, "cargo test"));
        assert_eq!(t.title, "✓ cargo test (3m 12s)");
        assert_eq!(t.place, "work · tab 2 · pane 1");
        assert_eq!(t.body, "");
        let t = text(&done(101, 42, ""));
        assert_eq!(t.title, "✗ command finished — exit 101 (42s)");
        let mut n = done(0, 3700, &"x".repeat(100));
        n.tab_name = "build".into();
        n.pane_name = "server".into();
        let t = text(&n);
        assert!(
            t.title.starts_with(&format!("✓ {}…", "x".repeat(59))),
            "{}",
            t.title
        );
        assert!(t.title.ends_with("(1h 1m)"));
        assert_eq!(t.place, "work · build · server");
        n.kind = NoticeKind::Attention {
            title: "Claude Code".into(),
            body: "Claude is waiting for your input".into(),
        };
        let t = text(&n);
        assert_eq!(
            (t.title.as_str(), t.body.as_str()),
            ("• Claude Code", "Claude is waiting for your input")
        );
        n.kind = NoticeKind::Attention {
            title: String::new(),
            body: String::new(),
        };
        assert_eq!(text(&n).title, "• Bell");
    }

    /// The text rides as arguments to a fixed script: quotes, backslashes
    /// and a leading dash in what a program printed stay text.
    #[test]
    fn the_macos_command_never_puts_text_in_the_script() {
        let mut n = done(1, 12, r#"-rf "x"\ & do shell script "rm""#);
        n.session = "a\"b".into();
        let t = text(&n);
        let args = command(Platform::MacOs, &t, false).unwrap();
        assert_eq!(
            &args[..7],
            &[
                "-e",
                "on run argv",
                "-e",
                "display notification (item 1 of argv) with title (item 2 of argv) subtitle (item 3 of argv)",
                "-e",
                "end run",
                "--",
            ]
        );
        assert_eq!(
            args[7], "a\"b · tab 2 · pane 1",
            "no body: the place is the body"
        );
        assert_eq!(args[8], t.title);
        assert_eq!(args[9], "");
        assert_eq!(args.len(), 10);
        let with_sound = command(Platform::MacOs, &t, true).unwrap();
        assert!(with_sound[3].ends_with(" sound name \"Glass\""));
    }

    #[test]
    fn the_linux_command_is_notify_send_with_the_text_after_dashes() {
        let mut n = done(0, 12, "make");
        n.kind = NoticeKind::Attention {
            title: "Claude Code".into(),
            body: "--help me".into(),
        };
        let args = command(Platform::NotifySend, &text(&n), false).unwrap();
        assert_eq!(
            args,
            vec![
                "--app-name=Ply".to_string(),
                "--".into(),
                "• Claude Code".into(),
                "--help me\nwork · tab 2 · pane 1".into(),
            ]
        );
        let args = command(Platform::NotifySend, &text(&n), true).unwrap();
        assert_eq!(args[1], "--hint=string:sound-name:complete");
        assert_eq!(command(Platform::None, &text(&n), false), None);
    }

    #[test]
    fn config_and_the_rate_limit_decide_what_runs() {
        let rec = Record::default();
        let mut nf = Notifier::with(Platform::MacOs, "/usr/bin/osascript", Box::new(rec.clone()));
        let cfg = ply_config::Notify::default();
        let t0 = Instant::now();
        let off = ply_config::Notify {
            enabled: false,
            ..cfg.clone()
        };
        assert!(!nf.notify(&done(0, 30, "a"), &off, t0));
        let quiet = ply_config::Notify {
            desktop: false,
            ..cfg.clone()
        };
        assert!(!nf.notify(&done(0, 30, "a"), &quiet, t0));
        assert!(rec.0.lock().unwrap().is_empty());
        for i in 0..MAX_PER_MINUTE {
            assert!(nf.notify(&done(0, 30, "a"), &cfg, t0 + Duration::from_secs(i as u64)));
        }
        assert!(
            !nf.notify(&done(0, 30, "a"), &cfg, t0 + Duration::from_secs(30)),
            "a flood is cut"
        );
        assert!(
            nf.notify(&done(0, 30, "a"), &cfg, t0 + Duration::from_secs(61)),
            "and recovers"
        );
        let runs = rec.0.lock().unwrap();
        assert_eq!(runs.len(), MAX_PER_MINUTE + 1);
        assert_eq!(runs[0].0, "/usr/bin/osascript");
    }

    /// Where there is no notifier, nothing is tried and nothing fails.
    #[test]
    fn no_notifier_is_quiet() {
        let rec = Record::default();
        let mut nf = Notifier {
            platform: Platform::None,
            program: None,
            runner: Box::new(rec.clone()),
            sent: VecDeque::new(),
        };
        assert!(!nf.notify(
            &done(0, 30, "a"),
            &ply_config::Notify::default(),
            Instant::now()
        ));
        assert!(rec.0.lock().unwrap().is_empty());
    }

    /// The real runner with a program that isn't there, and ones that
    /// hang: none blocks the caller, at most `MAX_IN_FLIGHT` run, and the
    /// hung ones are killed at the timeout (and reaped: none outlives the
    /// test).
    #[test]
    fn the_system_runner_never_blocks() {
        let r = SystemRunner {
            in_flight: Arc::new(AtomicUsize::new(0)),
            timeout: Duration::from_millis(300),
        };
        let t0 = Instant::now();
        r.run("/nonexistent/notifier", &[]);
        r.run("/bin/sleep", &["30".into()]);
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert_eq!(r.in_flight.load(Ordering::Acquire), 1);
        r.run("/bin/sleep", &["30".into()]);
        r.run("/bin/sleep", &["30".into()]);
        assert_eq!(r.in_flight.load(Ordering::Acquire), MAX_IN_FLIGHT, "capped");
        while r.in_flight.load(Ordering::Acquire) > 0 {
            assert!(t0.elapsed() < Duration::from_secs(5), "never killed");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
