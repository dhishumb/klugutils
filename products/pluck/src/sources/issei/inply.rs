//! Launches Pluck started in a Ply tab (3.16.0, `crate::ply`): the
//! "Running in Ply" rows at the top of Issei › Run. Each is the pane
//! `ply run` answered with, the session, the tab's title, and what was
//! launched; whether it still runs comes from `ply ls --json`, read every
//! `POLL` while the panel shows Issei (a pane that is gone has ended; one
//! `--keep` holds has ended too, its tab waiting for a key).
//!
//! `Ctrl+k` on a row runs `ply close-pane <id>`, only for these panes and
//! only once `ls` shows the pane with the title Pluck gave it
//! (`ply::close`): Ply sends it SIGHUP, and Issei stops its apps and puts
//! each `.env` back, as on SIGTERM. Pluck never signals the issei itself:
//! it is Ply's child, not Pluck's, and outlives Pluck (`pluck quit` and
//! the daemon's SIGTERM leave it running). Issei's own owner check keeps
//! the restore at start off it (its owner, the issei in the pane, is
//! alive).
//!
//! `Ctrl+g` on a row (or its detail) that runs or is held goes to it,
//! from Ply 3.2.0 (`ply::FOCUS`, 3.17.4): `ply focus-pane <id> --session
//! S --title T --json`, which makes its tab active and raises its
//! windows. A refusal is kept for the detail view; `no such pane` marks
//! the row ended (`refused`).
//!
//! A debug tab's row (3.47.0) also carries what its worker says
//! (`Note`): what it waits for, as the tag while it runs, and why the
//! flow failed, as the hint, with the app's last lines (Issei's `fail`
//! `tail`, masked by Issei) in its detail; with several apps failed,
//! the detail has each app's whole reason and lines, app by app.
//!
//! Kludge 8.19.1's one tab (`debug::run_one_tab`): Kludge alone in the
//! tab, starting the apps itself, so Pluck reads no events and the row
//! says only what `ply ls` shows: `in Kludge 3 m` while Kludge's pane
//! runs, `ended` once it is gone. `Ctrl+k` on it runs `kludge debug
//! (--project | --profile) <name> [--env e] --stop` (`debug::stop_one_tab`):
//! Issei gets one SIGTERM, Kludge waits for its `down`, and Kludge's pane
//! goes (closed by Pluck if it is still there 10 s later).
//!
//! On the editor route (3.47.0, `super::editor`) the row says where to
//! attach once the apps settled: `running, attach from your editor` as
//! its tag, each app's debugger (and the VS Code configuration to paste,
//! or the owner's own one to run) in its detail, where Ctrl+c copies the
//! configurations to paste.

use std::time::{Duration, Instant};

use super::debug::AppFail;
use super::editor::Attach;
use crate::ply::{self, PaneState};
use crate::sources::cli::took;

/// How often the panel re-reads `ply ls --json` while a launch runs.
pub const POLL: Duration = Duration::from_secs(2);
/// Most rows kept; past it the oldest that ended go.
pub const KEEP: usize = 16;

/// One launch in a Ply tab.
#[derive(Clone, Debug)]
pub struct PlyRun {
    /// The tab's title (`demo · local · run`): also how its pane is told
    /// from anyone else's.
    pub title: String,
    pub session: String,
    pub pane: u64,
    pub since: Instant,
    pub state: PaneState,
    /// When it was seen to end.
    pub ended: Option<Instant>,
    /// When `Ctrl+k` asked Ply to close it.
    pub stop_at: Option<Instant>,
    /// What Ply said when `Ctrl+g` could not go to it.
    pub refused: Option<String>,
    /// A debug tab's word while it runs (`waiting for api (1 of 2
    /// ready)`): its tag then.
    pub note: Option<String>,
    /// Why its debug flow failed (Kludge not opened, or the launch
    /// failed): its hint, and in its detail.
    pub failed: Option<String>,
    /// Its debug worker saw the launch end (`down`, or its pane gone or
    /// a shell): over, whatever `ls` says of the pane.
    pub over: bool,
    /// Each `fail` Issei sent: its app, whole reason and last lines, as
    /// sent.
    pub fails: Vec<AppFail>,
    /// The editor route (3.47.0): Issei's editor, by name.
    pub editor: Option<String>,
    /// Where to attach from it, once the apps settled.
    pub attach: Option<Attach>,
    /// Kludge 8.19.1's one tab: the words that stop its launch
    /// (`debug::OneTab::stop`, run by `Ctrl+k`).
    pub kludge_stop: Option<Vec<String>>,
}

