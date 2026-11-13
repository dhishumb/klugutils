//! `i` in Semantic / Ask: index the modal's root (the `!index`
//! equivalent) on a worker, reporting per-file progress for the footer.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
};

use kludge_agents::index::{Index, IndexProgress, IndexStats};

/// Streamed from the indexing worker.
#[derive(Debug)]
pub enum IndexMsg {
    Progress(IndexProgress),
    Done(Result<IndexStats, String>),
}

/// A running index of one root. Dropping it only stops the progress
/// reports: the run itself finishes, so its work is kept.
pub struct IndexJob {
    pub root: PathBuf,
    pub progress: IndexProgress,
    rx: Receiver<IndexMsg>,
}

impl IndexJob {
    /// Index `root` on a std thread (`index_repo` `block_on`s).
    pub fn spawn(index: Arc<Index>, root: PathBuf) -> IndexJob {
        let (tx, rx) = mpsc::channel();
        let r = root.clone();
        super::spawn_named("kludge-search-index", move || {
            kludge_tab_api::qos::background_work();
            let ptx = tx.clone();
            let res = index.index_repo_with_progress(&r, &move |p| {
                let _ = ptx.send(IndexMsg::Progress(p));
            });
            let _ = tx.send(IndexMsg::Done(res));
        });
        IndexJob {
            root,
            progress: IndexProgress::default(),
            rx,
        }
    }

    /// A job with no worker behind it (render tests).
    #[cfg(test)]
    pub fn stub(root: PathBuf) -> IndexJob {
        IndexJob {
            root,
            progress: IndexProgress::default(),
            rx: mpsc::channel().1,
        }
    }

    /// Drain progress. `Some` once the run is over; `changed` reports
    /// whether the progress moved.
    pub fn poll(&mut self, changed: &mut bool) -> Option<Result<IndexStats, String>> {
        loop {
            match self.rx.try_recv() {
                Ok(IndexMsg::Progress(p)) => {
                    *changed |= p != self.progress;
                    self.progress = p;
                }
                Ok(IndexMsg::Done(r)) => return Some(r),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    return Some(Err("indexing stopped".into()));
                }
            }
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
