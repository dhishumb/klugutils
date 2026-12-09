//! `runs`, `run_backups` and `run_pids`: the launch history and the
//! crash-recovery journal. A backup row is written *before* its `.env`
//! is touched, a pid row when an app's process group is spawned, and
//! both go when the run ends, so the rows of a run with no `ended_at`
//! are exactly the files and the processes a crashed issei left behind.

use std::path::PathBuf;

use rusqlite::params;

use super::{Db, now};
use crate::model::{EnvName, Mode};

/// One `.env` the launcher replaced: where it was written and where the
/// original went (`None` = there was no original; delete on restore).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub target: PathBuf,
    pub backup: Option<PathBuf>,
    /// A fingerprint of what issei wrote to `target`
    /// ([`crate::launch::envwrite::fingerprint`]); `None` on rows from
    /// before v7.
    pub written: Option<String>,
    /// Why the last restore could not put this file back (`None` when
    /// none has failed, or on rows from before v8). Kept so a later
    /// dry run can explain a file that is still waiting.
    pub last_error: Option<String>,
}

/// One process group a run started: the app, the group's pid (its
/// leader, after `setsid`) and the program it ran (`argv[0]`), which a
/// restore checks before signalling a pid the system may have reused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPid {
    pub app_id: String,
    pub pid: u32,
    pub program: String,
}

/// A run that never ended, with its outstanding backups and the
/// process groups it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRun {
    pub run_id: i64,
    pub project_slug: Option<String>,
    pub started_at: String,
    /// The issei that started it: its pid and the start stamp `ps`
    /// printed for it (`None` on rows from before v6).
    pub owner_pid: Option<u32>,
    pub owner_start: Option<String>,
    pub backups: Vec<Backup>,
    pub pids: Vec<OpenPid>,
}

impl OpenRun {
    /// Whether the issei that started this run is still running: the
    /// owner's pid exists and has the start stamp recorded, so a pid the
    /// system reused does not count. A row without an owner (written by
    /// an older issei) is taken as crashed.
    pub fn owner_alive(&self) -> bool {
        let (Some(pid), Some(stamp)) = (self.owner_pid, &self.owner_start) else {
            return false;
        };
        match crate::launch::child::start_stamp(pid) {
            Some(now) => &now == stamp,
            // `ps` said nothing: gone, unless the kernel still knows the
            // pid. Then assume alive: skipping a run is the safe error,
            // stopping a live one is not.
            None => crate::launch::child::process_exists(pid),
        }
    }
}

impl Db {
    pub fn run_start(
        &self,
        project_id: Option<i64>,
        env: EnvName,
        mode: Mode,
    ) -> anyhow::Result<i64> {
        let pid = std::process::id();
        self.conn.execute(
            "INSERT INTO runs (project_id, env, mode, started_at, owner_pid, owner_start)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                project_id,
                env.as_str(),
                mode.to_string(),
                now(),
                pid,
                crate::launch::child::start_stamp(pid)
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn run_add_backup(&self, run_id: i64, b: &Backup) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO run_backups (run_id, target, backup, written) VALUES (?1, ?2, ?3, ?4)",
            params![
                run_id,
                b.target.display().to_string(),
                b.backup.as_ref().map(|p| p.display().to_string()),
                b.written
            ],
        )?;
        Ok(())
    }

