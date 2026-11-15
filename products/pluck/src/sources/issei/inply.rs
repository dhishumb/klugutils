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
}
