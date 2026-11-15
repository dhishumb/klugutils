//! `i` in Semantic / Ask: index the modal's root (the `!index`
//! equivalent) on the server's index queue, reporting per-file progress
//! for the footer.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
};

use kludge_agents::index::{IndexProgress, IndexStats};

use crate::index_queue::{IndexQueue, Request, Source};

/// A running index of one root. Dropping it only stops the progress
/// reports: the run itself finishes, so its work is kept.
pub struct IndexJob {
    pub root: PathBuf,
    pub progress: IndexProgress,
    rx: Receiver<IndexProgress>,
    done: Receiver<Result<IndexStats, String>>,
}

impl IndexJob {
    /// Queue a run of `root` on the server's index queue (one at a time
    /// with every other run), its progress and result reported here.
    pub fn spawn(queue: &Arc<IndexQueue>, root: PathBuf) -> IndexJob {
        let (tx, rx) = mpsc::channel();
        let (dtx, drx) = mpsc::channel();
        queue.push(
            Request::new(root.clone(), Source::Search)
                .with_progress(Arc::new(move |p| {
                    let _ = tx.send(p);
                }))
                .with_done(dtx),
        );
        IndexJob {
            root,
            progress: IndexProgress::default(),
            rx,
            done: drx,
        }
    }

    /// A job with no worker behind it (render tests).
    #[cfg(test)]
    pub fn stub(root: PathBuf) -> IndexJob {
        IndexJob {
            root,
            progress: IndexProgress::default(),
            rx: mpsc::channel().1,
            done: mpsc::channel().1,
        }
    }

    /// Drain progress. `Some` once the run is over; `changed` reports
    /// whether the progress moved.
    pub fn poll(&mut self, changed: &mut bool) -> Option<Result<IndexStats, String>> {
        while let Ok(p) = self.rx.try_recv() {
            *changed |= p != self.progress;
            self.progress = p;
        }
        match self.done.try_recv() {
            Ok(r) => {
                // The progress sent before the result.
                while let Ok(p) = self.rx.try_recv() {
                    *changed |= p != self.progress;
                    self.progress = p;
                }
                Some(r)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("indexing stopped".into())),
        }
    }

    /// The footer's line: `indexing 120/400 files`.
    pub fn status(&self) -> String {
        format!(
            "indexing {}/{} files",
            self.progress.done, self.progress.total
        )
    }
}