/// What a debug tab's worker says of its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The row's word while it runs; None: none any more.
    Says(Option<String>),
    /// The launch is over (`down` read, or its pane gone or a shell).
    Over,
    /// Why the flow failed (`debug::launch_failed` for `fail`s), and
    /// each `fail` with its app's last lines; `over`: the launch has
    /// ended too (else it runs on, without Kludge).
    Failed {
        why: String,
        fails: Vec<AppFail>,
        over: bool,
    },
    /// The editor route was taken (3.47.0): Issei's editor, by name.
    Route(String),
    /// Where to attach from the editor (no Kludge).
    Attach(Attach),
    /// Kludge 8.19.1's one tab: the words that stop its launch.
    OneTab(Vec<String>),
    /// `Ctrl+k` on a one-tab row: Kludge stopped the launch, or had none
    /// running (Ok, the footer line), or did not stop it (Err, Kludge's
    /// line: the row runs on).
    Stopped(Result<String, String>),
}

impl Note {
    /// The footer line for the tab titled `title`, if any.
    pub fn footer(&self, title: &str) -> Option<String> {
        match self {
            Note::Says(n) => n.as_ref().map(|n| format!("{title}: {n}")),
            Note::Over | Note::Route(_) => None,
            Note::Attach(a) => Some(format!("{title}: {}", a.said)),
            Note::OneTab(_) => Some(format!(
                "{title}: Kludge starts the apps in its tab and shows their output · Ctrl+k stops them"
            )),
            Note::Stopped(Ok(l) | Err(l)) => Some(l.clone()),
            Note::Failed { why, fails, .. } => {
                // The footer names the reason; a long path in it is cut
                // to its last parts (the whole is the row's detail).
                let why = &super::debug::short_paths(why);
                let n: usize = fails.iter().map(|f| f.tail.len()).sum();
                let whose = match (fails.len(), n) {
                    (_, 0) => return Some(format!("{title}: {why}")),
                    (1, 1) => "its last line".to_string(),
                    (1, n) => format!("its last {n} lines"),
                    _ => "their last lines".to_string(),
                };
                Some(format!("{title}: {why} ({whose}: Ctrl+o on its Run row)"))
            }
        }
    }
}

impl PlyRun {
    pub fn new(title: String, started: &ply::Started) -> PlyRun {
        PlyRun {
            title,
            session: started.session.clone(),
            pane: started.pane,
            since: Instant::now(),
            state: PaneState::Running { tab: started.tab },
            ended: None,
            stop_at: None,
            refused: None,
            note: None,
            failed: None,
            over: false,
            fails: Vec::new(),
            editor: None,
            attach: None,
            kludge_stop: None,
        }
    }

    /// Take in what its debug worker said.
    pub fn noted(&mut self, note: Note) {
        match note {
            Note::Says(n) => self.note = n,
            Note::Over => {
                self.note = None;
                self.over = true;
            }
            Note::Failed { why, fails, over } => {
                self.note = None;
                self.failed = Some(why);
                self.fails = fails;
                self.over |= over;
            }
            Note::Route(e) => self.editor = Some(e),
            Note::Attach(a) => {
                self.note = None;
                self.attach = Some(a);
            }
            Note::OneTab(stop) => self.kludge_stop = Some(stop),
            // Not ended: the row runs on, and Ctrl+k can be pressed again.
            Note::Stopped(Err(_)) => self.stop_at = None,
            Note::Stopped(Ok(_)) => {}
        }
    }

