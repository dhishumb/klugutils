//! The registry: what this machine has installed, and every run.
//!
//! Plain SQLite (no secrets in it), mode 600, its schema version in
//! `user_version`. Before a migration the file is copied to
//! `registry.db.pre-<old version>`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use crate::util::{Result, now_secs, private_dir, set_mode};

/// Each entry takes the schema from version `i` to `i + 1`.
pub const MIGRATIONS: &[&str] = &[
    // 1: the schema of docs/PLAN.md, Design 2.
    "CREATE TABLE tenants(
        name TEXT PRIMARY KEY,
        selected INTEGER,
        state TEXT NOT NULL DEFAULT 'never',
        installed_version TEXT,
        installed_tree TEXT,
        installed_commit TEXT,
        binaries_json TEXT,
        binaries_sha256_json TEXT,
        identity TEXT,
        installed_at INTEGER
    );
    CREATE TABLE runs(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        started INTEGER NOT NULL,
        finished INTEGER,
        host TEXT,
        command TEXT NOT NULL,
        result TEXT
    );
    CREATE TABLE steps(
        run_id INTEGER NOT NULL REFERENCES runs(id),
        tenant TEXT NOT NULL,
        from_version TEXT,
        to_version TEXT,
        from_tree TEXT,
        to_tree TEXT,
        result TEXT NOT NULL,
        backup_path TEXT,
        log_path TEXT,
        seconds INTEGER
    );
    CREATE TABLE machine(key TEXT PRIMARY KEY, value TEXT);",
];

pub struct Registry {
    conn: Connection,
}

