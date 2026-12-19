//! The store: one SQLite file. Everything issei remembers lives here;
//! nothing is written into the projects it manages except the `.env`
//! handed to an app at launch (and taken back on stop).
//!
//! The file is SQLCipher (encrypted at rest; the key is in the macOS
//! Keychain, see [`key`]), 0600 inside a 0700 directory, because prod
//! values sit in it. A plaintext store from before 2.0 is migrated on
//! the first open and then deleted. Values are never logged.

pub mod browse;
mod envs;
mod journal;
pub mod key;
mod profiles;
mod projects;
mod projenv;
pub mod recovery;
pub mod secret_gate;
mod settings;
mod stories;
mod tokens;
pub mod transfer;
pub mod upgrade;
mod watch;

pub use watch::Fingerprint;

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
pub const SCHEMA_VERSION: i32 = 17;

/// The schema whose migration folds a store's twin apps (`crate::fold`).
const FOLD_SCHEMA: i32 = 16;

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
    // v10: the Python venv an app's commands run in (`auto` / NULL =
    // found by looking, `off`, or a path) and whether they go through
    // its bin/activate.
    r#"
ALTER TABLE apps ADD COLUMN venv TEXT;
ALTER TABLE apps ADD COLUMN venv_activate INTEGER NOT NULL DEFAULT 0;
"#,
    // v11: a default run profile per app (named after the app, else
    // `slug/app` when that name is taken; local, run), marked so a
    // program can tell it from one the user saved. Every app stored
    // before this gets its own here, once: one deleted later is not
    // made again (new apps get theirs in `projects::insert_*`).
    r#"
ALTER TABLE profiles ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0;
INSERT OR IGNORE INTO profiles (name, env, mode, apps_json, created_at, is_default)
SELECT CASE
         WHEN rn = 1 AND NOT EXISTS (SELECT 1 FROM profiles q WHERE q.name = app_id COLLATE NOCASE)
         THEN app_id
         ELSE slug || '/' || app_id
       END,
       'local', 'run', json_array(json_array(slug, app_id)),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 1
FROM (SELECT p.slug AS slug, a.app_id AS app_id,
             row_number() OVER (PARTITION BY lower(a.app_id)
                                ORDER BY p.id, a.position, a.id) AS rn
      FROM apps a JOIN projects p ON p.id = a.project_id);
"#,
    // v12: project onboarding with its env in the store. What onboarding
    // asked (library, GitHub, the gitops folder and its layout answers);
    // the environments read from gitops and their values; secrets (keys
    // the project's .env has and gitops does not, env '*' = every
    // environment); the master list of every key across projects; and
    // the run / debug configs detection made, copied at onboarding. A
    // project with no onboarding row launches as before.
    r#"
CREATE TABLE project_onboarding (
    project_id    INTEGER PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    library       INTEGER NOT NULL DEFAULT 0,
    github        TEXT,
    github_source TEXT NOT NULL DEFAULT 'none',
    gitops_path   TEXT,
    gitops_layout TEXT NOT NULL DEFAULT '{}',
    onboarded_at  TEXT NOT NULL,
    refreshed_at  TEXT
);
CREATE TABLE project_envs (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    env        TEXT NOT NULL,
    is_dev     INTEGER NOT NULL DEFAULT 0,
    file       TEXT,
    found_at   TEXT,
    position   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(project_id, env)
);
CREATE TABLE project_env_vars (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    env        TEXT NOT NULL,
    key        TEXT NOT NULL,
    value      TEXT NOT NULL DEFAULT '',
    secret     INTEGER NOT NULL DEFAULT 0,
    origin     TEXT NOT NULL,
    position   INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(project_id, env, key)
);
CREATE TABLE master_env (
    env        TEXT NOT NULL,
    key        TEXT NOT NULL,
    value      TEXT,
    status     TEXT NOT NULL,
    secret     INTEGER NOT NULL DEFAULT 0,
    projects   INTEGER NOT NULL,
    used_by    TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(env, key)
);
CREATE TABLE master_env_projects (
    env        TEXT NOT NULL,
    key        TEXT NOT NULL,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    value      TEXT NOT NULL,
    secret     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(env, key, project_id)
);
CREATE TABLE run_configs (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    app_row_id    INTEGER NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
    app_id        TEXT NOT NULL,
    mode          TEXT NOT NULL,
    argv_json     TEXT NOT NULL,
    pre_json      TEXT NOT NULL DEFAULT '[]',
    cwd           TEXT NOT NULL,
    debug_kind    TEXT NOT NULL DEFAULT 'none',
    debug_program TEXT,
    port_key      TEXT,
    default_port  INTEGER,
    origin        TEXT NOT NULL DEFAULT 'detected',
    created_at    TEXT NOT NULL,
    UNIQUE(app_row_id, mode, origin)
);
"#,
    // v13: where a project's gitops came from when it was named by the
    // repo's URL (host, org/repo, the branch the URL named, the folder in
    // it; with no gitops_path it is read through gh, nothing cloned), and
    // the env file its secrets are read from (NULL = not chosen: the
    // first one found; '' = none). A v12 row keeps its gitops_path and
    // reads as before.
    r#"