    /// Whether `Ctrl+g` can go to it: it runs, or its tab is held.
    pub fn reachable(&self) -> bool {
        matches!(
            self.state,
            PaneState::Running { .. } | PaneState::Held { .. }
        )
    }

    /// `focus-pane` went there: where its tab is now.
    pub fn focused(&mut self, at: &ply::Started) {
        self.refused = None;
        self.state = match self.state {
            PaneState::Held { .. } => PaneState::Held { tab: at.tab },
            _ => PaneState::Running { tab: at.tab },
        };
    }

    /// `focus-pane` refused: kept for the detail; a pane that is gone has
    /// ended. True when it was just seen to end.
    pub fn refused_by(&mut self, why: &ply::FocusRefused) -> bool {
        self.refused = Some(why.said.clone());
        if !why.gone {
            return false;
        }
        let was = self.running();
        self.state = PaneState::Gone;
        if was {
            self.ended = Some(Instant::now());
        }
        was
    }

    pub fn running(&self) -> bool {
        matches!(self.state, PaneState::Running { .. })
    }

    /// `in Ply demo · tab 2 · pane 7`.
    pub fn hint(&self) -> String {
        if let Some(why) = &self.failed {
            return why.clone();
        }
        match &self.state {
            PaneState::Running { tab } | PaneState::Held { tab } => format!(
                "in Ply {} · tab {} · pane {}",
                self.session,
                tab + 1,
                self.pane
            ),
            PaneState::Gone => format!("in Ply {} · its tab is gone", self.session),
        }
    }

    /// `running 3 m 5 s`, `stopping…`, `ended · 12 m`, `ended · held`.
    pub fn tag(&self) -> String {
        let runs = self.running() && !self.over;
        match (&self.failed, &self.note) {
            (Some(_), _) if !runs => return "failed".into(),
            (Some(_), _) if self.stop_at.is_none() && self.editor.is_some() => {
                return "running, nothing to attach to".into();
            }
            (Some(_), _) if self.stop_at.is_none() => return "running, Kludge not opened".into(),
            (None, Some(n)) if runs && self.stop_at.is_none() => return n.clone(),
            (None, None) if runs && self.stop_at.is_none() && self.attach.is_some() => {
                return self
                    .attach
                    .as_ref()
                    .map(|a| a.tag.clone())
                    .unwrap_or_default();
            }
            (None, _) if self.over && self.running() => return "ended".into(),
            _ => {}
        }
        match (&self.state, self.stop_at) {
            (PaneState::Running { .. }, Some(_)) => "stopping…".into(),
            // Kludge 8.19.1's one tab: what Pluck sees is Kludge's pane.
            (PaneState::Running { .. }, None) if self.kludge_stop.is_some() => {
                format!("in Kludge {}", took(self.since.elapsed()))
            }
            (PaneState::Running { .. }, None) => {
                format!("running {}", took(self.since.elapsed()))
            }
            (PaneState::Held { .. }, _) => "ended · its tab is held".into(),
            (PaneState::Gone, _) => match self.ended {
                Some(e) => format!("ended · ran {}", took(e.duration_since(self.since))),
                None => "ended".into(),
            },
        }
    }

