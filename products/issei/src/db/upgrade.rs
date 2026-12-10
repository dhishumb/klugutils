//! An upgrade never leaves the running issei worse off (the dhishumb
//! rule, after Ply 3.0.1 locked a live session): before the store is
//! changed in form (plaintext → SQLCipher) or in schema, a copy of it
//! as it was is kept beside it, encrypted under the same key
//! (`issei.db.pre-<version>`, 0600, the last two kept); nothing is
//! migrated while another issei has the store open (the TUI holding
//! the lock, a launch whose issei is alive: their journal would be
//! lost under them); and `issei store check` is the dry run the
//! installer prints before anything changes: the key read (or made) by
//! this very build, the migration done on a scratch copy and thrown
//! away, the holders, and what the real open would do.

use std::path::{Path, PathBuf};

use anyhow::Context;
use rusqlite::Connection;
use serde::Serialize;

use super::{Db, SCHEMA_VERSION, export_copy, is_plaintext, key, open_encrypted, table_counts};

/// The name every pre-migration copy starts with.
pub const BACKUP_PREFIX: &str = "issei.db.pre-";
/// The plaintext store as it was before the 2.0 migration, kept until
/// `issei doctor` has seen the new issei open the encrypted one (the
/// installer puts it back in place if that fails). The one name the
/// dhishumb tools use for it.
pub const ROLLBACK: &str = "issei.db.rollback-1x";
/// How many pre-migration copies stay.
pub const KEEP: usize = 2;

/// Another issei that has the store open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Holder {
    pub pid: u32,
    /// `the issei TUI` or `a launch of <project>`.
    pub what: String,
}

/// `the issei TUI (pid 12) and a launch of payments (pid 34)`.
pub fn holders_text(holders: &[Holder]) -> String {
    holders
        .iter()
        .map(|h| format!("{} (pid {})", h.what, h.pid))
        .collect::<Vec<_>>()
        .join(" and ")
}

impl Db {
    /// Who else has this store open right now: the TUI that holds the
    /// lock, every open run whose issei is still the process that
    /// started it. This process is never listed.
    pub fn holders(&self) -> anyhow::Result<Vec<Holder>> {
        let me = std::process::id();
        let mut out: Vec<Holder> = Vec::new();
        let held: Option<(i64, String)> = self
            .conn
            .query_row("SELECT pid, host FROM lock WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .ok();
        if let Some((pid, host)) = held
            && host == super::hostname()
            && pid != me as i64
            && super::pid_alive(pid)
        {
            out.push(Holder {
                pid: pid as u32,
                what: "the issei TUI".into(),
            });
        }
        // Run owners exist since schema v6.
        if self.schema_version()? >= 6 {
            for run in self.runs_open()? {
                if let Some(pid) = run.owner_pid
                    && pid != me
                    && run.owner_alive()
                    && !out.iter().any(|h| h.pid == pid)
                {
                    out.push(Holder {
                        pid,
                        what: format!(
                            "a launch of {}",
                            run.project_slug.as_deref().unwrap_or("a project")
                        ),
                    });
                }
            }
        }
        Ok(out)
    }
}

/// The one line that refuses a migration while the store is held.
pub fn in_use(holders: &[Holder]) -> anyhow::Error {
    anyhow::anyhow!(
        "the store is in use by {}; it is left as it is until they are gone (quit the TUI, let the launch finish), then run issei again",
        holders_text(holders)
    )
}

/// `<root>/issei.db.rollback-1x`.
pub fn rollback_path(root: &Path) -> PathBuf {
    root.join(ROLLBACK)
}

/// Delete the rollback copy (with its sidecars): what `issei doctor`
/// does once this issei has opened the encrypted store. Says which.
pub fn clear_rollback(root: &Path) -> std::io::Result<Option<PathBuf>> {
    let p = rollback_path(root);
    if !p.exists() {
        return Ok(None);
    }
    std::fs::remove_file(&p)?;
    for side in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{side}", p.display()));
    }
    tracing::info!(path = %p.display(), "store: the plaintext copy from before the migration is deleted");
    Ok(Some(p))
}

