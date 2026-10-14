//! `runs` and `run_backups`: the launch history and the crash-recovery
//! journal. A backup row is written *before* its `.env` is touched and
//! removed when the run ends, so rows of a run with no `ended_at` are
//! exactly the files a crashed issei left behind.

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
}

/// A run that never ended, with its outstanding backups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRun {
    pub run_id: i64,
    pub project_slug: Option<String>,
    pub started_at: String,
    pub backups: Vec<Backup>,
}

impl Db {
    pub fn run_start(
        &self,
        project_id: Option<i64>,
        env: EnvName,
        mode: Mode,
    ) -> anyhow::Result<i64> {
        self.conn.execute(
            "INSERT INTO runs (project_id, env, mode, started_at) VALUES (?1, ?2, ?3, ?4)",
            params![project_id, env.as_str(), mode.to_string(), now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn run_add_backup(&self, run_id: i64, b: &Backup) -> anyhow::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO run_backups (run_id, target, backup) VALUES (?1, ?2, ?3)",
            params![
                run_id,
                b.target.display().to_string(),
                b.backup.as_ref().map(|p| p.display().to_string())
            ],
        )?;
        Ok(())
    }

    /// Mark the run finished and drop its backups (they were restored).
    pub fn run_end(&self, run_id: i64, outcome: &str) -> anyhow::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE runs SET ended_at = ?2, outcome = ?3 WHERE id = ?1",
            params![run_id, now(), outcome],
        )?;
        tx.execute("DELETE FROM run_backups WHERE run_id = ?1", [run_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Runs with no `ended_at` that still own backups.
    pub fn runs_open(&self) -> anyhow::Result<Vec<OpenRun>> {
        let mut st = self.conn.prepare(
            "SELECT r.id, p.slug, r.started_at FROM runs r LEFT JOIN projects p ON p.id = r.project_id
             WHERE r.ended_at IS NULL AND EXISTS (SELECT 1 FROM run_backups b WHERE b.run_id = r.id)
             ORDER BY r.id",
        )?;
        let runs: Vec<(i64, Option<String>, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for (run_id, project_slug, started_at) in runs {
            let mut bs = self.conn.prepare(
                "SELECT target, backup FROM run_backups WHERE run_id = ?1 ORDER BY target",
            )?;
            let backups = bs
                .query_map([run_id], |r| {
                    Ok(Backup {
                        target: PathBuf::from(r.get::<_, String>(0)?),
                        backup: r.get::<_, Option<String>>(1)?.map(PathBuf::from),
                    })
                })?
                .collect::<Result<_, _>>()?;
            out.push(OpenRun {
                run_id,
                project_slug,
                started_at,
                backups,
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
        };
        let c = Backup {
            target: PathBuf::from("/y/.env"),
            backup: None,
        };
        db.run_add_backup(r1, &b).unwrap();
        db.run_add_backup(r1, &c).unwrap();
        db.run_add_backup(r2, &b).unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].run_id, r1);
        assert_eq!(open[0].backups, vec![b.clone(), c.clone()]);
        db.run_end(r1, "stopped").unwrap();
        let open = db.runs_open().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].run_id, r2);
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