ALTER TABLE project_onboarding ADD COLUMN gitops_host TEXT;
ALTER TABLE project_onboarding ADD COLUMN gitops_repo TEXT;
ALTER TABLE project_onboarding ADD COLUMN gitops_ref TEXT;
ALTER TABLE project_onboarding ADD COLUMN gitops_sub TEXT;
ALTER TABLE project_onboarding ADD COLUMN env_file TEXT;
"#,
    // v14: the store is where a gitops project's env lives; gitops is
    // only imported. Each value keeps the last value gitops gave for it
    // (`gitops_value`, NULL = gitops never had it), so an edit (origin
    // `edited`) can be told from an untouched import (origin `gitops`),
    // and `gitops_differs` marks an edited value a refresh found gitops
    // changing. The `.env` secrets stored for every env (`*`) become
    // values of the lower envs only: `local` (when the dev env is
    // stored) and `dit` (when stored); every other env shows the key as
    // a placeholder. A secret gitops also has (gitops won at launch)
    // stays under `*`, and so does every secret of a project with
    // neither `local` nor `dit`: those launch exactly as before.
    r#"
ALTER TABLE project_env_vars ADD COLUMN gitops_value TEXT;
ALTER TABLE project_env_vars ADD COLUMN gitops_differs INTEGER NOT NULL DEFAULT 0;
UPDATE project_env_vars SET gitops_value = value WHERE origin = 'gitops';
CREATE TEMP TABLE v14_moved AS
    SELECT s.project_id, s.key FROM project_env_vars s
    WHERE s.env = '*'
      AND EXISTS (SELECT 1 FROM project_envs e
                  WHERE e.project_id = s.project_id AND (e.is_dev = 1 OR e.env = 'dit'))
      AND NOT EXISTS (SELECT 1 FROM project_env_vars g
                      WHERE g.project_id = s.project_id AND g.key = s.key AND g.origin = 'gitops');
INSERT OR IGNORE INTO project_env_vars
    (project_id, env, key, value, secret, origin, position, updated_at)
    SELECT s.project_id, 'local', s.key, s.value, s.secret, s.origin, s.position, s.updated_at
    FROM project_env_vars s JOIN v14_moved m ON m.project_id = s.project_id AND m.key = s.key
    WHERE s.env = '*'
      AND EXISTS (SELECT 1 FROM project_envs e WHERE e.project_id = s.project_id AND e.is_dev = 1);
INSERT OR IGNORE INTO project_env_vars
    (project_id, env, key, value, secret, origin, position, updated_at)
    SELECT s.project_id, 'dit', s.key, s.value, s.secret, s.origin, s.position, s.updated_at
    FROM project_env_vars s JOIN v14_moved m ON m.project_id = s.project_id AND m.key = s.key
    WHERE s.env = '*'
      AND EXISTS (SELECT 1 FROM project_envs e WHERE e.project_id = s.project_id AND e.env = 'dit');
DELETE FROM project_env_vars
    WHERE env = '*' AND EXISTS (SELECT 1 FROM v14_moved m
                                WHERE m.project_id = project_env_vars.project_id
                                  AND m.key = project_env_vars.key);
DROP TABLE v14_moved;
"#,
    // v15: the owner's own word on whether a key of a gitops project is
    // a secret (`#` in the Env tab, `issei env mark`), per key across
    // every env. It wins over the name rule and over what the stored
    // values say, and no import (onboarding again, a refresh) changes
    // it: a value stored later for the key takes this flag. Nothing is
    // moved: a store's values keep the flags they had.
    r#"
CREATE TABLE project_key_marks (
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    key        TEXT NOT NULL,
    secret     INTEGER NOT NULL,
    marked_at  TEXT NOT NULL,
    PRIMARY KEY(project_id, key)
);
"#,
    // v16: one program is one app. The launch configuration (by name)
    // whose debug setup an app took when a config that runs its program
    // was folded into it, instead of being an app of its own. The fold
    // of a store's existing twins runs right after this, in Rust
    // (`crate::fold`, it reads each project's launch configs).
    r#"
