//! Store I/O off the session thread. Every read and write of the config
//! and env stores (and the `.env` files `I` / `E` touch) runs on a
//! short-lived `kludge-settings-io` thread and reports over a channel the
//! tab drains in `Tab::poll` — never in `render`.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use kludge_storage::{
    ConfigStore, EnvHistoryEntry, EnvProfile, EnvStore, EnvVar, HistoryEntry, MergeCounts, Section,
    SectionedDotenv, doc, parse_sections,
};

/// The two stores the tab works on.
#[derive(Clone)]
pub struct Stores {
    pub config: ConfigStore,
    pub env: EnvStore,
}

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
    /// Read one environment profile and the profile list.
    EnvOpen { name: String },
    /// Save a profile (history kept by the store).
    EnvSave { profile: EnvProfile, note: String },
    /// Previous versions of a profile.
    EnvHistory { name: String },
    /// Make a profile history entry current.
    EnvRestore { name: String, id: String },
    /// Merge `vars` into the same part of profile `target` (read, merge,
    /// save).
    EnvCopy {
        target: String,
        vars: Vec<(Section, EnvVar)>,
    },
    /// Create a profile that must not exist yet (`n`, `C`).
    EnvCreate { profile: EnvProfile },
    /// Remove a profile.
    EnvRemove { name: String },
    /// Read and parse a `.env` file (`I`): markers split it, other lines
    /// go to part `section`.
    EnvReadFile { path: PathBuf, section: Section },
    /// Write `.env` text to a file (`E`).
    EnvWriteFile {
        path: PathBuf,
        text: String,
        count: usize,
    },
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
    EnvOpened {
        name: String,
        /// `None`: no such profile.
        profile: Result<Option<EnvProfile>, String>,
        names: Vec<String>,
    },
    EnvSaved {
        profile: EnvProfile,
        note: String,
        /// The other profiles the save's new keys were added to
        /// (`EnvStore::save_edit`).
        result: Result<Vec<String>, String>,
    },
    EnvHistory {
        name: String,
        result: Result<Vec<EnvHistoryEntry>, String>,
    },
    EnvRestored {
        name: String,
        result: Result<EnvProfile, String>,
    },
    EnvCopied {
        target: String,
        count: usize,
        result: Result<MergeCounts, String>,
    },
    EnvCreated {
        name: String,
        result: Result<(), String>,
        names: Vec<String>,
    },
    EnvRemoved {
        name: String,
        result: Result<(), String>,
        names: Vec<String>,
    },
    EnvFileRead {
        path: PathBuf,
        result: Result<SectionedDotenv, String>,
    },
    EnvFileWritten {
        path: PathBuf,
        count: usize,
        /// `Ok(true)`: an existing file was replaced.
        result: Result<bool, String>,
    },
}

fn run(stores: &Stores, job: Job) -> Done {
    let store = &stores.config;
    let env = &stores.env;
    let names = || env.list().unwrap_or_default();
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
        Job::EnvOpen { name } => Done::EnvOpened {
            profile: env.load(&name),
            names: names(),
            name,
        },
        Job::EnvSave { profile, note } => {
            let result = env.save_edit(&profile);
            Done::EnvSaved {
                profile,
                note,
                result,
            }
        }
        Job::EnvHistory { name } => Done::EnvHistory {
            result: env.history(&name),
            name,
        },
        Job::EnvRestore { name, id } => Done::EnvRestored {
            result: env.restore(&name, &id),
            name,
        },
        Job::EnvCopy { target, vars } => {
            let result = env.load(&target).and_then(|p| {
                let mut p = p.ok_or_else(|| format!("no profile `{target}`"))?;
                let mut c = MergeCounts::default();
                for s in Section::ALL {
                    let part: Vec<EnvVar> = vars
                        .iter()
                        .filter(|(vs, _)| *vs == s)
                        .map(|(_, v)| v.clone())
                        .collect();
                    let m = p.merge_vars(s, &part);
                    c.added += m.added;
                    c.replaced += m.replaced;
                    c.unchanged += m.unchanged;
                }
                env.save(&p).map(|()| c)
            });
            Done::EnvCopied {
                target,
                count: vars.len(),
                result,
            }
        }
        Job::EnvCreate { profile } => {
            let result = match env.load(&profile.name) {
                Ok(Some(_)) => Err(format!("profile `{}` exists", profile.name)),
                Ok(None) => env.save(&profile),
                Err(e) => Err(e),
            };
            Done::EnvCreated {
                name: profile.name,
                result,
                names: names(),
            }
        }
        Job::EnvRemove { name } => {
            let result = env.remove(&name);
            Done::EnvRemoved {
                name,
                result,
                names: names(),
            }
        }
        Job::EnvReadFile { path, section } => {
            let result = std::fs::read_to_string(&path)
                .map(|t| parse_sections(&t, section))
                .map_err(|e| format!("{}: {e}", path.display()));
            Done::EnvFileRead { path, result }
        }
        Job::EnvWriteFile { path, text, count } => {
            let existed = path.exists();
            let result = std::fs::write(&path, text)
                .map(|()| existed)
                .map_err(|e| format!("{}: {e}", path.display()));
            Done::EnvFileWritten {
                path,
                count,
                result,
            }
        }
    }
}

/// Run `job` on its own thread; the result goes to `tx`. If the thread
/// can't be started the job runs here instead — slower, never lost.
pub fn spawn(stores: &Stores, tx: &Sender<Done>, job: Job) {
    let (s, t) = (stores.clone(), tx.clone());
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
            let _ = tx.send(run(stores, job));
        }
    }
}
