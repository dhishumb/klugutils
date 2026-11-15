//! The `.env` handed to an app: written for the run, the original kept
//! beside it, put back afterwards.

use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub use crate::db::Backup;

/// The name an existing `.env` is moved to.
pub fn backup_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| ".env".into());
    target.with_file_name(format!("{name}.issei.bak"))
}

/// A fingerprint of a file's text (FNV-1a, 64 bits, hex; no crate and
/// stable forever), kept with a backup so a later restore can tell
/// whether `target` still holds what issei wrote.
pub fn fingerprint(text: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a:{h:016x}")
}

/// Move an existing `target` aside and write `text` in its place with
/// mode 0600. A backup that is already there is never written over:
/// with `target` there too, which of the two is the original is not
/// this function's to guess (an error, nothing touched; the launcher
/// asks the journal first, see [`held_by`]); with `target` gone, the
/// backup is kept as this run's backup, so it goes back at the end.
pub fn write_with_backup(target: &Path, text: &str) -> std::io::Result<Backup> {
    let bak = backup_path(target);
    let backup = if target.exists() {
        if bak.exists() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!(
                    "{} already exists; {} is not moved over it",
                    bak.display(),
                    target.display()
                ),
            ));
        }
        std::fs::rename(target, &bak)?;
        Some(bak)
    } else {
        bak.exists().then_some(bak)
    };
    if let Some(dir) = target.parent()
        && !dir.exists()
    {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(target)?;
    f.write_all(text.as_bytes())?;
    Ok(Backup {
        target: target.to_path_buf(),
        backup,
        written: Some(fingerprint(text.as_bytes())),
        last_error: None,
    })
}

/// Who has `target` when its backup is already there as a launch
/// starts: the journal's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Held {
    /// A run whose issei is still running wrote it: the backup is its
    /// original. The new launch refuses; nothing is touched.
    Live {
        run_id: i64,
        project_slug: Option<String>,
        owner_pid: Option<u32>,
    },
    /// A run whose issei is gone (a crash nobody restored yet) wrote
    /// it: the launch puts its original back first, then goes on.
    Crashed { run_id: i64, backup: Backup },
    /// No open run claims it: which file is the original is not known.
    /// The new launch refuses; nothing is touched.
    Unknown,
}

impl Held {
    /// Why a launch cannot write `target`, for the two cases that
    /// refuse.
    pub fn refusal(&self, target: &Path) -> String {
        let bak = backup_path(target);
        match self {
            Held::Live {
                run_id,
                project_slug,
                owner_pid,
            } => format!(
                "{}: a launch of {} (run {run_id}, issei pid {}) still holds it and {} is its original; stop that launch first",
                target.display(),
                project_slug.as_deref().unwrap_or("another project"),
                owner_pid
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "?".into()),
                bak.display()
            ),
            Held::Crashed { run_id, .. } => format!(
                "{}: the backup run {run_id} left ({}) could not be put back first",
                target.display(),
                bak.display()
            ),
            Held::Unknown => format!(
                "{} already exists and no open run in issei's journal claims it, so which file is the original is not known; keep the original as {}, remove the other, and launch again",
                bak.display(),
                target.display()
            ),
        }
    }
}

/// The journal's answer for `target` (see [`Held`]): a live run that
/// backed it up wins over a crashed one; with neither, [`Held::Unknown`].
pub fn held_by(db: &crate::db::Db, target: &Path) -> Held {
    let Ok(runs) = db.runs_open() else {
        return Held::Unknown;
    };
    let mut crashed = None;
    for run in runs {
        let Some(b) = run.backups.iter().find(|b| b.target == target) else {
            continue;
        };
        if run.owner_alive() {
            return Held::Live {
                run_id: run.run_id,
                project_slug: run.project_slug.clone(),
                owner_pid: run.owner_pid,
            };
        }
        crashed = Some(Held::Crashed {
            run_id: run.run_id,
            backup: b.clone(),
        });
    }
    crashed.unwrap_or(Held::Unknown)
}