ALTER TABLE apps ADD COLUMN debug_from TEXT;
"#,
    // v17: the app's *native debug* setting (`auto` / `on` / `off`;
    // NULL = auto): a debug launch of a Python app that loads a Rust
    // extension also offers lldb on the Python process.
    r#"
ALTER TABLE apps ADD COLUMN native_debug TEXT;
"#,
];

/// Where the store lives: `$ISSEI_HOME`, else `~/.klugutils/data/issei`
/// (`$KLUG_HOME/data/issei`), whether or not it exists yet (klug-paths'
/// `data_dir`). The old `$XDG_CONFIG_HOME/issei` / `~/.config/issei` is
/// never looked at to decide where the store is ([`unmigrated_line`]).
pub fn store_root() -> anyhow::Result<PathBuf> {
    store_root_in(&klug_paths::System)
}

/// [`store_root`] with the environment given.
pub fn store_root_in(env: &dyn klug_paths::Env) -> anyhow::Result<PathBuf> {
    if let Some(p) = env.var_os(key::HOME_VAR) {
        return Ok(PathBuf::from(p));
    }
    klug_paths::data_dir_in(env, klug_paths::Product::Issei).context("no home directory")
}

/// The one line issei prints at start when its store was never moved:
/// the old folder still holds it and `~/.klugutils/data/issei` does not
/// exist. `None` when `$ISSEI_HOME` names the store. Issei carries on with
/// the new folder; nothing is moved.
pub fn unmigrated_line() -> Option<String> {
    unmigrated_line_in(&klug_paths::System)
}

/// [`unmigrated_line`] with the environment given.
pub fn unmigrated_line_in(env: &dyn klug_paths::Env) -> Option<String> {
    if env.var_os(key::HOME_VAR).is_some() {
        return None;
    }
    let old = klug_paths::unmigrated_in(env, klug_paths::Product::Issei)?;
    Some(format!(
        "issei: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
        old.display()
    ))
}

