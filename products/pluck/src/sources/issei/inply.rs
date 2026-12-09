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
//! `tail`, masked by Issei) in its detail.

use std::time::{Duration, Instant};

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
    /// The app's last lines that Issei sent with the failure, as sent.
    pub tail: Vec<String>,
}

/// What a debug tab's worker says of its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The row's word while it runs; None: none any more.
    Says(Option<String>),
    /// The launch is over (`down` read, or its pane gone or a shell).
    Over,
    /// Why the flow failed, and the app's last lines; `over`: the
    /// launch has ended too (else it runs on, without Kludge).
    Failed {
        why: String,
        tail: Vec<String>,
        over: bool,
    },
}

impl Note {
    /// The footer line for the tab titled `title`, if any.
    pub fn footer(&self, title: &str) -> Option<String> {
        match self {
            Note::Says(n) => n.as_ref().map(|n| format!("{title}: {n}")),
            Note::Over => None,
            Note::Failed { why, tail, .. } if tail.is_empty() => Some(format!("{title}: {why}")),
            Note::Failed { why, tail, .. } => Some(format!(
                "{title}: {why} (its last {}: Enter on its row under Running in Ply)",
                if tail.len() == 1 {
                    "line".to_string()
                } else {
                    format!("{} lines", tail.len())
                }
            )),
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
            tail: Vec::new(),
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
            Note::Failed { why, tail, over } => {
                self.note = None;
                self.failed = Some(why);
                self.tail = tail;
                self.over |= over;
            }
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
            (Some(_), _) if self.stop_at.is_none() => return "running, Kludge not opened".into(),
            (None, Some(n)) if runs && self.stop_at.is_none() => return n.clone(),
            (None, _) if self.over && self.running() => return "ended".into(),
            _ => {}
        }
        match (&self.state, self.stop_at) {
            (PaneState::Running { .. }, Some(_)) => "stopping…".into(),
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
        if let Some(why) = &self.failed {
            t.push_str(&format!("\nDebug failed: {why}\n"));
        }
        if !self.tail.is_empty() {
            t.push_str("\nIts last lines, as Issei sent them (secrets masked):\n");
            for l in &self.tail {
                t.push_str(&format!("  {l}\n"));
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
        let mut r = PlyRun::new("debug: acme".into(), &started);
        let waiting = Note::Says(Some("waiting for acme-worker (2 of 3 ready)".into()));
        assert_eq!(
            waiting.footer("debug: acme").as_deref(),
            Some("debug: acme: waiting for acme-worker (2 of 3 ready)")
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
            tail: Vec::new(),
            over: false,
        });
        assert_eq!(r.tag(), "running, Kludge not opened");
        assert_eq!(r.hint(), "Kludge not opened: no debugger is listening");
        // The launch failed, its last lines with it.
        let failed = Note::Failed {
            why: "the launch failed: acme-worker: no venv".into(),
            tail: vec!["Traceback".into(), "TOKEN=********".into()],
            over: true,
        };
        assert_eq!(
            failed.footer("debug: acme").as_deref(),
            Some(
                "debug: acme: the launch failed: acme-worker: no venv (its last 2 lines: Enter on its row under Running in Ply)"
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
        let mut ended = PlyRun::new("debug: b".into(), &started);
        ended.noted(Note::Over);
        assert_eq!(ended.tag(), "ended");
        assert_eq!(Note::Over.footer("debug: b"), None);
    }
}
