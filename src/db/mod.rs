//! The store: one SQLite file. Everything issei remembers lives here;
//! nothing is written into the projects it manages except the `.env`
//! handed to an app at launch (and taken back on stop).
//!
//! The file is 0600 inside a 0700 directory because prod values sit in
//! it in plaintext. Values are never logged.

pub mod browse;
mod envs;
mod journal;
mod profiles;
mod projects;
mod settings;
mod stories;
mod tokens;

use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

use anyhow::Context;
use rusqlite::Connection;

pub use envs::LintRow;
pub use journal::{Backup, OpenPid, OpenRun};
pub use tokens::{CachedToken, EARLY_SECS, NO_EXPIRY_REUSE_SECS, now_secs};

/// Schema version this binary writes. Bump with every entry added to
/// [`MIGRATIONS`].
pub const SCHEMA_VERSION: i32 = 9;

/// One SQL script per schema version, applied in order on open.
const MIGRATIONS: &[&str] = &[
    // v1
    r#"
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE projects (
    id       INTEGER PRIMARY KEY,
    slug     TEXT NOT NULL UNIQUE,
    name     TEXT NOT NULL,
    root     TEXT NOT NULL UNIQUE,
    added_at TEXT NOT NULL
);
CREATE TABLE apps (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    app_id        TEXT NOT NULL,
    name          TEXT NOT NULL,
    dir           TEXT NOT NULL,
    kind          TEXT NOT NULL,
    role          TEXT NOT NULL,
    enabled       INTEGER NOT NULL DEFAULT 1,
    sample        TEXT,
    env_target    TEXT NOT NULL,
    port_key      TEXT,
    default_port  INTEGER,
    run_json      TEXT NOT NULL DEFAULT '[]',
    test_json     TEXT NOT NULL DEFAULT '[]',
    debug_json    TEXT NOT NULL DEFAULT '[]',
    debug_pre_json TEXT NOT NULL DEFAULT '[]',
    debug_kind    TEXT NOT NULL DEFAULT 'none',
    debug_program TEXT,
    required_json TEXT NOT NULL DEFAULT '[]',
    position      INTEGER NOT NULL DEFAULT 0,
    UNIQUE(project_id, app_id)
);
CREATE TABLE env_vars (
    app_id     INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
    env        TEXT NOT NULL CHECK(env IN ('local','dev','qa','prod')),
    key        TEXT NOT NULL,
    value      TEXT NOT NULL DEFAULT '',
    position   INTEGER NOT NULL DEFAULT 0,
    comment    TEXT,
    secret     INTEGER NOT NULL DEFAULT 0,
    required   INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(app_id, env, key)
);
CREATE TABLE runs (
    id         INTEGER PRIMARY KEY,
    project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL,
    env        TEXT NOT NULL,
    mode       TEXT NOT NULL,
    started_at TEXT NOT NULL,
    ended_at   TEXT,
    outcome    TEXT
);
CREATE TABLE run_backups (
    run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    target TEXT NOT NULL,
    backup TEXT,
    PRIMARY KEY(run_id, target)
);
CREATE TABLE lock (
    id    INTEGER PRIMARY KEY CHECK(id = 1),
    pid   INTEGER NOT NULL,
    host  TEXT NOT NULL,
    since TEXT NOT NULL
);
"#,
    // v2: the work half — stories, the repos each one touches, the
    // agent transcript.
    r#"
CREATE TABLE stories (
    id          INTEGER PRIMARY KEY,
    key         TEXT NOT NULL UNIQUE,
    url         TEXT,
    summary     TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    status      TEXT,
    issue_type  TEXT,
    source      TEXT NOT NULL DEFAULT 'manual',
    state       TEXT NOT NULL DEFAULT 'new',
    fetched_at  TEXT,
    created_at  TEXT NOT NULL
);
CREATE TABLE story_repos (
    story_id   INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    branch     TEXT,
    position   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(story_id, project_id)
);
CREATE TABLE story_turns (
    id         INTEGER PRIMARY KEY,
    story_id   INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
    role       TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TEXT NOT NULL
);
"#,
    // v3: what the developer told the agent while picking a story up,
    // and run profiles (a named set of apps + env + mode).
    r#"
ALTER TABLE stories ADD COLUMN notes TEXT NOT NULL DEFAULT '';
CREATE TABLE profiles (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE,
    env        TEXT NOT NULL,
    mode       TEXT NOT NULL,
    apps_json  TEXT NOT NULL,
    created_at TEXT NOT NULL
);
"#,
    // v4: the story API's bearer tokens, kept until they expire so one
    // token serves every call (and the next start). `value` so the
    // store tab masks it.
    r#"
CREATE TABLE tokens (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL
);
"#,
    // v5: the process groups a run started, so a restore after a crash
    // (issei SIGKILLed, the launcher that ran it gone) can stop the apps
    // it left running, not only put the .env files back.
    r#"
CREATE TABLE run_pids (
    run_id  INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    app_id  TEXT NOT NULL,
    pid     INTEGER NOT NULL,
    program TEXT NOT NULL,
    PRIMARY KEY(run_id, pid)
);
"#,
    // v6: which issei owns a run (its pid and the start stamp `ps`
    // prints for it), so a restore can tell a run that is still going
    // in another issei from one whose issei died, and leave the first
    // alone.
    r#"
ALTER TABLE runs ADD COLUMN owner_pid INTEGER;
ALTER TABLE runs ADD COLUMN owner_start TEXT;
"#,
    // v7: a fingerprint of the .env issei wrote over the original, so a
    // restore whose backup is gone can tell "already put back" (the
    // target changed) from "the original is lost" (issei's file is
    // still there) instead of calling both success.
    r#"
ALTER TABLE run_backups ADD COLUMN written TEXT;
"#,
    // v8: why the last restore could not put a file back (a permission
    // error, a lost original), so the next dry run can still say it.
    r#"
ALTER TABLE run_backups ADD COLUMN last_error TEXT;
"#,
    // v9: what a launch does with an app's own env file (replace,
    // issei-wins, project-wins); NULL = the *env policy* setting.
    r#"
ALTER TABLE apps ADD COLUMN env_policy TEXT;
"#,
];

