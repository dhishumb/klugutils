//! Restore at daemon start (3.13.0). Issei 1.6.0 records each run's owner
//! (the issei's pid and start) and `restore` skips a run whose issei is
//! alive, so what a killed launch left (its apps, its `.env` files) can
//! be put back unasked, which 3.12.0 could not do safely.
//!
//! Only runs whose owner is known and gone are acted on: `restore
//! --dry-run --json`, then `restore --json --run <id>…` (1.6.1) of
//! exactly those. A run with no owner (a row from before 1.6.0) could be
//! a launch running now, so it is left to Run › Restore after a crash.
//! With 1.6.0 (no `--run`) the restore runs only when every run it would
//! act on is such a crashed one. Nothing is done while a launch of
//! Pluck's runs. The log gets counts, never a path or a value.
//!
//! Issei 1.6.2 exits 1 when the restore has errors (a lost backup, a dir
//! it cannot write) and still prints the JSON: a result, its errors
//! counted in the log and kept here (`noted`) for the Restore level,
//! which its next dry run does not explain. Exit 1 with no JSON is a
//! failure (a store error), or `no open run` (closed meanwhile).
//!
//! Issei 1.6.3's dry run gives each file a state. Every crashed run is
//! still restored, whatever its files' states: one whose files are all
//! `resolved` (back already) is closed by it, which takes it off the
//! Restore level and Issei's own prompt, and stops any app it left; one
//! with a `lost` file has its apps stopped and stays open, Issei leaving
//! the file as it is. A lost file is counted (`not put back`), never a
//! failure, and its path never goes in the log.
//!
//! Issei 1.7.0 says what it did with each file (`outcome`) and keeps why
//! a file could not go back (`last_error`) for every later dry run, so
//! nothing is noted here then: the summary counts put back, deleted, back
//! already, LOST and errors on their own, and the Restore level reads the
//! reason from the dry run, also after the daemon restarts.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use super::parse::{self, OUTCOMES, OWNER_AWARE, RESTORE_BY_RUN, RestorePlan};
use super::{TOOL, s};
use crate::sources::cli::{self, Bin, Runner};

/// `restore` reads the store and stops a few processes (30 ms measured).
const TIMEOUT: Duration = Duration::from_secs(30);

/// What the restore at start came to (for the log and the tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auto {
    /// Issei is below 1.6.0 (or its version line could not be read).
    Older,
    /// A launch of Pluck's runs.
    Busy,
    /// No crashed run; `left` runs with no owner are left to the row.
    Nothing {
        left: usize,
    },
    /// 1.6.0, and some of what it would restore has no owner: all left.
    Left {
        left: usize,
    },
    /// `summary`: the counts (`RestorePlan::counts`; 1.7.0's
    /// `RestorePlan::summary`, which counts each error itself: `told`);
    /// `errors`: how many it had (1.6.2: what could not be put back stays
    /// open); `lost`: 1.6.3's count of the files not put back, 1.7.0's of
    /// those whose backup is gone (None before).
    Restored {
        runs: usize,
        summary: String,
        errors: usize,
        lost: Option<u64>,
        told: bool,
        left: usize,
    },
    Failed,
}

/// What the restore at start could not put back (paths: never logged),
/// for the Restore level until a restore there says otherwise (Issei
/// before 1.7.0 only; empty with 1.7.0).
static NOTED: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

