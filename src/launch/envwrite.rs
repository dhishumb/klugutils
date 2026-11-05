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

/// Move an existing `target` aside (overwriting a stale backup) and
/// write `text` in its place with mode 0600.
pub fn write_with_backup(target: &Path, text: &str) -> std::io::Result<Backup> {
    let backup = if target.exists() {
        let b = backup_path(target);
        std::fs::rename(target, &b)?;
        Some(b)
    } else {
        None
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
    })
}

/// Put the original back: rename the backup over the target, or delete
/// the target when there was no original. Idempotent.
pub fn restore(b: &Backup) -> std::io::Result<()> {
    match &b.backup {
        Some(bak) if bak.exists() => std::fs::rename(bak, &b.target),
        Some(_) => Ok(()), // already restored
        None => match std::fs::remove_file(&b.target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    }
}

/// What a restore after a crash did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// `.env` files put back.
    pub files: usize,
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
        if self.skipped > 0 {
            s.push_str(&format!(", skipped {} run(s) still running", self.skipped));
        }
        if !self.errors.is_empty() {
            s.push_str("; errors: ");
            s.push_str(&self.errors.join(", "));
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
}

impl RunPlan {
    pub fn skip(&self) -> bool {
        self.owner_alive
    }
}

/// What `restore` would do, without doing it: every run that never
/// ended, whether its issei is still alive, and which of its apps are
/// still running.
pub fn restore_plan(db: &crate::db::Db) -> anyhow::Result<Vec<RunPlan>> {
    use super::child;
    Ok(db
        .runs_open()?
        .into_iter()
        .map(|run| {
            let owner_alive = run.owner_alive();
            let live = if owner_alive {
                Vec::new()
            } else {
                run.pids
                    .iter()
                    .filter(|p| child::looks_like(p.pid, &p.program))
                    .map(|p| p.pid)
                    .collect()
            };
            RunPlan {
                run,
                owner_alive,
                live,
            }
        })
        .collect())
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
    Ok(Restored {
        files: crashed(&runs).map(|p| p.run.backups.len()).sum(),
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
    let plans = select(restore_plan(db)?, only)?;
    let mut out = Restored::default();
    for plan in &plans {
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
        for b in &plan.run.backups {
            match restore(b) {
                Ok(()) => out.files += 1,
                Err(e) => out.errors.push(format!("{}: {e}", b.target.display())),
            }
        }
        db.run_end(plan.run.run_id, "restored after crash")?;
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
        restore(&b).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
        assert!(!backup_path(&target).exists());
        restore(&b).unwrap(); // idempotent
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ORIGINAL=1\n");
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
    fn no_original_means_delete_on_restore() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("sub/.env");
        let b = write_with_backup(&target, "A=1\n").unwrap();
        assert!(b.backup.is_none());
        assert!(target.exists());
        restore(&b).unwrap();
        assert!(!target.exists());
        restore(&b).unwrap();
    }
}