/// Where the store lives: `$ISSEI_HOME`, else `$XDG_CONFIG_HOME/issei`,
/// else `~/.config/issei`.
pub fn store_root() -> anyhow::Result<PathBuf> {
    if let Some(p) = std::env::var_os("ISSEI_HOME") {
        return Ok(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(p).join("issei"));
    }
    let base = directories::BaseDirs::new().context("no home directory")?;
    Ok(base.home_dir().join(".config").join("issei"))
}

/// An open store. Not `Sync`: the UI thread owns one; a background task
/// that must write opens its own with [`Db::open`].
pub struct Db {
    conn: Connection,
    root: PathBuf,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db").field("root", &self.root).finish()
    }
}

/// Create `dir` (and its parents) owner-only, or tighten an existing
/// one to 0700: every directory under the store goes through here, so
/// whichever is created first (the log dir is, on a first start) the
/// root never stays world-readable.
pub fn private_dir(dir: &Path) -> anyhow::Result<()> {
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("create {}", dir.display()))?;
    }
    let mode = std::fs::metadata(dir)?.permissions().mode() & 0o777;
    if mode != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("chmod 700 {}", dir.display()))?;
    }
    Ok(())
}

impl Db {
    /// Open (creating directory, file and schema as needed) the store
    /// under `root`. Idempotent; a newer schema than this binary knows
    /// is refused.
    pub fn open(root: &Path) -> anyhow::Result<Self> {
        private_dir(root)?;
        let path = root.join("issei.db");
        let fresh = !path.exists();
        let conn = Connection::open(&path).with_context(|| format!("open {}", path.display()))?;
        if fresh {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Self {
            conn,
            root: root.to_path_buf(),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Open at [`store_root`].
    pub fn open_default() -> anyhow::Result<Self> {
        Self::open(&store_root()?)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Directory for generated launch configs (created on demand).
    pub fn launch_dir(&self) -> anyhow::Result<PathBuf> {
        let d = self.root.join("launch");
        private_dir(&d)?;
        Ok(d)
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn schema_version(&self) -> anyhow::Result<i32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    fn migrate(&self) -> anyhow::Result<()> {
        let have = self.schema_version()?;
        if have > SCHEMA_VERSION {
            anyhow::bail!(
                "store schema v{have} is newer than this issei (v{SCHEMA_VERSION}); upgrade issei"
            );
        }
        for (i, sql) in MIGRATIONS.iter().enumerate() {
            let v = i as i32 + 1;
            if v <= have {
                continue;
            }
            self.conn
                .execute_batch(&format!("BEGIN;{sql}PRAGMA user_version = {v};COMMIT;"))
                .with_context(|| format!("migrate store to v{v}"))?;
            tracing::info!("store migrated to v{v}");
        }
        Ok(())
    }

    /// Take the single-instance lock. A row left by a dead process is
    /// reclaimed; a live one refuses with its pid.
    pub fn lock(&self) -> anyhow::Result<()> {
        let me = std::process::id() as i64;
        let host = hostname();
        let held: Option<(i64, String)> = self
            .conn
            .query_row("SELECT pid, host FROM lock WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .ok();
        if let Some((pid, h)) = held
            && pid != me
            && h == host
            && pid_alive(pid)
        {
            anyhow::bail!("another issei (pid {pid}) has the store open");
        }
        self.conn.execute(
            "INSERT INTO lock (id, pid, host, since) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET pid = excluded.pid, host = excluded.host, since = excluded.since",
            rusqlite::params![me, host, now()],
        )?;
        Ok(())
    }

    /// Release the lock if this process holds it.
    pub fn unlock(&self) -> anyhow::Result<()> {
        self.conn.execute(
            "DELETE FROM lock WHERE id = 1 AND pid = ?1",
            [std::process::id() as i64],
        )?;
        Ok(())
    }
}

/// RFC 3339 UTC now, the timestamp format used throughout the store.
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn hostname() -> String {
    nix::unistd::gethostname()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "localhost".into())
}

/// Whether `pid` is a live process we may signal (kill -0).
pub fn pid_alive(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    match nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None) {
        Ok(()) => true,
        Err(nix::errno::Errno::EPERM) => true,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_tightens_a_world_readable_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let db = Db::open(&root).unwrap();
        let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let launch = db.launch_dir().unwrap();
        let mode = std::fs::metadata(&launch).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn open_creates_private_store_and_migrates_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let dmode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        let fmode = std::fs::metadata(root.join("issei.db"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dmode, 0o700);
        assert_eq!(fmode, 0o600);
        drop(db);
        // Reopen is idempotent.
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let tables: Vec<String> = db
            .conn()
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            tables,
            vec![
                "apps",
                "env_vars",
                "lock",
                "profiles",
                "projects",
                "run_backups",
                "run_pids",
                "runs",
                "settings",
                "stories",
                "story_repos",
                "story_turns",
                "tokens"
            ]
        );
    }

    #[test]
    fn newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        db.conn()
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(db);
        let err = Db::open(dir.path()).unwrap_err().to_string();
        assert!(err.contains("newer"), "{err}");
    }

    #[test]
    fn lock_refuses_a_live_holder_and_reclaims_a_dead_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(dir.path()).unwrap();
        db.lock().unwrap();
        db.lock().unwrap(); // re-entrant for the same pid
        // A dead pid: reclaimed.
        db.conn()
            .execute("UPDATE lock SET pid = 999999999", [])
            .unwrap();
        db.lock().unwrap();
        // Our parent is alive (and on this host): refused.
        let parent = nix::unistd::getppid().as_raw() as i64;
        db.conn()
            .execute("UPDATE lock SET pid = ?1", [parent])
            .unwrap();
        let err = db.lock().unwrap_err().to_string();
        assert!(err.contains("another issei"), "{err}");
        db.conn()
            .execute("UPDATE lock SET pid = ?1", [std::process::id() as i64])
            .unwrap();
        db.unlock().unwrap();
        let n: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM lock", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn store_root_honours_env() {
        // Not parallel-safe to set env in-process broadly; just check the
        // override path without touching XDG/HOME.
        let saved = std::env::var_os("ISSEI_HOME");
        // SAFETY: tests in this crate that read ISSEI_HOME do so only here.
        unsafe { std::env::set_var("ISSEI_HOME", "/tmp/issei-test-home") };
        assert_eq!(store_root().unwrap(), PathBuf::from("/tmp/issei-test-home"));
        unsafe {
            match saved {
                Some(v) => std::env::set_var("ISSEI_HOME", v),
                None => std::env::remove_var("ISSEI_HOME"),
            }
        }
    }
}