    /// Its detail view (`focus`: Ply can go to it, 3.2.0 or later).
    pub fn text(&self, focus: bool) -> String {
        let mut t = format!(
            "{}\n\nsession     {}\npane        {}\nstate       {}\nstarted     {} ago\n",
            self.title,
            self.session,
            self.pane,
            self.tag(),
            took(self.since.elapsed())
        );
        if let PaneState::Running { tab } | PaneState::Held { tab } = &self.state {
            t.push_str(&format!("tab         {}\n", tab + 1));
        }
        t.push_str(match self.state {
            PaneState::Running { .. } if self.kludge_stop.is_some() => {
                "\nKludge runs the apps in this tab (Issei in the background) and shows their \
                 output.\nCtrl+k stops them (kludge debug ... --stop): Issei gets one SIGTERM, \
                 stops the apps and puts each .env back, and Kludge's tab closes. Closing the \
                 tab stops them too.\n"
            }
            PaneState::Running { .. } => {
                "\nCtrl+k stops it: Ply sends its pane SIGHUP, and Issei stops the apps and puts \
                 each .env back.\n"
            }
            PaneState::Held { .. } => {
                "\nIt has ended; Ply holds its tab until a key is pressed there. Ctrl+k closes \
                 the tab.\n"
            }
            PaneState::Gone => "\nIt has ended and its tab is gone.\n",
        });
        if focus && self.reachable() {
            t.push_str("Ctrl+g goes to it: its tab, in the window open (or a new one).\n");
        }
        if let Some(why) = &self.refused {
            t.push_str(&format!("\nPly did not go to it: {why}\n"));
        }
        if let Some(n) = &self.note {
            t.push_str(&format!("\nDebug: {n}\n"));
        }
        if let Some(a) = &self.attach {
            t.push_str(&format!("\n{}", a.detail));
        }
        if let Some(why) = &self.failed {
            t.push_str(&format!("\nDebug failed: {why}\n"));
        }
        match self.fails.as_slice() {
            [] => {}
            [one] => {
                if !one.tail.is_empty() {
                    t.push_str("\nIts last lines, as Issei sent them (secrets masked):\n");
                    for l in &one.tail {
                        t.push_str(&format!("  {l}\n"));
                    }
                }
            }
            many => {
                t.push_str(&format!(
                    "\n{} failures, app by app, with the last lines Issei sent (secrets masked):\n",
                    many.len()
                ));
                for f in many {
                    t.push_str(&format!("\n{}\n", f.why()));
                    if f.tail.is_empty() {
                        t.push_str("  (no lines sent)\n");
                    }
                    for l in &f.tail {
                        t.push_str(&format!("  {l}\n"));
                    }
                }
            }
        }
        t
    }

    /// What `ls` says of it now: true when it was just seen to end.
    pub fn update(&mut self, sessions: &[ply::Session]) -> bool {
        let was = self.running();
        self.state = ply::pane_state(sessions, &self.session, self.pane, &self.title);
        let ended = was && !self.running();
        if ended {
            self.ended = Some(Instant::now());
        }
        ended
    }
}

