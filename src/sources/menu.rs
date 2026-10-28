//! `pluck menu`: lines from a client's stdin, shown as a flat source until
//! one is picked or the panel closes (decision 6).
//!
//! The socket thread that received `Request::Menu` calls `submit`, hands
//! the UI an `Event::Menu` and blocks on the receiver; the panel answers
//! with `answer`. One menu is pending at a time: a new `submit` answers
//! the previous one `None` first. Every pending menu has a sequence
//! number, so a late answer for a replaced menu never reaches the new
//! one. The lines are never stored, pasted or logged.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use super::{Action, Source, SourceId};
use crate::app::Row;

pub struct Pending {
    pub seq: u64,
    pub lines: Vec<String>,
    pub prompt: Option<String>,
    reply: Sender<Option<String>>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static SEQ: AtomicU64 = AtomicU64::new(1);

fn pending() -> std::sync::MutexGuard<'static, Option<Pending>> {
    PENDING.lock().unwrap_or_else(|p| p.into_inner())
}

/// Make `lines` the pending menu, cancelling any earlier one. Returns its
/// sequence number and the receiver, which gets `Some(line)` for a pick
/// and `None` for a cancel.
pub fn submit(lines: Vec<String>, prompt: Option<String>) -> (u64, Receiver<Option<String>>) {
    let (reply, rx) = mpsc::channel();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let old = pending().replace(Pending {
        seq,
        lines,
        prompt,
        reply,
    });
    if let Some(old) = old {
        let _ = old.reply.send(None);
    }
    (seq, rx)
}

/// Answer the pending menu `seq` (if it is still the pending one).
pub fn answer(seq: u64, pick: Option<String>) {
    let mut p = pending();
    if p.as_ref().is_some_and(|p| p.seq == seq)
        && let Some(done) = p.take()
    {
        let _ = done.reply.send(pick);
    }
}

/// The pending menu as a source (the lines are copied; the reply stays
/// here).
pub fn current() -> Option<MenuSource> {
    pending()
        .as_ref()
        .map(|p| MenuSource::new(p.seq, p.lines.clone(), p.prompt.clone()))
}

/// The number of lines of the pending menu, for sizing the panel before
/// its first frame.
pub fn pending_len() -> Option<usize> {
    pending().as_ref().map(|p| p.lines.len())
}

pub struct MenuSource {
    pub seq: u64,
    lines: Vec<String>,
    prompt: Option<String>,
}

impl MenuSource {
    pub fn new(seq: u64, lines: Vec<String>, prompt: Option<String>) -> MenuSource {
        MenuSource { seq, lines, prompt }
    }
}

impl Source for MenuSource {
    fn id(&self) -> SourceId {
        SourceId::Menu
    }

    fn name(&self) -> &str {
        "Menu"
    }

    fn sections(&self) -> &[&str] {
        &[]
    }

    fn rows(&self, _section: usize, query: &str) -> Vec<Row> {
        let q = query.trim().to_lowercase();
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, l)| super::matches(l, &q))
            .map(|(i, l)| Row::Line {
                source: SourceId::Menu,
                text: l.clone(),
                hint: String::new(),
                id: i as u64,
            })
            .collect()
    }

    fn activate(&self, row: &Row) -> Action {
        match row {
            Row::Line {
                source: SourceId::Menu,
                text,
                ..
            } => Action::Pick(text.clone()),
            _ => Action::Nothing,
        }
    }

    /// `--prompt TEXT`, else a plain `Search`.
    fn hint(&self) -> String {
        self.prompt
            .clone()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| "Search".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pending slot is process-global; the steps run in one test so
    /// parallel tests cannot interleave.
    #[test]
    fn a_new_menu_cancels_the_old_and_answers_reach_only_their_own() {
        let (seq1, first) = submit(vec!["a".into(), "b".into()], Some("p".into()));
        assert_eq!(pending_len(), Some(2));
        let (seq2, second) = submit(vec!["c".into()], None);
        assert_eq!(first.recv().unwrap(), None, "replaced → cancelled");
        assert_ne!(seq1, seq2);
        // A late answer for the first menu is dropped.
        answer(seq1, Some("a".into()));
        assert!(second.try_recv().is_err());
        let src = current().unwrap();
        assert_eq!(src.seq, seq2);
        assert_eq!(src.hint(), "Search");
        answer(seq2, Some("c".into()));
        assert_eq!(second.recv().unwrap(), Some("c".into()));
        assert_eq!(pending_len(), None);
    }
}