/// Where this issei keeps the store as it was before it first changed
/// it: `<root>/issei.db.pre-<this version>`.
pub fn backup_path(root: &Path) -> PathBuf {
    root.join(format!("{BACKUP_PREFIX}{}", env!("CARGO_PKG_VERSION")))
}

/// The pre-migration copies under `root`, newest first.
pub fn backups(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(BACKUP_PREFIX))
        })
        .filter_map(|e| {
            let m = e.metadata().ok()?.modified().ok()?;
            Some((m, e.path()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Keep the newest [`KEEP`] copies, delete the rest.
pub fn keep_last(root: &Path) {
    for p in backups(root).into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(p);
    }
}

/// Keep the store `from` as it is now at [`backup_path`], under `k`,
/// unless this version already kept one (the first attempt's copy is
/// the one from before anything changed). Says what it did.
pub fn keep_copy(root: &Path, from: &Connection, k: &key::Key) -> anyhow::Result<Option<PathBuf>> {
    let to = backup_path(root);
    if to.exists() {
        return Ok(None);
    }
    export_copy(from, &to, &k.pragma_literal())
        .with_context(|| format!("keep a copy of the store at {}", to.display()))?;
    keep_last(root);
    tracing::info!(path = %to.display(), "store: copy kept before the migration");
    Ok(Some(to))
}

/// What `issei store check` found: the store as it is, whether this
/// build reads its key, who holds it, and what the next open would do.
#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub path: PathBuf,
    pub exists: bool,
    pub encrypted: bool,
    /// The store's schema (`user_version`) and this issei's.
    pub schema: i32,
    pub schema_wanted: i32,
    pub tables: usize,
    pub rows: i64,
    pub key_account: String,
    /// This build read the key (or made it: a new store's).
    pub key_readable: bool,
    /// The line of the refusal when it did not.
    pub key_error: Option<String>,
    pub holders: Vec<Holder>,
    /// The migration done on a scratch copy and thrown away: `Some(true)`
    /// when it went through, `Some(false)` with `reason` when not, `None`
    /// when there is nothing to migrate.
    pub dry_run: Option<bool>,
    pub would_encrypt: bool,
    pub would_migrate_schema: bool,
    /// Where the copy from before the change would go, when one would.
    pub backup: Option<PathBuf>,
    /// A plaintext copy from before the 2.0 migration that is still
    /// here ([`ROLLBACK`]): an install that did not get to its
    /// `doctor`. Named, never deleted here.
    pub rollback: Option<PathBuf>,
    /// Nothing stands in the way of the next open.
    pub ok: bool,
    pub reason: Option<String>,
}

impl Check {
    /// The lines a terminal gets.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let how = if !self.exists {
            "not created yet (the first open makes it)".to_string()
        } else if self.encrypted {
            format!(
                "encrypted (SQLCipher), schema v{} (this issei: v{}), {} table(s), {} row(s)",
                self.schema, self.schema_wanted, self.tables, self.rows
            )
        } else {
            format!(
                "PLAINTEXT, schema v{} (this issei: v{}), {} table(s), {} row(s)",
                self.schema, self.schema_wanted, self.tables, self.rows
            )
        };
        out.push(format!("store: {}, {how}", self.path.display()));
        out.push(match &self.key_error {
            None if self.key_readable => format!(
                "key: readable by this build ({} / {})",
                key::SERVICE,
                self.key_account
            ),
            None => format!(
                "key: none in the {} ({} / {})",
                key::KEYSTORE,
                key::SERVICE,
                self.key_account
            ),
            Some(e) => format!("key: NOT readable by this build: {e}"),
        });
        let mut would = Vec::new();
        if self.would_encrypt {
            would.push(format!(
                "encrypt the store ({} table(s), {} row(s); dry run on a copy: {})",
                self.tables,
                self.rows,
                match self.dry_run {
                    Some(true) => "ok",
                    Some(false) => "FAILED",
                    None => "not run",
                }
            ));
        }
        if self.would_migrate_schema {
            would.push(format!(
                "migrate the schema v{} → v{}",
                self.schema, self.schema_wanted
            ));
        }
        if let Some(b) = &self.backup {
            would.push(format!(
                "keep a copy first at {} (the last {KEEP} such copies stay)",
                b.display()
            ));
        }
        out.push(if would.is_empty() {
            "would: change nothing".to_string()
        } else {
            format!("would: {}", would.join("; "))
        });
        if let Some(r) = &self.rollback {
            out.push(format!(
                "rollback copy: {} (the plaintext from before the migration; issei doctor deletes it once this issei opens the store)",
                r.display()
            ));
        }
        out.push(if self.holders.is_empty() {
            "in use by: nobody".to_string()
        } else {
            format!("in use by: {}", holders_text(&self.holders))
        });
        out.push(match &self.reason {
            None => "ok: nothing stands in the way of the next open".to_string(),
            Some(r) => format!("not ok: {r}"),
        });
        out
    }
}