/// Keep at most `KEEP`: the oldest that ended go first.
pub fn trim(runs: &mut Vec<PlyRun>) {
    while runs.len() > KEEP {
        match runs.iter().position(|r| !r.running()) {
            Some(i) => {
                runs.remove(i);
            }
            None => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ply_run_reads_its_pane_from_the_listing() {
        let all = ply::sessions(ply::tests::LS).unwrap();
        let started = ply::Started {
            pane: 1,
            session: "demo".into(),
            tab: 1,
        };
        let mut r = PlyRun::new("demo · local · run".into(), &started);
        assert!(r.tag().starts_with("running "));
        assert!(!r.update(&all));
        assert_eq!(r.hint(), "in Ply demo · tab 2 · pane 1");
        // Its pane gone from the listing: ended, once.
        let mut gone = all.clone();
        gone[0].tabs.remove(1);
        assert!(r.update(&gone));
        assert!(!r.update(&gone));
        assert!(r.tag().starts_with("ended · ran "), "{}", r.tag());
        assert!(r.text(true).contains("its tab is gone"));
        assert!(!r.text(true).contains("Ctrl+g"), "nothing to go to");
        // Held by --keep.
        let mut held = PlyRun::new("quick".into(), &ply::Started { pane: 2, ..started });
        held.update(&all);
        assert_eq!(held.state, PaneState::Held { tab: 2 });
        assert!(held.text(false).contains("Ctrl+k closes the tab"));
        assert!(!held.text(false).contains("Ctrl+g"), "below Ply 3.2.0");
        assert!(held.text(true).contains("Ctrl+g goes to it"));
        let mut many: Vec<PlyRun> = (0..KEEP + 3).map(|_| held.clone()).collect();
        many[0].state = PaneState::Running { tab: 0 };
        trim(&mut many);
        assert_eq!(many.len(), KEEP);
        assert!(many[0].running(), "a running one is never dropped");
    }

    #[test]
    fn a_debug_tabs_row_says_what_it_waits_for_and_why_it_failed() {
        let started = ply::Started {
            pane: 4,
            session: "debug".into(),
            tab: 0,
        };
        let mut r = PlyRun::new("debug - acme".into(), &started);
        let waiting = Note::Says(Some("waiting for acme-worker (2 of 3 ready)".into()));
        assert_eq!(
            waiting.footer("debug - acme").as_deref(),
            Some("debug - acme: waiting for acme-worker (2 of 3 ready)")
        );
        r.noted(waiting);
        assert_eq!(r.tag(), "waiting for acme-worker (2 of 3 ready)");
        assert_eq!(r.hint(), "in Ply debug · tab 1 · pane 4");
        assert!(
            r.text(true)
                .contains("\nDebug: waiting for acme-worker (2 of 3 ready)\n")
        );
        // Kludge not opened: the launch runs on.
        r.noted(Note::Failed {
            why: "Kludge not opened: no debugger is listening".into(),
            fails: Vec::new(),
            over: false,
        });
        assert_eq!(r.tag(), "running, Kludge not opened");
        assert_eq!(r.hint(), "Kludge not opened: no debugger is listening");
        // The launch failed, its last lines with it.
        let failed = Note::Failed {
            why: "the launch failed: acme-worker: no venv".into(),
            fails: vec![fail(
                "acme-worker",
                "no venv",
                &["Traceback", "TOKEN=********"],
            )],
            over: true,
        };
        assert_eq!(
            failed.footer("debug - acme").as_deref(),
            Some(
                "debug - acme: the launch failed: acme-worker: no venv (its last 2 lines: Ctrl+o on its Run row)"
            )
        );
        r.noted(failed);
        assert_eq!(r.tag(), "failed", "over, whatever ls says of the pane");
        let t = r.text(true);
        assert!(t.contains("\nDebug failed: the launch failed: acme-worker: no venv\n"));
        assert!(t.contains(
            "\nIts last lines, as Issei sent them (secrets masked):\n  Traceback\n  TOKEN=********\n"
        ));
        assert!(!t.contains("\nDebug: waiting"), "the wait is over");
        // A launch over with nothing failed (a shell left in its pane).
        let mut ended = PlyRun::new("debug - b".into(), &started);
        ended.noted(Note::Over);
        assert_eq!(ended.tag(), "ended");
        assert_eq!(Note::Over.footer("debug - b"), None);
    }

    /// The editor route (3.47.0): the row says where to attach, and a
    /// flow with nothing to attach to does not name Kludge.
    #[test]
    fn an_editor_route_row_says_where_to_attach() {
        let started = ply::Started {
            pane: 4,
            session: "debug".into(),
            tab: 0,
        };
        let mut r = PlyRun::new("debug - acme".into(), &started);
        assert_eq!(Note::Route("VS Code".into()).footer("debug - acme"), None);
        r.noted(Note::Route("VS Code".into()));
        r.noted(Note::Says(Some("waiting for web (1 of 2 ready)".into())));
        let a = Attach {
            said: "2 debuggers listening; attach from VS Code (details: Ctrl+o on its Run row)"
                .into(),
            tag: "running, attach from your editor".into(),
            detail: "Attach from VS Code: ...\n".into(),
            paste: None,
        };
        assert_eq!(
            Note::Attach(a.clone()).footer("debug - acme").as_deref(),
            Some(
                "debug - acme: 2 debuggers listening; attach from VS Code (details: Ctrl+o on its Run row)"
            )
        );
        r.noted(Note::Attach(a));
        assert_eq!(r.tag(), "running, attach from your editor");
        assert_eq!(r.hint(), "in Ply debug · tab 1 · pane 4");
        let t = r.text(true);
        assert!(t.contains("\nAttach from VS Code: ...\n"), "{t}");
        assert!(!t.contains("Debug: waiting"), "the wait is over: {t}");
        r.noted(Note::Over);
        assert_eq!(r.tag(), "ended");
        let mut none = PlyRun::new("debug - b".into(), &started);
        none.noted(Note::Route("VS Code".into()));
        none.noted(Note::Failed {
            why: "nothing to attach to: no debugger is listening".into(),
            fails: Vec::new(),
            over: false,
        });
        assert_eq!(none.tag(), "running, nothing to attach to");
    }

    fn fail(app: &str, reason: &str, tail: &[&str]) -> AppFail {
        AppFail {
            app: Some(app.into()),
            reason: reason.into(),
            tail: tail.iter().map(|l| l.to_string()).collect(),
        }
    }

    /// One, two and three apps failed, with and without their lines: the
    /// footer and hint say `debug::launch_failed`'s line, the detail has
    /// each app's whole reason and its lines, app by app.
    #[test]
    fn several_apps_failed_are_in_the_detail_app_by_app() {
        let started = ply::Started {
            pane: 4,
            session: "debug".into(),
            tab: 0,
        };
        let long = "exited with code 1 before it was ready; python could not import a package (ModuleNotFoundError: No module named 'fastapi'): no venv";
        let all = [
            ("acme-api", long),
            ("api-vscode", "no venv"),
            ("acme-worker", "pre-flight: no .venv"),
        ];
        for n in 1..=3 {
            for tail in [true, false] {
                let fails: Vec<AppFail> = all[..n]
                    .iter()
                    .map(|(a, r)| {
                        let line = format!("{a} line 1");
                        let lines: &[&str] = if tail {
                            &[&line, "TOKEN=********"]
                        } else {
                            &[]
                        };
                        fail(a, r, lines)
                    })
                    .collect();
                let why = super::super::debug::launch_failed(&fails);
                let note = Note::Failed {
                    why: why.clone(),
                    fails,
                    over: true,
                };
                let footer = note.footer("debug - acme").unwrap();
                let after = match (n, tail) {
                    (_, false) => String::new(),
                    (1, true) => " (its last 2 lines: Ctrl+o on its Run row)".into(),
                    _ => " (their last lines: Ctrl+o on its Run row)".into(),
                };
                assert_eq!(footer, format!("debug - acme: {why}{after}"), "{n} {tail}");
                for (a, _) in &all[..n] {
                    assert!(footer.contains(&format!("{a}: ")), "{a} named: {footer}");
                }
                let mut r = PlyRun::new("debug - acme".into(), &started);
                r.noted(note);
                assert_eq!(r.hint(), why);
                assert_eq!(r.tag(), "failed");
                let t = r.text(true);
                assert!(t.contains(&format!("\nDebug failed: {why}\n")), "{t}");
                if n == 1 {
                    assert_eq!(
                        t.contains(
                            "\nIts last lines, as Issei sent them (secrets masked):\n  acme-api line 1\n  TOKEN=********\n"
                        ),
                        tail,
                        "{t}"
                    );
                    continue;
                }
                assert!(
                    t.contains(&format!(
                        "\n{n} failures, app by app, with the last lines Issei sent (secrets masked):\n"
                    )),
                    "{t}"
                );
                for (a, reason) in &all[..n] {
                    let group = if tail {
                        format!("\n{a}: {reason}\n  {a} line 1\n  TOKEN=********\n")
                    } else {
                        format!("\n{a}: {reason}\n  (no lines sent)\n")
                    };
                    assert!(t.contains(&group), "{a}, the whole reason: {t}");
                }
            }
        }
    }
}