/// What the restore at start could not put back.
pub fn noted() -> Vec<(u64, String)> {
    NOTED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Start it on its own thread (the daemon's start goes on).
pub fn at_start(bin: PathBuf) {
    std::thread::spawn(move || {
        at_start_with(&Bin(bin), &super::launch::live);
    });
}

/// The restore at start through `r`, logged, and what it could not put
/// back noted for the Restore level.
pub fn at_start_with(r: &dyn Runner, live: &dyn Fn() -> usize) -> Auto {
    let (got, failed) = auto_inner(r, live);
    *NOTED.lock().unwrap_or_else(|e| e.into_inner()) = failed;
    log(&got);
    got
}

/// `restore --dry-run --json`.
fn dry_run(r: &dyn Runner) -> Result<RestorePlan, String> {
    let args = s(&["restore", "--dry-run", "--json"]);
    cli::call(&TOOL, r, &args, TIMEOUT, None)
        .and_then(|o| cli::read(&TOOL, &args, parse::restore_plan(&o.text)))
}

/// An id named that is no longer an open run (it closed after the dry
/// run): a race, not a failure.
pub fn closed_meanwhile(err: &str) -> bool {
    err.contains("no open run")
}

/// The restore at start, through `r`; `live` counts Pluck's launches.
/// What it could not put back is not noted (`at_start_with` notes it;
/// tests run side by side).
#[cfg(test)]
pub fn auto(r: &dyn Runner, live: &dyn Fn() -> usize) -> Auto {
    auto_noting(r, live).0
}

/// `auto`, and what `at_start_with` would note.
#[cfg(test)]
pub fn auto_noting(r: &dyn Runner, live: &dyn Fn() -> usize) -> (Auto, Vec<(u64, String)>) {
    let got = auto_inner(r, live);
    log(&got.0);
    got
}

fn log(got: &Auto) {
    match got {
        Auto::Older => say!(
            "issei: at start: no restore (it needs Issei 1.6.0 or later, which knows a run's \
             owner); Run › Restore after a crash"
        ),
        Auto::Busy => say!("issei: at start: a launch runs here; no restore"),
        Auto::Nothing { left: 0 } => say!("issei: at start: nothing to restore"),
        Auto::Nothing { left } => say!(
            "issei: at start: nothing crashed; {left} open run(s) with no owner recorded left \
             for Run › Restore after a crash"
        ),
        Auto::Left { left } => say!(
            "issei: at start: {left} open run(s) left for Run › Restore after a crash: some \
             have no owner recorded, and Issei 1.6.0 cannot restore only the crashed ones \
             (1.6.1 can)"
        ),
        Auto::Restored {
            runs,
            summary,
            errors,
            lost,
            told,
            left,
        } => say!(
            "issei: at start: {runs} run(s) whose issei was gone: {summary}{}{}",
            match (errors, lost) {
                (0, _) => String::new(),
                // 1.7.0: `summary` counts LOST and errors itself.
                _ if *told => "; Run › Restore after a crash shows them".into(),
                // 1.6.3: `lost` counts them (`summary` says `not put back`).
                (_, Some(n)) => format!("; lost {n}; Run › Restore after a crash shows them"),
                (n, None) => format!("; {n} error(s); Run › Restore after a crash shows them"),
            },
            if *left > 0 {
                format!("; {left} with no owner left for Run › Restore after a crash")
            } else {
                String::new()
            }
        ),
        Auto::Failed => say!("issei: at start: the restore failed (its line is above)"),
    }
}

/// The restore at start, and what it could not put back.
fn auto_inner(r: &dyn Runner, live: &dyn Fn() -> usize) -> (Auto, Vec<(u64, String)>) {
    let none = |a| (a, Vec::new());
    let version = cli::call(&TOOL, r, &s(&["--version"]), TIMEOUT, None)
        .ok()
        .and_then(|o| parse::version(&o.text));
    let Some(v) = version.filter(|v| *v >= OWNER_AWARE) else {
        return none(Auto::Older);
    };
    if live() > 0 {
        return none(Auto::Busy);
    }
    let Ok(mut plan) = dry_run(r) else {
        return none(Auto::Failed);
    };
    // One more dry run when a run named closed in between.
    for again in [false, true] {
        let ids = plan.crashed();
        let left = plan.ownerless();
        if ids.is_empty() {
            return none(Auto::Nothing { left });
        }
        let by_run = v >= RESTORE_BY_RUN;
        if !by_run && left > 0 {
            return none(Auto::Left {
                left: plan.restorable().len(),
            });
        }
        if live() > 0 {
            return none(Auto::Busy);
        }
        let mut args = s(&["restore", "--json"]);
        if by_run {
            for id in &ids {
                args.push("--run".into());
                args.push(id.to_string());
            }
        }
        // Its answer also on exit 1 (1.6.2: errors); `no open run` and a
        // store error print none.
        match super::call_stdout(r, &args, TIMEOUT) {
            Ok(text) => {
                return match cli::read(&TOOL, &args, parse::restore_plan(&text)) {
                    // 1.7.0: each file's outcome, and its next dry run
                    // says why one is still there: nothing to note.
                    Ok(done) if done.outcomes() || v >= OUTCOMES => (
                        Auto::Restored {
                            runs: ids.len(),
                            summary: done.summary(),
                            errors: done.errors.len(),
                            lost: done.lost,
                            told: true,
                            left,
                        },
                        Vec::new(),
                    ),
                    Ok(done) => (
                        Auto::Restored {
                            runs: ids.len(),
                            summary: done.counts(),
                            errors: done.errors.len(),
                            lost: done.lost,
                            told: false,
                            left,
                        },
                        done.not_put_back(),
                    ),
                    Err(_) => none(Auto::Failed),
                };
            }
            Err(e) if closed_meanwhile(&e) && !again => match dry_run(r) {
                Ok(p) => plan = p,
                Err(_) => return none(Auto::Failed),
            },
            Err(e) if closed_meanwhile(&e) => return none(Auto::Nothing { left }),
            Err(_) => return none(Auto::Failed),
        }
    }
    none(Auto::Failed)
}
