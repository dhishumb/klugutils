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

use std::path::PathBuf;
use std::time::Duration;

use super::parse::{self, OWNER_AWARE, RESTORE_BY_RUN, RestorePlan};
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
    Restored {
        runs: usize,
        summary: String,
        left: usize,
    },
    Failed,
}

/// Start it on its own thread (the daemon's start goes on).
pub fn at_start(bin: PathBuf) {
    std::thread::spawn(move || {
        auto(&Bin(bin), &super::launch::live);
    });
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
pub fn auto(r: &dyn Runner, live: &dyn Fn() -> usize) -> Auto {
    let got = auto_inner(r, live);
    match &got {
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
            left,
        } => say!(
            "issei: at start: {runs} run(s) whose issei was gone: {summary}{}",
            if *left > 0 {
                format!("; {left} with no owner left for Run › Restore after a crash")
            } else {
                String::new()
            }
        ),
        Auto::Failed => say!("issei: at start: the restore failed (its line is above)"),
    }
    got
}

fn auto_inner(r: &dyn Runner, live: &dyn Fn() -> usize) -> Auto {
    let version = cli::call(&TOOL, r, &s(&["--version"]), TIMEOUT, None)
        .ok()
        .and_then(|o| parse::version(&o.text));
    let Some(v) = version.filter(|v| *v >= OWNER_AWARE) else {
        return Auto::Older;
    };
    if live() > 0 {
        return Auto::Busy;
    }
    let Ok(mut plan) = dry_run(r) else {
        return Auto::Failed;
    };
    // One more dry run when a run named closed in between.
    for again in [false, true] {
        let ids = plan.crashed();
        let left = plan.ownerless();
        if ids.is_empty() {
            return Auto::Nothing { left };
        }
        let by_run = v >= RESTORE_BY_RUN;
        if !by_run && left > 0 {
            return Auto::Left {
                left: plan.restorable().len(),
            };
        }
        if live() > 0 {
            return Auto::Busy;
        }
        let mut args = s(&["restore", "--json"]);
        if by_run {
            for id in &ids {
                args.push("--run".into());
                args.push(id.to_string());
            }
        }
        match cli::call(&TOOL, r, &args, TIMEOUT, None) {
            Ok(o) => {
                return match cli::read(&TOOL, &args, parse::restore_plan(&o.text)) {
                    Ok(done) => Auto::Restored {
                        runs: ids.len(),
                        summary: done.summary(),
                        left,
                    },
                    Err(_) => Auto::Failed,
                };
            }
            Err(e) if closed_meanwhile(&e) && !again => match dry_run(r) {
                Ok(p) => plan = p,
                Err(_) => return Auto::Failed,
            },
            Err(e) if closed_meanwhile(&e) => return Auto::Nothing { left },
            Err(_) => return Auto::Failed,
        }
    }
    Auto::Failed
}