/// What a restore finds a journaled file in, and so what it will do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// The backup is there: it goes back over the target.
    Backup,
    /// There was no original and issei's file is there: it is deleted.
    Delete,
    /// Nothing to do: the backup is gone and the target no longer holds
    /// what issei wrote (put back by hand, or edited since), or there
    /// was no original and the file is gone already.
    Resolved,
    /// The backup is gone and the target still holds what issei wrote:
    /// the original is lost. A restore reports an error for it.
    Lost,
}

impl FileState {
    pub fn as_str(self) -> &'static str {
        match self {
            FileState::Backup => "backup",
            FileState::Delete => "delete",
            FileState::Resolved => "resolved",
            FileState::Lost => "lost",
        }
    }
}

/// What a real restore did with one journaled file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The backup went back over the target.
    PutBack,
    /// There was no original: issei's file was deleted.
    Deleted,
    /// Nothing to do: it was back already.
    Resolved,
    /// The original is lost ([`FileState::Lost`]): an error.
    Lost,
    /// Putting it back failed (a permission error, a directory gone).
    Failed(String),
}

impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::PutBack => "put_back",
            Outcome::Deleted => "deleted",
            Outcome::Resolved => "resolved",
            Outcome::Lost => "lost",
            Outcome::Failed(_) => "error",
        }
    }

    /// The error message, for the two outcomes that are one.
    pub fn error(&self, b: &Backup) -> Option<String> {
        match self {
            Outcome::Lost => Some(lost_message(b)),
            Outcome::Failed(e) => Some(e.clone()),
            _ => None,
        }
    }
}

fn lost_message(b: &Backup) -> String {
    format!(
        "backup {} is gone and the file still holds what issei wrote; the original is lost",
        b.backup.as_ref().expect("backup").display()
    )
}

/// Look, without touching anything.
pub fn inspect(b: &Backup) -> FileState {
    match &b.backup {
        Some(bak) if bak.exists() => FileState::Backup,
        Some(_) => {
            let still_ours = match (&b.written, std::fs::read(&b.target)) {
                (Some(w), Ok(bytes)) => &fingerprint(&bytes) == w,
                _ => false,
            };
            if still_ours {
                FileState::Lost
            } else {
                FileState::Resolved
            }
        }
        None if b.target.exists() => FileState::Delete,
        None => FileState::Resolved,
    }
}

/// Put the original back: rename the backup over the target, or delete
/// the target when there was no original. `Ok(true)` when something was
/// done, `Ok(false)` when it was [`FileState::Resolved`] already.
/// Idempotent. A [`FileState::Lost`] file is an error, never a success.
pub fn restore(b: &Backup) -> std::io::Result<bool> {
    match inspect(b) {
        FileState::Backup => {
            std::fs::rename(b.backup.as_ref().expect("backup"), &b.target)?;
            Ok(true)
        }
        FileState::Delete => match std::fs::remove_file(&b.target) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        },
        FileState::Resolved => Ok(false),
        FileState::Lost => Err(std::io::Error::other(lost_message(b))),
    }
}

/// [`restore`], saying what was done as an [`Outcome`]; never `Err`.
pub fn restore_file(b: &Backup) -> Outcome {
    match inspect(b) {
        FileState::Lost => Outcome::Lost,
        state => match restore(b) {
            Ok(true) if state == FileState::Backup => Outcome::PutBack,
            Ok(true) => Outcome::Deleted,
            Ok(false) => Outcome::Resolved,
            Err(e) => Outcome::Failed(e.to_string()),
        },
    }
}

/// What a restore after a crash did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// `.env` files put back.
    pub files: usize,
    /// Journaled files found back already (put back by hand, or
    /// changed since): nothing done, and not a failure.
    pub resolved: usize,
    /// Journaled files whose original is lost (`FileState::Lost`): an
    /// error each in a real restore.
    pub lost: usize,
    /// Process groups stopped (apps a crashed run left running).
    pub stopped: usize,
    /// Runs left alone because the issei that started them is still
    /// running (a launch going on in a TUI or another terminal).
    pub skipped: usize,
    pub errors: Vec<String>,
    /// Every open run, with what was (or would be) done to it.
    pub runs: Vec<RunPlan>,
}