/// A tenant as the registry has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TenantRow {
    pub name: String,
    pub selected: Option<bool>,
    pub state: String,
    pub installed_version: Option<String>,
    pub installed_tree: Option<String>,
    pub installed_commit: Option<String>,
    pub binaries: Vec<String>,
    pub sha256: BTreeMap<String, String>,
    pub identity: Option<String>,
    pub installed_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Run {
    pub id: i64,
    pub started: i64,
    pub finished: Option<i64>,
    pub host: String,
    pub command: String,
    pub result: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Step {
    pub run_id: i64,
    pub tenant: String,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
    pub from_tree: Option<String>,
    pub to_tree: Option<String>,
    pub result: String,
    /// Where `klug migrate` archived the tenant's old folders.
    pub backup_path: Option<String>,
    pub log_path: Option<String>,
    pub seconds: i64,
}

fn sql(e: rusqlite::Error) -> String {
    format!("registry: {e}")
}

pub fn path(klug_home: &Path) -> PathBuf {
    klug_home.join("registry.db")
}

impl Registry {
    /// Opens (creating, mode 600) and migrates the registry for writing.
    pub fn open(klug_home: &Path) -> Result<Registry> {
        Self::open_with(klug_home, MIGRATIONS)
    }

    /// [`open`](Self::open) with a given migration list (tests add one).
    pub fn open_with(klug_home: &Path, migrations: &[&str]) -> Result<Registry> {
        private_dir(klug_home)?;
        let file = path(klug_home);
        if !file.exists() {
            crate::util::write_private(&file, b"")?;
        }
        let conn = Connection::open(&file).map_err(sql)?;
        set_mode(&file, 0o600)?;
        migrate(&conn, &file, migrations)?;
        let reg = Registry { conn };
        reg.set_machine("os", std::env::consts::OS)?;
        reg.set_machine("arch", std::env::consts::ARCH)?;
        Ok(reg)
    }

    /// Opens the registry for reading only. A missing registry reads as an
    /// empty one, and nothing is created.
    pub fn open_read(klug_home: &Path) -> Result<Registry> {
        let file = path(klug_home);
        if !file.exists() {
            let conn = Connection::open_in_memory().map_err(sql)?;
            for m in MIGRATIONS {
                conn.execute_batch(m).map_err(sql)?;
            }
            return Ok(Registry { conn });
        }
        let conn =
            Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(sql)?;
        let v = version(&conn)?;
        if v != MIGRATIONS.len() as i64 {
            return Err(format!(
                "registry schema {v} is not this klug's ({}); `klug adopt` or `klug install` migrates it (keeping a copy)",
                MIGRATIONS.len()
            ));
        }
        Ok(Registry { conn })
    }

    /// A fact about this machine (`app_dir`, `migrate_snapshot`, ...).
    pub fn machine(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM machine WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)
    }

    pub fn set_machine(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO machine(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn tenant(&self, name: &str) -> Result<Option<TenantRow>> {
        self.conn
            .query_row(
                "SELECT name, selected, state, installed_version, installed_tree,
                        installed_commit, binaries_json, binaries_sha256_json,
                        identity, installed_at
                 FROM tenants WHERE name = ?1",
                params![name],
                |r| {
                    let bins: Option<String> = r.get(6)?;
                    let sums: Option<String> = r.get(7)?;
                    Ok(TenantRow {
                        name: r.get(0)?,
                        selected: r.get::<_, Option<i64>>(1)?.map(|s| s != 0),
                        state: r.get(2)?,
                        installed_version: r.get(3)?,
                        installed_tree: r.get(4)?,
                        installed_commit: r.get(5)?,
                        binaries: bins
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        sha256: sums
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        identity: r.get(8)?,
                        installed_at: r.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(sql)
    }

    pub fn set_selected(&self, name: &str, selected: bool) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO tenants(name, selected) VALUES(?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET selected = excluded.selected",
                params![name, selected as i64],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// Records an install (or an adoption): state `ok` and what is there.
    pub fn record(&self, row: &TenantRow) -> Result<()> {
        let bins = serde_json::to_string(&row.binaries).map_err(|e| e.to_string())?;
        let sums = serde_json::to_string(&row.sha256).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO tenants(name, state, installed_version, installed_tree,
                    installed_commit, binaries_json, binaries_sha256_json, identity, installed_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(name) DO UPDATE SET
                    state = excluded.state,
                    installed_version = excluded.installed_version,
                    installed_tree = excluded.installed_tree,
                    installed_commit = excluded.installed_commit,
                    binaries_json = excluded.binaries_json,
                    binaries_sha256_json = excluded.binaries_sha256_json,
                    identity = excluded.identity,
                    installed_at = excluded.installed_at",
                params![
                    row.name,
                    row.state,
                    row.installed_version,
                    row.installed_tree,
                    row.installed_commit,
                    bins,
                    sums,
                    row.identity,
                    row.installed_at
                ],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn set_state(&self, name: &str, state: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO tenants(name, state) VALUES(?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET state = excluded.state",
                params![name, state],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn start_run(&self, host: &str, command: &str) -> Result<i64> {
        self.conn
            .execute(
                "INSERT INTO runs(started, host, command) VALUES(?1, ?2, ?3)",
                params![now_secs(), host, command],
            )
            .map_err(sql)?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_run(&self, id: i64, result: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE runs SET finished = ?2, result = ?3 WHERE id = ?1",
                params![id, now_secs(), result],
            )
            .map_err(sql)?;
        Ok(())
    }

    pub fn add_step(&self, s: &Step) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO steps(run_id, tenant, from_version, to_version, from_tree,
                    to_tree, result, backup_path, log_path, seconds)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    s.run_id,
                    s.tenant,
                    s.from_version,
                    s.to_version,
                    s.from_tree,
                    s.to_tree,
                    s.result,
                    s.backup_path,
                    s.log_path,
                    s.seconds
                ],
            )
            .map_err(sql)?;
        Ok(())
    }

    /// Runs, newest first.
    pub fn runs(&self) -> Result<Vec<Run>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT id, started, finished, host, command, result FROM runs ORDER BY id DESC",
            )
            .map_err(sql)?;
        let rows = st
            .query_map([], |r| {
                Ok(Run {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    finished: r.get(2)?,
                    host: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    command: r.get(4)?,
                    result: r.get(5)?,
                })
            })
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)
    }

    pub fn steps(&self, run_id: i64) -> Result<Vec<Step>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT run_id, tenant, from_version, to_version, from_tree, to_tree,
                        result, backup_path, log_path, seconds
                 FROM steps WHERE run_id = ?1 ORDER BY rowid",
            )
            .map_err(sql)?;
        let rows = st
            .query_map(params![run_id], |r| {
                Ok(Step {
                    run_id: r.get(0)?,
                    tenant: r.get(1)?,
                    from_version: r.get(2)?,
                    to_version: r.get(3)?,
                    from_tree: r.get(4)?,
                    to_tree: r.get(5)?,
                    result: r.get(6)?,
                    backup_path: r.get(7)?,
                    log_path: r.get(8)?,
                    seconds: r.get::<_, Option<i64>>(9)?.unwrap_or(0),
                })
            })
            .map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)
    }

    /// The tenants klug installed (an `ok` step of an install, update or
    /// migrate run; not an adoption) in run `first` and the runs after it.
    pub fn installed_since(&self, first: i64) -> Result<BTreeSet<String>> {
        let mut st = self
            .conn
            .prepare("SELECT DISTINCT tenant FROM steps WHERE run_id >= ?1 AND result = 'ok'")
            .map_err(sql)?;
        let rows = st.query_map(params![first], |r| r.get(0)).map_err(sql)?;
        rows.collect::<std::result::Result<_, _>>().map_err(sql)
    }

    /// The newest run's id (0 with none).
    pub fn last_run(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM runs", [], |r| r.get(0))
            .map_err(sql)
    }
}

fn version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(sql)
}

/// Brings `conn` to `migrations.len()`, copying the file first when it
/// already holds a schema.
fn migrate(conn: &Connection, file: &Path, migrations: &[&str]) -> Result<()> {
    let from = version(conn)?;
    let to = migrations.len() as i64;
    if from > to {
        return Err(format!(
            "registry schema {from} is newer than this klug understands ({to}); update klugutils"
        ));
    }
    if from == to {
        return Ok(());
    }
    if from > 0 {
        let backup = file.with_file_name(format!("registry.db.pre-{from}"));
        std::fs::copy(file, &backup)
            .map_err(|e| format!("copy the registry to {}: {e}", backup.display()))?;
        set_mode(&backup, 0o600)?;
    }
    for (i, m) in migrations.iter().enumerate().skip(from as usize) {
        let next = i as i64 + 1;
        conn.execute_batch(&format!(
            "BEGIN; {m}; PRAGMA user_version = {next}; COMMIT;"
        ))
        .map_err(|e| {
            let _ = conn.execute_batch("ROLLBACK");
            format!("registry migration to {next}: {e}")
        })?;
    }
    Ok(())
}