    /// Remember why a restore could not put one file back (`None`
    /// clears it); the row stays for the next restore.
    pub fn run_set_backup_error(
        &self,
        run_id: i64,
        target: &std::path::Path,
        error: Option<&str>,
    ) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE run_backups SET last_error = ?3 WHERE run_id = ?1 AND target = ?2",
            params![run_id, target.display().to_string(), error],
        )?;
        Ok(())
    }

    /// Forget one backup of a run (its file is back), leaving the run
    /// open for the ones that are not.
    pub fn run_drop_backup(&self, run_id: i64, target: &std::path::Path) -> anyhow::Result<()> {
        self.conn.execute(
            "DELETE FROM run_backups WHERE run_id = ?1 AND target = ?2",
            params![run_id, target.display().to_string()],
        )?;
        Ok(())
    }

    /// Forget the process groups of a run (they were stopped).
    pub fn run_drop_pids(&self, run_id: i64) -> anyhow::Result<()> {
        self.conn
            .execute("DELETE FROM run_pids WHERE run_id = ?1", [run_id])?;
        Ok(())
    }

    /// Journal a process group the run started.
    pub fn run_add_pid(&self, run_id: i64, p: &OpenPid) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO run_pids (run_id, app_id, pid, program) VALUES (?1, ?2, ?3, ?4)",
            params![run_id, p.app_id, p.pid, p.program],
        )?;
        Ok(())
    }

    /// Mark the run finished and drop its backups and pids (the files
    /// were restored, the groups stopped).
    pub fn run_end(&self, run_id: i64, outcome: &str) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE runs SET ended_at = ?2, outcome = ?3 WHERE id = ?1",
            params![run_id, now(), outcome],
        )?;
        tx.execute("DELETE FROM run_backups WHERE run_id = ?1", [run_id])?;
        tx.execute("DELETE FROM run_pids WHERE run_id = ?1", [run_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Mark a run as owned by nobody (its issei is gone), as a test
    /// stands in for a crash.
    pub fn run_disown(&self, run_id: i64) -> anyhow::Result<()> {
        self.conn.execute(
            "UPDATE runs SET owner_pid = NULL, owner_start = NULL WHERE id = ?1",
            [run_id],
        )?;
        Ok(())
    }

    /// When each project was last launched on its own (`runs` of one
    /// project; a launch spanning projects records none): project id →
    /// `started_at`. Read only, for the project-first layout's order.
    pub fn last_launched(&self) -> anyhow::Result<std::collections::HashMap<i64, String>> {
        let mut st = self.conn.prepare(
            "SELECT project_id, MAX(started_at) FROM runs
             WHERE project_id IS NOT NULL GROUP BY project_id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Runs with no `ended_at` that still own backups or pids.
    pub fn runs_open(&self) -> anyhow::Result<Vec<OpenRun>> {
        let mut st = self.conn.prepare(
            "SELECT r.id, p.slug, r.started_at, r.owner_pid, r.owner_start
             FROM runs r LEFT JOIN projects p ON p.id = r.project_id
             WHERE r.ended_at IS NULL AND (EXISTS (SELECT 1 FROM run_backups b WHERE b.run_id = r.id)
                                           OR EXISTS (SELECT 1 FROM run_pids q WHERE q.run_id = r.id))
             ORDER BY r.id",
        )?;
        type Row = (i64, Option<String>, String, Option<i64>, Option<String>);
        let runs: Vec<Row> = st
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for (run_id, project_slug, started_at, owner_pid, owner_start) in runs {
            let mut bs = self.conn.prepare(
                "SELECT target, backup, written, last_error FROM run_backups WHERE run_id = ?1 ORDER BY target",
            )?;
            let backups = bs
                .query_map([run_id], |r| {
                    Ok(Backup {
                        target: PathBuf::from(r.get::<_, String>(0)?),
                        backup: r.get::<_, Option<String>>(1)?.map(PathBuf::from),
                        written: r.get(2)?,
                        last_error: r.get(3)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            let mut ps = self.conn.prepare(
                "SELECT app_id, pid, program FROM run_pids WHERE run_id = ?1 ORDER BY pid",
            )?;
            let pids = ps
                .query_map([run_id], |r| {
                    Ok(OpenPid {
                        app_id: r.get(0)?,
                        pid: r.get::<_, i64>(1)? as u32,
                        program: r.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            out.push(OpenRun {
                run_id,
                project_slug,
                started_at,
                owner_pid: owner_pid.map(|p| p as u32),
                owner_start,
                backups,
                pids,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_runs_are_those_with_backups_and_no_end() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        let r1 = db.run_start(None, EnvName::Local, Mode::Run).unwrap();
        let r2 = db.run_start(None, EnvName::Dev, Mode::Test).unwrap();
        assert!(db.runs_open().unwrap().is_empty(), "no backups yet");
        let b = Backup {
            target: PathBuf::from("/x/.env"),
            backup: Some(PathBuf::from("/x/.env.issei.bak")),
            written: Some("fnv1a:0123".into()),
            last_error: None,
        };
        let c = Backup {
            target: PathBuf::from("/y/.env"),
            backup: None,
            written: None,
            last_error: None,
        };
        db.run_add_backup(r1, &b).unwrap();
        db.run_add_backup(r1, &c).unwrap();
        db.run_add_backup(r2, &b).unwrap();
        let web = OpenPid {
            app_id: "web".into(),
            pid: 4242,
            program: "npm".into(),
        };
        db.run_add_pid(r1, &web).unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].run_id, r1);
        assert_eq!(open[0].backups, vec![b.clone(), c.clone()]);
        assert_eq!(open[0].pids, vec![web.clone()]);
        assert!(open[1].pids.is_empty());
        // The run is ours: owned by this process, which is alive.
        assert_eq!(open[0].owner_pid, Some(std::process::id()));
        assert!(open[0].owner_start.is_some());
        assert!(open[0].owner_alive());
        db.run_disown(r2).unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(open[1].owner_pid, None);
        assert!(!open[1].owner_alive(), "no owner recorded = crashed");
        // A restore that could not put a file back says why, until it
        // can.
        db.run_set_backup_error(r1, &b.target, Some("Permission denied (os error 13)"))
            .unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(
            open[0].backups[0].last_error.as_deref(),
            Some("Permission denied (os error 13)")
        );
        assert_eq!(open[0].backups[1].last_error, None);
        db.run_set_backup_error(r1, &b.target, None).unwrap();
        assert_eq!(db.runs_open().unwrap()[0].backups[0].last_error, None);
        // One file back, the groups stopped: the run stays open with the
        // rest.
        db.run_drop_backup(r1, &c.target).unwrap();
        db.run_drop_pids(r1).unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(open[0].backups, vec![b.clone()]);
        assert!(open[0].pids.is_empty());
        db.run_end(r1, "stopped").unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].run_id, r2);
        // A run that only started processes (no .env touched) is open too.
        let r3 = db.run_start(None, EnvName::Qa, Mode::Run).unwrap();
        db.run_add_pid(r3, &web).unwrap();
        assert_eq!(db.runs_open().unwrap().len(), 2);
        db.run_end(r3, "stopped").unwrap();
        assert_eq!(db.runs_open().unwrap().len(), 1);
        let (ended, outcome): (Option<String>, Option<String>) = db
            .conn()
            .query_row(
                "SELECT ended_at, outcome FROM runs WHERE id = ?1",
                [r1],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(ended.is_some());
        assert_eq!(outcome.as_deref(), Some("stopped"));
    }
}