impl Restored {
    /// `restored 2 file(s), stopped 1 app(s)`, then `, skipped 1 run(s)
    /// still running` when any was, the errors after it.
    pub fn line(&self) -> String {
        let mut s = format!(
            "restored {} file(s), stopped {} app(s)",
            self.files, self.stopped
        );
        s.push_str(&self.tail());
        if self.skipped > 0 {
            s.push_str(&format!(", skipped {} run(s) still running", self.skipped));
        }
        if !self.errors.is_empty() {
            s.push_str("; errors: ");
            s.push_str(&self.errors.join(", "));
        }
        s
    }

    /// The dry run's last line: `would restore 2 file(s), stop 1
    /// app(s), skip 0 run(s)`, with the same `, N file(s) back
    /// already` and `, N LOST (backup gone)` as the run lines.
    pub fn dry_line(&self) -> String {
        format!(
            "would restore {} file(s), stop {} app(s), skip {} run(s){}",
            self.files,
            self.stopped,
            self.skipped,
            self.tail()
        )
    }

    fn tail(&self) -> String {
        let mut s = String::new();
        if self.resolved > 0 {
            s.push_str(&format!(", {} file(s) back already", self.resolved));
        }
        if self.lost > 0 {
            s.push_str(&format!(", {} LOST (backup gone)", self.lost));
        }
        s
    }
}

/// One open run and what a restore does with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlan {
    pub run: crate::db::OpenRun,
    /// The issei that started it is still running: leave it alone.
    pub owner_alive: bool,
    /// The journaled groups that are still there and still run the
    /// program journaled for them (see [`child::looks_like`]); the
    /// ones a restore signals.
    pub live: Vec<u32>,
    /// What each of `run.backups` is in, in the same order.
    pub states: Vec<FileState>,
    /// What a real restore did with each of `run.backups`, in the same
    /// order; empty in a dry run and for a skipped run.
    pub outcomes: Vec<Outcome>,
}

impl RunPlan {
    pub fn skip(&self) -> bool {
        self.owner_alive
    }
}

/// What `restore` would do, without doing it: every run that never
/// ended, whether its issei is still alive, and which of its apps are
/// still running. No file is touched; the one thing written is the
/// store, where a file's `last_error` is cleared once the file is
/// found back already (the reason is stale: it was fixed by hand).
pub fn restore_plan(db: &crate::db::Db) -> anyhow::Result<Vec<RunPlan>> {
    use super::child;
    db.runs_open()?
        .into_iter()
        .map(|mut run| {
            let owner_alive = run.owner_alive();
            // Which groups are there, whoever owns the run: a report
            // of a live run says what is running too.
            let live = run
                .pids
                .iter()
                .filter(|p| child::looks_like(p.pid, &p.program))
                .map(|p| p.pid)
                .collect();
            let states: Vec<FileState> = run.backups.iter().map(inspect).collect();
            for (b, st) in run.backups.iter_mut().zip(&states) {
                if *st == FileState::Resolved && b.last_error.is_some() {
                    db.run_set_backup_error(run.run_id, &b.target, None)?;
                    b.last_error = None;
                }
            }
            Ok(RunPlan {
                run,
                owner_alive,
                live,
                states,
                outcomes: Vec::new(),
            })
        })
        .collect()
}

/// The runs a restore would act on: those whose issei is gone.
pub fn crashed(plans: &[RunPlan]) -> impl Iterator<Item = &RunPlan> {
    plans.iter().filter(|p| !p.skip())
}

