//! Store I/O off the session thread. Every read and write of the config
//! store runs on a short-lived `kludge-settings-io` thread and reports
//! over a channel the tab drains in `Tab::poll` — never in `render`.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use kludge_storage::{ConfigStore, HistoryEntry, doc};

/// Work for the store.
pub enum Job {
    /// Read one document (and the list of profile documents, for the tree).
    Open { doc: String },
    /// Save text as the document (history is kept by the store).
    Save { doc: String, text: String },
    /// Previous versions of a document.
    History { doc: String },
    /// Make a history entry current (a save, so it makes an entry too).
    Restore { doc: String, id: String },
}

/// What came back.
pub enum Done {
    Opened {
        doc: String,
        /// `None`: never saved (the built-in default applies).
        text: Result<Option<String>, String>,
        profiles: Vec<String>,
        took: Duration,
    },
    Saved {
        doc: String,
        text: String,
        result: Result<(), String>,
    },
    History {
        doc: String,
        result: Result<Vec<HistoryEntry>, String>,
    },
    Restored {
        doc: String,
        result: Result<String, String>,
    },
}

fn run(store: &ConfigStore, job: Job) -> Done {
    match job {
        Job::Open { doc } => {
            let t0 = Instant::now();
            let text = store.load(&doc);
            let profiles = store
                .docs()
                .map(|ds| {
                    ds.into_iter()
                        .filter_map(|d| {
                            d.name.strip_prefix(doc::PROFILE_PREFIX).map(str::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Done::Opened {
                doc,
                text,
                profiles,
                took: t0.elapsed(),
            }
        }
        Job::Save { doc, text } => {
            let result = store.save(&doc, &text);
            Done::Saved { doc, text, result }
        }
        Job::History { doc } => {
            let result = store.history(&doc);
            Done::History { doc, result }
        }
        Job::Restore { doc, id } => {
            let result = store
                .restore(&doc, &id)
                .and_then(|()| store.load(&doc))
                .map(Option::unwrap_or_default);
            Done::Restored { doc, result }
        }
    }
}

/// Run `job` on its own thread; the result goes to `tx`. If the thread
/// can't be started the job runs here instead — slower, never lost.
pub fn spawn(store: &ConfigStore, tx: &Sender<Done>, job: Job) {
    let (s, t) = (store.clone(), tx.clone());
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(job)));
    let theirs = slot.clone();
    let started = std::thread::Builder::new()
        .name("kludge-settings-io".into())
        .spawn(move || {
            let job = theirs.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(job) = job {
                let _ = t.send(run(&s, job));
            }
        });
    if started.is_err() {
        let job = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(job) = job {
            let _ = tx.send(run(store, job));
        }
    }
}