/// An open store. Not `Sync`: the UI thread owns one; a background task
/// that must write opens its own with [`Db::open`].
pub struct Db {
    conn: Connection,
    root: PathBuf,
    /// The key it was opened with, for a copy kept before a change
    /// ([`Db::keep_copy`]); never shown, never written but into that copy.
    key: Option<key::Key>,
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

/// Set by the TUI before it opens the store: nothing may reach the
/// terminal from here while the alternate screen is up.
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_quiet() {
    QUIET.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A line for the person at the terminal (stderr), unless the TUI is
/// about to own the screen; the log gets it either way.
fn announce(line: &str) {
    tracing::info!("{line}");
    if !QUIET.load(std::sync::atomic::Ordering::Relaxed) {
        eprintln!("{line}");
    }
}

/// `issei.db` as SQLite's own file header reads: a store from before
/// 2.0, or one some other tool wrote. An empty file is not one.
pub fn is_plaintext(path: &Path) -> anyhow::Result<bool> {
    use std::io::Read;
    let mut head = [0u8; 16];
    let mut f = std::fs::File::open(path)?;
    match f.read_exact(&mut head) {
        Ok(()) => Ok(&head == b"SQLite format 3\0"),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Open `path` with `k` and prove the key fits (SQLCipher only finds
/// out on the first read). `cipher_memory_security` keeps key material
/// out of freed memory.
pub fn open_encrypted(path: &Path, k: &key::Key) -> anyhow::Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
    apply_key(&conn, &k.pragma_literal())?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|e| {
            anyhow::anyhow!(
                "{} cannot be read with the key the {} holds ({e}); it was made with another key",
                path.display(),
                key::KEYSTORE
            )
        })?;
    Ok(conn)
}

/// `PRAGMA key` as the very first statement, with the literal as is:
/// `"x'<hex>'"` is a raw key, `'<text>'` a passphrase (SQLCipher's
/// default KDF). A bound parameter would turn the raw form into a
/// passphrase, so this is text, never `pragma_update`.
pub fn apply_key(conn: &Connection, key_literal: &str) -> anyhow::Result<()> {
    if key_literal == "''" {
        // A plaintext copy (tests, and a store from before 2.0): SQLCipher
        // refuses an empty key, and there is nothing to apply.
        return Ok(());
    }
    conn.execute_batch(&format!(
        "PRAGMA key = {key_literal}; PRAGMA cipher_memory_security = ON;"
    ))
    .context("PRAGMA key")
}

/// A passphrase as a `PRAGMA key` literal.
pub fn passphrase_literal(pass: &str) -> String {
    format!("'{}'", pass.replace('\'', "''"))
}

fn plaintext_aside(path: &Path) -> PathBuf {
    path.with_extension("db.plain")
}

/// Delete a SQLite file with its `-wal` and `-shm`, quietly.
fn remove_with_sidecars(path: &Path) {
    for p in [
        path.to_path_buf(),
        PathBuf::from(format!("{}-wal", path.display())),
        PathBuf::from(format!("{}-shm", path.display())),
    ] {
        let _ = std::fs::remove_file(p);
    }
}

/// Rows per table, for the checks after a copy.
pub fn table_counts(conn: &Connection) -> anyhow::Result<Vec<(String, i64)>> {
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for n in names {
        let c: i64 = conn.query_row(&format!("SELECT count(*) FROM \"{n}\""), [], |r| r.get(0))?;
        out.push((n, c));
    }
    Ok(out)
}

/// Copy the database open in `from` into a new file at `to`, encrypted
/// with `key` (`Some(raw key)` or a passphrase literal), through
/// `sqlcipher_export`, keeping `user_version`. `to` must not exist.
/// Checked after: `integrity_check` and the row counts of every table.
pub fn export_copy(from: &Connection, to: &Path, key_literal: &str) -> anyhow::Result<()> {
    let to_sql = to.display().to_string().replace('\'', "''");
    from.execute_batch(&format!(
        "ATTACH DATABASE '{to_sql}' AS copy KEY {key_literal};"
    ))
    .context("attach the copy")?;
    let exported = from
        .query_row("SELECT sqlcipher_export('copy')", [], |_| Ok(()))
        .context("sqlcipher_export");
    from.execute_batch("DETACH DATABASE copy;")
        .context("detach the copy")?;
    exported?;
    let version: i32 = from.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let want = table_counts(from)?;
    let copy = Connection::open(to)?;
    apply_key(&copy, key_literal)?;
    copy.pragma_update(None, "user_version", version)?;
    let ok: String = copy.pragma_query_value(None, "integrity_check", |r| r.get(0))?;
    anyhow::ensure!(ok == "ok", "integrity_check on the copy: {ok}");
    let got = table_counts(&copy)?;
    anyhow::ensure!(
        got == want,
        "the copy's row counts differ: {} table(s)",
        want.len()
    );
    drop(copy);
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// Turn a plaintext `issei.db` into a SQLCipher one under `k`, once:
/// export into a temp file beside it, check it (integrity, counts, and
/// that the key read back from the Keychain opens it), swap the files
/// and delete the plaintext with its `-wal` / `-shm`. A crash before
/// the swap leaves the plaintext in place for the next start.
fn migrate_plaintext(root: &Path, path: &Path, k: &key::Key) -> anyhow::Result<()> {
    let tmp = path.with_extension("db.enc.tmp");
    remove_with_sidecars(&tmp);
    let plain = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
    plain.busy_timeout(std::time::Duration::from_secs(5))?;
    // Never under a running issei: the TUI or a launch of the old
    // build would keep writing its journal into a file about to go.
    let plain = Db {
        conn: plain,
        root: root.to_path_buf(),
        key: None,
    };
    let held = plain.holders()?;
    if !held.is_empty() {
        return Err(upgrade::in_use(&held));
    }
    let plain = plain.conn;
    // Fold the WAL in so the file is whole before it is copied.
    let _ = plain.pragma_update(None, "wal_checkpoint", "TRUNCATE");
    let counts = table_counts(&plain)?;
    export_copy(&plain, &tmp, &k.pragma_literal())?;
    drop(plain);
    // The key as kept, not as generated: the plaintext only goes once
    // the copy opens with what the Keychain gives back.
    let back = key::reload(root)?;
    anyhow::ensure!(
        &back == k,
        "the {} gave back a different key; the plaintext store is kept",
        key::KEYSTORE
    );
    let check = open_encrypted(&tmp, &back)?;
    anyhow::ensure!(table_counts(&check)? == counts, "the copy does not match");
    drop(check);
    // The store as it was, encrypted: the checked copy is exactly that.
    let kept = upgrade::backup_path(root);
    if !kept.exists() {
        std::fs::copy(&tmp, &kept)?;
        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o600))?;
        upgrade::keep_last(root);
        announce(&format!(
            "store: a copy from before the migration is kept at {}",
            kept.display()
        ));
    }
    // The plaintext steps aside as the rollback copy (its WAL with it,
    // its shm not: that is rebuilt) and stays until `issei doctor` has
    // seen the new issei open the store; the installer puts it back if
    // that fails, so the user is where they started.
    let rollback = upgrade::rollback_path(root);
    std::fs::rename(path, &rollback)?;
    std::fs::set_permissions(&rollback, std::fs::Permissions::from_mode(0o600))?;
    let wal = format!("{}-wal", path.display());
    if Path::new(&wal).exists() {
        let _ = std::fs::rename(&wal, format!("{}-wal", rollback.display()));
    }
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    std::fs::rename(&tmp, path)?;
    remove_with_sidecars(path.with_extension("db.plain").as_path());
    let rows: i64 = counts.iter().map(|(_, n)| n).sum();
    tracing::info!(
        tables = counts.len(),
        rows,
        "store encrypted (SQLCipher); the plaintext is kept as {} until issei doctor passes",
        upgrade::ROLLBACK
    );
    announce(&format!(
        "store: encrypted; the plaintext from before is kept as {} until issei doctor sees this issei open the store",
        upgrade::ROLLBACK
    ));
    Ok(())
}

impl Db {
    /// Open (creating directory, file and schema as needed) the store
    /// under `root`. Idempotent; a newer schema than this binary knows
    /// is refused.
    pub fn open(root: &Path) -> anyhow::Result<Self> {
        private_dir(root)?;
        let path = root.join("issei.db");
        // A crash between the two renames of a migration left the
        // plaintext file aside and nothing in its place: put it back
        // and redo the migration.
        let plain_aside = plaintext_aside(&path);
        if !path.exists() && plain_aside.exists() {
            std::fs::rename(&plain_aside, &path)?;
        }
        let rollback = upgrade::rollback_path(root);
        if !path.exists() && rollback.exists() {
            std::fs::rename(&rollback, &path)?;
            let wal = format!("{}-wal", rollback.display());
            if Path::new(&wal).exists() {
                let _ = std::fs::rename(&wal, format!("{}-wal", path.display()));
            }
        }
        // The key first: without it nothing is opened or created. An
        // encrypted store only ever gets the key that is kept for it; a
        // fresh key is made for a new store or a plaintext one only.
        let encrypted_here = path.exists()
            && !is_plaintext(&path)?
            && std::fs::metadata(&path)
                .map(|m| m.len() > 0)
                .unwrap_or(false);
        let account = key::account_for(root);
        let k = if encrypted_here {
            key::load(root)?.ok_or_else(|| {
                anyhow::anyhow!(
                    "the store is encrypted but {} has no key for it (account {account}); restore it with: issei store recover, or issei store import <export>",
                    key::HERE
                )
            })?
        } else {
            key::load_or_create(root)?.0
        };
        if path.exists() && is_plaintext(&path)? {
            migrate_plaintext(root, &path, &k)?;
        }
        if plain_aside.exists() {
            // The migration finished; only the clean-up did not.
            remove_with_sidecars(&plain_aside);
        }
        let fresh = !path.exists();
        let conn = open_encrypted(&path, &k).map_err(|_| {
            anyhow::anyhow!(
                "{} key does not open the store (account {account}); restore it with: issei store recover, or issei store import <export>",
                key::HERE
            )
        })?;
        // The recovery copy of the key, when there is a recipient and
        // the blob is missing or sealed to an older one.
        match recovery::reseal_if_needed(root, &k) {
            Ok(Some(recipient)) => {
                tracing::info!(%recipient, "recovery: key sealed");
                if !QUIET.load(std::sync::atomic::Ordering::Relaxed) {
                    eprintln!("recovery: key sealed to {recipient}");
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("recovery: the key was not sealed: {e:#}"),
        }
        if fresh {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let mut db = Self {
            conn,
            root: root.to_path_buf(),
            key: None,
        };
        // A schema change is a migration too: the store as it was
        // first, encrypted under the same key, the last two kept.
        let have = db.schema_version()?;
        if have > 0
            && have < SCHEMA_VERSION
            && let Some(kept) = upgrade::keep_copy(root, &db.conn, &k)?
        {
            announce(&format!(
                "store: a copy from before the schema migration (v{have} → v{SCHEMA_VERSION}) is kept at {}",
                kept.display()
            ));
        }
        db.migrate()?;
        // v16: one program is one app. The twins a store from before it
        // holds (a launch config that runs an app's program, stored as
        // a second app) are folded once, right after the schema moved
        // (the copy from before is kept above). A folder that is not
        // there folds nothing; `issei app fold` does it later.
        if have > 0 && have < FOLD_SCHEMA {
            match crate::fold::run(&db, None, false) {
                Ok(folds) => {
                    for f in &folds {
                        announce(&format!("store: {}", f.line(false)));
                    }
                }
                Err(e) => tracing::warn!(
                    "store: the launch configs that are an app's debug setup were not folded: {e:#} (issei app fold --all does it)"
                ),
            }
        }
        if rollback.exists() {
            tracing::warn!(
                "the plaintext copy from before the migration is still here ({}); issei doctor deletes it once this issei opens the store",
                rollback.display()
            );
        }
        db.key = Some(k);
        Ok(db)
    }

    /// Keep a copy of the store as it is now (`issei.db.pre-<version>`,
    /// encrypted under its key, the last two kept) before a change a
    /// command makes on purpose (`issei app fold`). `None` when this
    /// version's copy is already there (it is never written over).
    pub fn keep_copy(&self) -> anyhow::Result<Option<PathBuf>> {
        let Some(k) = &self.key else {
            anyhow::bail!("the store's key is not at hand for a copy");
        };
        upgrade::keep_copy(&self.root, &self.conn, k)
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
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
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
pub(crate) mod tests {
    use super::*;

    /// What v12 added, dropped: a test that winds a store back to an
    /// older schema runs this first.
    pub(crate) const UNDO_V12: &str = "DROP TABLE run_configs; DROP TABLE master_env_projects;
        DROP TABLE master_env; DROP TABLE project_env_vars; DROP TABLE project_envs;
        DROP TABLE project_onboarding;";

    /// What v13 added, dropped (winding a store back to v12).
    pub(crate) const UNDO_V13: &str = "ALTER TABLE project_onboarding DROP COLUMN gitops_host;
        ALTER TABLE project_onboarding DROP COLUMN gitops_repo;
        ALTER TABLE project_onboarding DROP COLUMN gitops_ref;
        ALTER TABLE project_onboarding DROP COLUMN gitops_sub;
        ALTER TABLE project_onboarding DROP COLUMN env_file;";

    /// What v14 did, undone (winding a store back to v13): the `.env`
    /// secrets of `local` / `dit` back under `*` as 3.8.0 stored them,
    /// the new columns gone, and every edit or placeholder row dropped.
    pub(crate) const UNDO_V14: &str = "INSERT OR IGNORE INTO project_env_vars
            (project_id, env, key, value, secret, origin, position, updated_at, gitops_value, gitops_differs)
            SELECT project_id, '*', key, value, secret, origin, position, updated_at, NULL, 0
            FROM project_env_vars WHERE origin = 'dotenv' AND env IN ('local', 'dit');
        DELETE FROM project_env_vars WHERE env <> '*' AND origin <> 'gitops';
        ALTER TABLE project_env_vars DROP COLUMN gitops_value;
        ALTER TABLE project_env_vars DROP COLUMN gitops_differs;";

    /// What v15 added, dropped (winding a store back to v14).
    pub(crate) const UNDO_V15: &str = "DROP TABLE project_key_marks;";

    /// What v16 added, dropped (winding a store back to v15).
    pub(crate) const UNDO_V16: &str = "ALTER TABLE apps DROP COLUMN debug_from;";

    /// What v17 added, dropped (winding a store back to v16).
    pub(crate) const UNDO_V17: &str = "ALTER TABLE apps DROP COLUMN native_debug;";

    #[test]
    fn now_is_rfc3339_utc_to_the_second() {
        let n = now();
        assert_eq!(n.len(), 20, "{n}");
        assert!(n.ends_with('Z') && n.as_bytes()[10] == b'T', "{n}");
        assert!(n.parse::<jiff::Timestamp>().is_ok(), "{n}");
    }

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
                "master_env",
                "master_env_projects",
                "profiles",
                "project_env_vars",
                "project_envs",
                "project_key_marks",
                "project_onboarding",
                "projects",
                "run_backups",
                "run_configs",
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
    fn a_plaintext_store_is_encrypted_on_the_first_open_and_the_plaintext_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let path = root.join("issei.db");
        // A store with something in it.
        let db = Db::open(&root).unwrap();
        db.conn()
            .execute(
                "INSERT INTO settings (key, value) VALUES ('probe', 'kept')",
                [],
            )
            .unwrap();
        let want = table_counts(db.conn()).unwrap();
        let version = db.schema_version().unwrap();
        // Make the pre-2.0 shape of it: a plaintext copy in its place,
        // with a stale WAL sidecar beside it.
        let plain = root.join("plain.db");
        export_copy(db.conn(), &plain, "''").unwrap();
        drop(db);
        assert!(!is_plaintext(&path).unwrap(), "the store is SQLCipher");
        assert!(is_plaintext(&plain).unwrap());
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&plain, &path).unwrap();
        std::fs::write(format!("{}-wal", path.display()), b"").unwrap();
        // Held by another issei (a live pid that is not this one: the
        // parent), nothing moves and the line says who.
        let parent = nix::unistd::getppid().as_raw() as i64;
        let raw = Connection::open(&path).unwrap();
        raw.execute(
            "INSERT INTO lock (id, pid, host, since) VALUES (1, ?1, ?2, 'now')",
            rusqlite::params![parent, hostname()],
        )
        .unwrap();
        drop(raw);
        let err = format!("{:#}", Db::open(&root).unwrap_err());
        assert_eq!(
            err,
            format!(
                "the store is in use by the issei TUI (pid {parent}); it is left as it is until they are gone (quit the TUI, let the launch finish), then run issei again"
            )
        );
        assert!(is_plaintext(&path).unwrap(), "still plaintext");
        assert!(!upgrade::backup_path(&root).exists(), "no copy either");
        let c = upgrade::check(&root).unwrap();
        assert!(!c.ok && c.would_encrypt && c.dry_run == Some(true), "{c:?}");
        assert_eq!(c.holders.len(), 1);
        assert!(is_plaintext(&path).unwrap(), "the dry run changed nothing");
        let raw = Connection::open(&path).unwrap();
        raw.execute("DELETE FROM lock", []).unwrap();
        drop(raw);
        let c = upgrade::check(&root).unwrap();
        assert!(c.ok && c.would_encrypt && !c.would_migrate_schema, "{c:?}");
        assert_eq!(c.backup, Some(upgrade::backup_path(&root)));
        assert!(
            c.lines()[2].starts_with("would: encrypt the store ("),
            "{:?}",
            c.lines()
        );
        assert!(is_plaintext(&path).unwrap(), "the dry run changed nothing");
        // The next open migrates: same rows, same schema version, no
        // plaintext left in any name, and a copy from before it kept.
        let db = Db::open(&root).unwrap();
        assert_eq!(table_counts(db.conn()).unwrap(), want);
        assert_eq!(db.schema_version().unwrap(), version);
        let kept = upgrade::backup_path(&root);
        assert!(kept.exists());
        assert_eq!(
            std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!is_plaintext(&kept).unwrap(), "the copy is encrypted");
        let (k, _) = key::load_or_create(&root).unwrap();
        let copy = open_encrypted(&kept, &k).unwrap();
        assert_eq!(table_counts(&copy).unwrap(), want);
        drop(copy);
        // The plaintext itself stays as the rollback copy (0600, whole),
        // named by the check, gone when doctor's clear says so.
        let rb = upgrade::rollback_path(&root);
        assert!(rb.exists() && is_plaintext(&rb).unwrap());
        assert_eq!(
            std::fs::metadata(&rb).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let raw = Connection::open(&rb).unwrap();
        assert_eq!(table_counts(&raw).unwrap(), want);
        drop(raw);
        let c = upgrade::check(&root).unwrap();
        assert_eq!(c.rollback, Some(rb.clone()));
        assert!(c.ok, "{c:?}");
        assert!(
            c.lines().iter().any(|l| l.starts_with("rollback copy: ")),
            "{:?}",
            c.lines()
        );
        assert_eq!(upgrade::clear_rollback(&root).unwrap(), Some(rb.clone()));
        assert!(!rb.exists());
        assert_eq!(upgrade::clear_rollback(&root).unwrap(), None);
        assert!(upgrade::check(&root).unwrap().rollback.is_none());
        let v: String = db
            .conn()
            .query_row("SELECT value FROM settings WHERE key = 'probe'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(v, "kept");
        drop(db);
        assert!(!is_plaintext(&path).unwrap());
        let left: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| {
                n.contains("plain")
                    || n.contains("tmp")
                    || n == "issei.db-wal"
                    || n.contains("rollback")
            })
            .collect();
        assert!(left.is_empty(), "{left:?}");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Opened without the key, the file is not a database.
        let raw = Connection::open(&path).unwrap();
        assert!(
            raw.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                .get::<_, i64>(0))
                .is_err()
        );
        // The wrong key is refused, in words that say so.
        let other = key::Key::from_hex(&"ff".repeat(32)).unwrap();
        let err = open_encrypted(&path, &other).unwrap_err().to_string();
        assert!(err.contains("another key"), "{err}");
    }

    #[test]
    fn a_schema_migration_keeps_a_copy_from_before_it_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let db = Db::open(&root).unwrap();
        db.conn()
            .execute(
                "INSERT INTO settings (key, value) VALUES ('probe', 'kept')",
                [],
            )
            .unwrap();
        // Back to v8: the v9 column gone, the version lowered.
        db.conn()
            .execute_batch(&format!(
                "ALTER TABLE apps DROP COLUMN env_policy; ALTER TABLE apps DROP COLUMN venv;
                 ALTER TABLE apps DROP COLUMN venv_activate;
                 ALTER TABLE profiles DROP COLUMN is_default; {UNDO_V17} {UNDO_V16} {UNDO_V15} {UNDO_V12} PRAGMA user_version = 8;"
            ))
            .unwrap();
        let want = table_counts(db.conn()).unwrap();
        drop(db);
        let c = upgrade::check(&root).unwrap();
        assert!(c.ok && c.would_migrate_schema && !c.would_encrypt, "{c:?}");
        assert_eq!((c.schema, c.schema_wanted), (8, SCHEMA_VERSION));
        assert_eq!(c.backup, Some(upgrade::backup_path(&root)));
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        drop(db);
        let kept = upgrade::backup_path(&root);
        let (k, _) = key::load_or_create(&root).unwrap();
        let copy = open_encrypted(&kept, &k).unwrap();
        assert_eq!(table_counts(&copy).unwrap(), want);
        let v: i32 = copy
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 8, "the copy is the store as it was");
        drop(copy);
        // Opened again by the same version, nothing is kept twice and
        // the store is as it was left.
        let before = std::fs::metadata(&kept).unwrap().modified().unwrap();
        let db = Db::open(&root).unwrap();
        drop(db);
        assert_eq!(
            std::fs::metadata(&kept).unwrap().modified().unwrap(),
            before
        );
        let c = upgrade::check(&root).unwrap();
        assert!(
            c.ok && !c.would_migrate_schema && c.backup.is_none(),
            "{c:?}"
        );
    }

    #[test]
    fn a_crash_between_the_renames_is_picked_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let path = root.join("issei.db");
        let db = Db::open(&root).unwrap();
        let plain = root.join("plain.db");
        export_copy(db.conn(), &plain, "''").unwrap();
        drop(db);
        std::fs::remove_file(&path).unwrap();
        // The plaintext was moved aside and the swap never happened.
        std::fs::rename(&plain, plaintext_aside(&path)).unwrap();
        let db = Db::open(&root).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        drop(db);
        assert!(!plaintext_aside(&path).exists());
        assert!(!is_plaintext(&path).unwrap());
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
    fn the_store_is_in_klugutils_whether_or_not_that_folder_exists() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let env = klug_paths::MapEnv::new()
            .with_var("HOME", h)
            .with_passwd_home(h);
        let old = h.join(".config").join("issei");
        let new = h.join(".klugutils").join("data").join("issei");
        // Neither folder: the new one, nothing to say.
        assert_eq!(store_root_in(&env).unwrap(), new, "fresh");
        assert_eq!(unmigrated_line_in(&env), None);
        // Only the old one: still the new one, and the line names the old.
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(store_root_in(&env).unwrap(), new, "not migrated");
        assert_eq!(
            unmigrated_line_in(&env),
            Some(format!(
                "issei: your files are still in {}; moving them ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.",
                old.display()
            ))
        );
        let xdg = env.clone().with_var("XDG_CONFIG_HOME", h.join("xdg"));
        assert_eq!(store_root_in(&xdg).unwrap(), new, "XDG no longer moves it");
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(store_root_in(&env).unwrap(), new, "migrated");
        assert_eq!(unmigrated_line_in(&env), None, "both: nothing to say");
        assert_eq!(store_root_in(&xdg).unwrap(), new, "migrated wins over XDG");
        let k = h.join("klug");
        std::fs::create_dir_all(k.join("data").join("issei")).unwrap();
        let klug = env.clone().with_var("KLUG_HOME", &k);
        assert_eq!(
            store_root_in(&klug).unwrap(),
            k.join("data").join("issei"),
            "KLUG_HOME is the root"
        );
        let own = env.clone().with_var(key::HOME_VAR, h.join("own"));
        assert_eq!(
            store_root_in(&own).unwrap(),
            h.join("own"),
            "ISSEI_HOME wins"
        );
        std::fs::remove_dir_all(&new).unwrap();
        assert_eq!(unmigrated_line_in(&own), None, "ISSEI_HOME: nothing to say");
        assert!(
            store_root_in(&klug_paths::MapEnv::new()).is_err(),
            "no home"
        );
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