/// The plans `only` names (every open run when `None`); a named run
/// that is not open is an error, before anything is touched.
fn select(plans: Vec<RunPlan>, only: Option<&[i64]>) -> anyhow::Result<Vec<RunPlan>> {
    let Some(ids) = only else { return Ok(plans) };
    let missing: Vec<String> = ids
        .iter()
        .filter(|id| !plans.iter().any(|p| p.run.run_id == **id))
        .map(|id| id.to_string())
        .collect();
    if !missing.is_empty() {
        anyhow::bail!(
            "no open run {} (issei restore --dry-run lists them)",
            missing.join(", ")
        );
    }
    Ok(plans
        .into_iter()
        .filter(|p| ids.contains(&p.run.run_id))
        .collect())
}

/// What [`restore_runs`] would do, as a [`Restored`] whose counts are
/// the would-be ones; nothing is touched.
pub fn restore_dry_run(db: &crate::db::Db, only: Option<&[i64]>) -> anyhow::Result<Restored> {
    let runs = select(restore_plan(db)?, only)?;
    let count = |want: &dyn Fn(FileState) -> bool| -> usize {
        crashed(&runs)
            .flat_map(|p| p.states.iter())
            .filter(|s| want(**s))
            .count()
    };
    Ok(Restored {
        files: count(&|s| matches!(s, FileState::Backup | FileState::Delete)),
        resolved: count(&|s| s == FileState::Resolved),
        lost: count(&|s| s == FileState::Lost),
        stopped: crashed(&runs).map(|p| p.live.len()).sum(),
        skipped: runs.iter().filter(|p| p.skip()).count(),
        errors: Vec::new(),
        runs,
    })
}

/// Undo every run whose issei is gone: stop the process groups it
/// started that are still there (SIGTERM, `grace`, then SIGKILL; a pid
/// that no longer leads a group running the same program is left
/// alone, see [`child::looks_like`]), put every `.env` back, close the
/// run. A run whose issei is still running is skipped and stays open.
pub fn restore_open_runs(
    db: &crate::db::Db,
    grace: std::time::Duration,
) -> anyhow::Result<Restored> {
    restore_runs(db, grace, None)
}