/// The dry run. Reads the key with this build (the installer runs it in
/// the foreground, so a rebuilt binary's one Keychain prompt comes
/// here), makes a new store's key when there is none, and changes
/// nothing else: the plaintext migration is done on a scratch copy and
/// deleted again.
pub fn check(root: &Path) -> anyhow::Result<Check> {
    // The directory first, as the open makes it: the Keychain account
    // is derived from the canonical path, which needs it to exist.
    super::private_dir(root)?;
    let path = root.join("issei.db");
    let exists = path.exists()
        && std::fs::metadata(&path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
    let encrypted = exists && !is_plaintext(&path)?;
    let mut c = Check {
        path: path.clone(),
        exists,
        encrypted,
        schema: 0,
        schema_wanted: SCHEMA_VERSION,
        tables: 0,
        rows: 0,
        key_account: key::account_for(root),
        key_readable: false,
        key_error: None,
        holders: Vec::new(),
        dry_run: None,
        would_encrypt: false,
        would_migrate_schema: false,
        backup: None,
        rollback: rollback_path(root).exists().then(|| rollback_path(root)),
        ok: false,
        reason: None,
    };
    // The key: read when the store is encrypted, read or made otherwise.
    let k = if encrypted {
        match key::load(root) {
            Ok(Some(k)) => Some(k),
            Ok(None) => {
                c.reason = Some(format!(
                    "the store is encrypted but {} has no key for it (issei store recover, or issei store import <export>)",
                    key::HERE
                ));
                None
            }
            Err(e) => {
                c.key_error = Some(format!("{e:#}"));
                None
            }
        }
    } else {
        match key::load_or_create(root) {
            Ok((k, _)) => Some(k),
            Err(e) => {
                c.key_error = Some(format!("{e:#}"));
                None
            }
        }
    };
    c.key_readable = k.is_some();
    if c.reason.is_none() && c.key_error.is_some() {
        c.reason = c.key_error.clone();
    }
    if !exists {
        c.ok = c.key_readable;
        return Ok(c);
    }
    // The store as it is, through whatever opens it.
    let conn = if encrypted {
        match &k {
            Some(k) => match open_encrypted(&path, k) {
                Ok(conn) => Some(conn),
                Err(_) => {
                    c.reason.get_or_insert_with(|| {
                        format!(
                            "{} key does not open the store (issei store recover, or issei store import <export>)",
                            key::HERE
                        )
                    });
                    None
                }
            },
            None => None,
        }
    } else {
        let conn = Connection::open(&path).with_context(|| format!("open {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Some(conn)
    };
    let Some(conn) = conn else {
        return Ok(c);
    };
    let db = Db {
        conn,
        root: root.to_path_buf(),
        key: None,
    };
    c.schema = db.schema_version()?;
    let counts = table_counts(&db.conn)?;
    c.tables = counts.len();
    c.rows = counts.iter().map(|(_, n)| n).sum();
    c.holders = db.holders()?;
    c.would_encrypt = !encrypted;
    c.would_migrate_schema = c.schema < SCHEMA_VERSION;
    if (c.would_encrypt || c.would_migrate_schema) && c.schema > 0 {
        let b = backup_path(root);
        c.backup = (!b.exists()).then_some(b);
    }
    if c.schema > SCHEMA_VERSION {
        c.reason.get_or_insert_with(|| {
            format!(
                "store schema v{} is newer than this issei (v{SCHEMA_VERSION}); upgrade issei",
                c.schema
            )
        });
    }
    if c.would_encrypt
        && let Some(k) = &k
    {
        let tmp = path.with_extension("db.check.tmp");
        super::remove_with_sidecars(&tmp);
        let dry = export_copy(&db.conn, &tmp, &k.pragma_literal());
        super::remove_with_sidecars(&tmp);
        match dry {
            Ok(()) => c.dry_run = Some(true),
            Err(e) => {
                c.dry_run = Some(false);
                c.reason
                    .get_or_insert_with(|| format!("the migration failed on a copy: {e:#}"));
            }
        }
    }
    if !c.holders.is_empty() {
        c.reason
            .get_or_insert_with(|| format!("{:#}", in_use(&c.holders)));
    }
    c.ok = c.reason.is_none();
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_two_copies_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let at = |name: &str, secs_ago: u64| {
            let p = root.join(format!("{BACKUP_PREFIX}{name}"));
            std::fs::write(&p, name).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(secs_ago);
            std::fs::File::open(&p).unwrap().set_modified(t).unwrap();
            p
        };
        let oldest = at("1.9.0", 300);
        let mid = at("2.0.0", 200);
        let newest = at("2.0.3", 100);
        std::fs::write(root.join("issei.db"), "x").unwrap();
        assert_eq!(
            backups(root),
            vec![newest.clone(), mid.clone(), oldest.clone()]
        );
        keep_last(root);
        assert!(newest.exists() && mid.exists());
        assert!(!oldest.exists());
        assert!(root.join("issei.db").exists(), "never the store");
        assert_eq!(
            backup_path(root),
            root.join(format!("{BACKUP_PREFIX}{}", env!("CARGO_PKG_VERSION")))
        );
        assert_eq!(
            holders_text(&[
                Holder {
                    pid: 12,
                    what: "the issei TUI".into()
                },
                Holder {
                    pid: 34,
                    what: "a launch of payments".into()
                }
            ]),
            "the issei TUI (pid 12) and a launch of payments (pid 34)"
        );
    }

    #[test]
    fn check_on_a_fresh_dir_and_on_a_store_this_build_made() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("issei");
        let c = check(&root).unwrap();
        assert!(!c.exists && c.ok && c.key_readable, "{c:?}");
        assert!(!c.would_encrypt && c.backup.is_none());
        assert_eq!(
            c.lines()[0],
            format!(
                "store: {}, not created yet (the first open makes it)",
                root.join("issei.db").display()
            )
        );
        let db = Db::open(&root).unwrap();
        drop(db);
        let c = check(&root).unwrap();
        assert!(c.exists && c.encrypted && c.ok, "{c:?}");
        assert_eq!(
            (c.schema, c.schema_wanted),
            (SCHEMA_VERSION, SCHEMA_VERSION)
        );
        assert!(!c.would_encrypt && !c.would_migrate_schema && c.backup.is_none());
        assert!(c.holders.is_empty() && c.dry_run.is_none());
        assert!(c.tables > 0);
        assert_eq!(c.lines()[2], "would: change nothing");
        assert_eq!(
            c.lines()[4],
            "ok: nothing stands in the way of the next open"
        );
        // No scratch file left.
        assert!(!root.join("issei.db.check.tmp").exists());
    }
}