/// [`restore_open_runs`] narrowed to the runs `only` names (`None` =
/// all). Narrowing never overrides the owner rule: a named run whose
/// issei is alive is still skipped.
pub fn restore_runs(
    db: &crate::db::Db,
    grace: std::time::Duration,
    only: Option<&[i64]>,
) -> anyhow::Result<Restored> {
    use nix::sys::signal::Signal;

    use super::child;
    let mut plans = select(restore_plan(db)?, only)?;
    let mut out = Restored::default();
    for plan in &mut plans {
        if plan.skip() {
            out.skipped += 1;
            continue;
        }
        let live = &plan.live;
        for pid in live {
            child::signal_group(*pid, Signal::SIGTERM);
        }
        if !live.is_empty() {
            let deadline = std::time::Instant::now() + grace;
            while live.iter().any(|p| child::group_alive(*p))
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            for pid in live {
                if child::group_alive(*pid) {
                    child::signal_group(*pid, Signal::SIGKILL);
                }
            }
            out.stopped += live.len();
        }
        let mut failed = false;
        for b in &plan.run.backups {
            let outcome = restore_file(b);
            match &outcome {
                Outcome::PutBack | Outcome::Deleted => out.files += 1,
                Outcome::Resolved => out.resolved += 1,
                Outcome::Lost => out.lost += 1,
                Outcome::Failed(_) => {}
            }
            match outcome.error(b) {
                None => db.run_drop_backup(plan.run.run_id, &b.target)?,
                Some(e) => {
                    failed = true;
                    out.errors.push(format!("{}: {e}", b.target.display()));
                    // So the next dry run can still say why.
                    db.run_set_backup_error(plan.run.run_id, &b.target, Some(&e))?;
                }
            }
            plan.outcomes.push(outcome);
        }
        if failed {
            // The groups are stopped; the run stays open for the files
            // that are not back, so the next restore (and the TUI's
            // prompt) shows them again.
            db.run_drop_pids(plan.run.run_id)?;
        } else {
            db.run_end(plan.run.run_id, "restored after crash")?;
        }
    }
    out.runs = plans;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn backs_up_writes_and_restores_byte_for_byte() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join(".env");
        std::fs::write(&target, "ORIGINAL=1\n").unwrap();
        let b = write_with_backup(&target, "NEW=2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "NEW=2\n");
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_to_string(b.backup.as_ref().unwrap()).unwrap(),
            "ORIGINAL=1\n"
        );
        assert!(restore(&b).unwrap());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
        assert!(!backup_path(&target).exists());
        assert!(!restore(&b).unwrap(), "idempotent: nothing to do");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
    }

    #[test]
    fn a_backup_already_there_is_never_written_over() {
        use crate::model::{EnvName, Mode};
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join(".env");
        let bak = backup_path(&target);
        // Both there: whichever is the original, neither moves.
        std::fs::write(&target, "RUN=1\n").unwrap();
        std::fs::write(&bak, "ORIGINAL=1\n").unwrap();
        let err = write_with_backup(&target, "NEW=2\n").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "RUN=1\n");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "ORIGINAL=1\n");
        // The backup alone: it is this run's backup and goes back.
        std::fs::remove_file(&target).unwrap();
        let b = write_with_backup(&target, "NEW=2\n").unwrap();
        assert_eq!(b.backup.as_deref(), Some(bak.as_path()));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "NEW=2\n");
        assert!(restore(&b).unwrap());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
        assert!(!bak.exists());

        // The journal says who holds it.
        let store = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(store.path()).unwrap();
        assert_eq!(held_by(&db, &target), Held::Unknown);
        let b = write_with_backup(&target, "RUN=1\n").unwrap();
        let run = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
        db.run_add_backup(run, &b).unwrap();
        let held = held_by(&db, &target);
        assert!(
            matches!(held, Held::Live { run_id, owner_pid: Some(p), .. } if run_id == run && p == std::process::id()),
            "{held:?}"
        );
        assert!(
            held.refusal(&target).contains("still holds it"),
            "{}",
            held.refusal(&target)
        );
        db.run_disown(run).unwrap();
        let held = held_by(&db, &target);
        assert_eq!(
            held,
            Held::Crashed {
                run_id: run,
                backup: Backup {
                    last_error: None,
                    ..b.clone()
                }
            }
        );
        assert!(Held::Unknown.refusal(&target).contains("not known"));
    }

    #[test]
    fn a_run_whose_issei_is_alive_is_skipped_and_stays_open() {
        use crate::model::{EnvName, Mode};
        let store = tempfile::tempdir().unwrap();
        let d = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(store.path()).unwrap();
        let mine = d.path().join("mine/.env");
        let theirs = d.path().join("theirs/.env");
        // A run this process owns (alive) and one of an issei that is gone.
        let alive = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
        db.run_add_backup(alive, &write_with_backup(&mine, "A=1\n").unwrap())
            .unwrap();
        let dead = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
        db.run_add_backup(dead, &write_with_backup(&theirs, "B=1\n").unwrap())
            .unwrap();
        db.run_disown(dead).unwrap();
        let plans = restore_plan(&db).unwrap();
        assert_eq!(plans.len(), 2);
        assert!(plans[0].skip() && plans[0].owner_alive);
        assert!(!plans[1].skip());
        assert_eq!(crashed(&plans).count(), 1);
        let r = restore_open_runs(&db, std::time::Duration::from_millis(100)).unwrap();
        assert_eq!((r.files, r.stopped, r.skipped), (1, 0, 1));
        assert_eq!(
            r.line(),
            "restored 1 file(s), stopped 0 app(s), skipped 1 run(s) still running"
        );
        assert!(mine.exists(), "the live run's .env is untouched");
        assert!(
            !theirs.exists(),
            "the crashed run's .env is gone (no original)"
        );
        let open = db.runs_open().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].run_id, alive);
    }

    #[test]
    fn only_narrows_to_the_runs_named_and_rejects_unknown_ones() {
        use crate::model::{EnvName, Mode};
        let store = tempfile::tempdir().unwrap();
        let d = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(store.path()).unwrap();
        let mut ids = Vec::new();
        for name in ["a", "b", "c"] {
            let run = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
            let target = d.path().join(name).join(".env");
            db.run_add_backup(run, &write_with_backup(&target, "X=1\n").unwrap())
                .unwrap();
            db.run_disown(run).unwrap();
            ids.push(run);
        }
        let dry = restore_dry_run(&db, Some(&[ids[0], ids[2]])).unwrap();
        assert_eq!(dry.runs.len(), 2);
        assert_eq!((dry.files, dry.skipped), (2, 0));
        assert_eq!(
            db.runs_open().unwrap().len(),
            3,
            "a dry run touches nothing"
        );
        let err = restore_dry_run(&db, Some(&[ids[1], 9999])).unwrap_err();
        assert!(err.to_string().contains("no open run 9999"), "{err}");
        let err =
            restore_runs(&db, std::time::Duration::from_millis(10), Some(&[9999])).unwrap_err();
        assert!(err.to_string().contains("9999"), "{err}");
        assert_eq!(
            db.runs_open().unwrap().len(),
            3,
            "an unknown id touches nothing"
        );
        let r = restore_runs(&db, std::time::Duration::from_millis(10), Some(&[ids[1]])).unwrap();
        assert_eq!((r.files, r.skipped, r.runs.len()), (1, 0, 1));
        assert!(!d.path().join("b/.env").exists());
        assert!(d.path().join("a/.env").exists() && d.path().join("c/.env").exists());
        let open: Vec<i64> = db
            .runs_open()
            .unwrap()
            .into_iter()
            .map(|r| r.run_id)
            .collect();
        assert_eq!(open, vec![ids[0], ids[2]]);
    }

    #[test]
    fn a_lost_backup_is_an_error_unless_the_file_was_put_back_already() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join(".env");
        std::fs::write(&target, "ORIGINAL=1\n").unwrap();
        let b = write_with_backup(&target, "NEW=2\n").unwrap();
        assert_eq!(b.written.as_deref(), Some(fingerprint(b"NEW=2\n").as_str()));
        std::fs::remove_file(b.backup.as_ref().unwrap()).unwrap();
        let err = restore(&b).unwrap_err().to_string();
        assert!(err.contains("the original is lost"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "NEW=2\n",
            "left as is"
        );
        // Someone put the original back (or edited the file): fine.
        std::fs::write(&target, "ORIGINAL=1\n").unwrap();
        restore(&b).unwrap();
        // A row from before v7 has no fingerprint: as before, assumed
        // restored.
        let old = Backup {
            written: None,
            ..b.clone()
        };
        std::fs::write(&target, "NEW=2\n").unwrap();
        assert_eq!(inspect(&old), FileState::Resolved);
        assert!(!restore(&old).unwrap());
    }

    #[test]
    fn a_run_with_a_file_that_cannot_go_back_stays_open_with_just_that_file() {
        use crate::model::{EnvName, Mode};
        let store = tempfile::tempdir().unwrap();
        let d = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(store.path()).unwrap();
        let run = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
        let good = d.path().join("good/.env");
        let bad = d.path().join("bad/.env");
        let denied = d.path().join("denied/.env");
        for t in [&good, &bad, &denied] {
            std::fs::create_dir_all(t.parent().unwrap()).unwrap();
            std::fs::write(t, "ORIGINAL=1\n").unwrap();
            db.run_add_backup(run, &write_with_backup(t, "RUN=1\n").unwrap())
                .unwrap();
        }
        db.run_add_pid(
            run,
            &crate::db::OpenPid {
                app_id: "svc".into(),
                pid: u32::MAX - 1,
                program: "node".into(),
            },
        )
        .unwrap();
        db.run_disown(run).unwrap();
        std::fs::remove_file(backup_path(&bad)).unwrap();
        // The rename over `denied/.env` is refused: an error, but not a
        // lost original.
        use std::os::unix::fs::PermissionsExt;
        let denied_dir = denied.parent().unwrap();
        let chmod = |mode| {
            std::fs::set_permissions(denied_dir, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        chmod(0o555);
        // The dry run already says which file is lost (the denied one
        // only shows once a restore has tried it).
        let dry = restore_dry_run(&db, None).unwrap();
        assert_eq!((dry.files, dry.resolved, dry.lost), (2, 0, 1));
        assert!(dry.errors.is_empty());
        assert_eq!(
            dry.runs[0].states,
            vec![FileState::Lost, FileState::Backup, FileState::Backup]
        );
        assert!(dry.runs[0].outcomes.is_empty(), "a dry run does nothing");
        assert_eq!(
            dry.dry_line(),
            "would restore 2 file(s), stop 0 app(s), skip 0 run(s), 1 LOST (backup gone)"
        );
        let r = restore_open_runs(&db, std::time::Duration::from_millis(10)).unwrap();
        chmod(0o755);
        assert_eq!((r.files, r.lost, r.stopped), (1, 1, 0));
        assert_eq!(r.errors.len(), 2, "{:?}", r.errors);
        assert!(
            r.errors[0].starts_with(&bad.display().to_string()),
            "{:?}",
            r.errors
        );
        assert!(
            r.errors[1].starts_with(&denied.display().to_string()),
            "{:?}",
            r.errors
        );
        assert_eq!(r.runs[0].outcomes.len(), 3);
        assert_eq!(r.runs[0].outcomes[0], Outcome::Lost);
        assert!(
            matches!(&r.runs[0].outcomes[1], Outcome::Failed(e) if e.contains("denied")),
            "{:?}",
            r.runs[0].outcomes
        );
        assert_eq!(r.runs[0].outcomes[2], Outcome::PutBack);
        assert_eq!(std::fs::read_to_string(&good).unwrap(), "ORIGINAL=1\n");
        let open = db.runs_open().unwrap();
        assert_eq!(open.len(), 1, "still open");
        assert_eq!(open[0].backups.len(), 2, "only the files that are not back");
        assert_eq!(open[0].backups[0].target, bad);
        assert!(
            open[0].backups[0]
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("the original is lost")),
            "{:?}",
            open[0].backups
        );
        assert!(
            open[0].backups[1]
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("denied")),
            "{:?}",
            open[0].backups
        );
        assert!(open[0].pids.is_empty(), "the groups are done with");
        // Fixed by hand (the original put back): the dry run sees the
        // file back already and forgets the stale reason; the denied
        // one keeps its reason until it goes back.
        std::fs::write(&bad, "ORIGINAL=1\n").unwrap();
        let dry = restore_dry_run(&db, None).unwrap();
        assert_eq!(
            dry.runs[0].states,
            vec![FileState::Resolved, FileState::Backup]
        );
        assert_eq!(dry.runs[0].run.backups[0].last_error, None);
        assert!(dry.runs[0].run.backups[1].last_error.is_some());
        assert_eq!(db.runs_open().unwrap()[0].backups[0].last_error, None);
        // The next restore closes the run, counting the file as back
        // already, not as put back; the denied one goes back now the
        // directory allows it.
        let r = restore_open_runs(&db, std::time::Duration::from_millis(10)).unwrap();
        assert_eq!((r.files, r.resolved, r.lost, r.errors.len()), (1, 1, 0, 0));
        assert_eq!(
            r.runs[0].outcomes,
            vec![Outcome::Resolved, Outcome::PutBack]
        );
        assert_eq!(
            r.line(),
            "restored 1 file(s), stopped 0 app(s), 1 file(s) back already"
        );
        assert_eq!(std::fs::read_to_string(&denied).unwrap(), "ORIGINAL=1\n");
        assert!(db.runs_open().unwrap().is_empty());
    }

    #[test]
    fn no_original_means_delete_on_restore() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("sub/.env");
        let b = write_with_backup(&target, "A=1\n").unwrap();
        assert!(b.backup.is_none());
        assert!(target.exists());
        assert_eq!(inspect(&b), FileState::Delete);
        assert!(restore(&b).unwrap());
        assert!(!target.exists());
        assert_eq!(inspect(&b), FileState::Resolved);
        assert!(!restore(&b).unwrap());
    }
}
