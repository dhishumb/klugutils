//! The 4.0 store migration from the command line: `kludge migrate-lance
//! [--from <dir>] [--to <file>] [--verify-only] [--force]` runs
//! `kludge_storage::migrate::migrate` by hand, and `kludge db
//! restore-lance [<backup dir>] [--yes]` puts a `lance.bak-*` backup
//! back (`kludge_storage::migrate::restore_backup`). The first-start
//! migration itself runs inside `kludge_storage::open`, which every
//! store-opening path calls (`server::startup_services`,
//! `config_cmd::open_db`).
//!
//! Like `kludge_storage`'s `migrate.rs`, this is one of the few files
//! allowed to name the old store (the storage crate's guard test skips
//! every file called `migrate.rs`).

use std::io::IsTerminal;
use std::path::PathBuf;

use color_eyre::eyre::eyre;
use kludge_storage::StorePaths;
use kludge_storage::migrate::{self, MIGRATE_CMD, RESTORE_SUBCMD};

/// Whether `word` is the `kludge` subcommand that runs the migrator.
pub(crate) fn is_migrate_command(word: &str) -> bool {
    word == MIGRATE_CMD
}

/// Whether `word` is the `kludge db` subcommand that restores a backup.
pub(crate) fn is_restore_subcommand(word: &str) -> bool {
    word == RESTORE_SUBCMD
}

/// The `kludge --help` lines for the migrator.
pub(crate) fn help_line() -> String {
    format!(
        "kludge {MIGRATE_CMD} [opts]   Copy a 3.x store into kludge.db by hand (4.0 does it on the first start)."
    )
}

/// `restore-lance [backup]` for `kludge db --help`'s usage column.
pub(crate) fn restore_usage() -> String {
    format!("{RESTORE_SUBCMD} [backup]")
}

/// The paragraph `kludge db --help` ends with.
pub(crate) fn restore_help() -> String {
    format!(
        "Upgrading to 4.0 moved the 3.x store (~/.kludge/lance/) into kludge.db and\n\
         kept it as ~/.kludge/lance.bak-<time>/. `kludge db {RESTORE_SUBCMD}` lists the\n\
         backups; with one named, it moves kludge.db aside (kept as kludge.db.bak-<time>)\n\
         and puts the backup back, so the next start migrates from it again. Stop the\n\
         server first; the backup's name must be typed (or --yes)."
    )
}

fn print_migrate_help() {
    eprintln!(
        "kludge {MIGRATE_CMD} - copy the 3.x store into kludge.db\n\
         \n\
         4.0 does this on its first start; this runs it by hand (after a failed\n\
         start, or with --force over a kludge.db that already holds data).\n\
         \n\
         USAGE:\n  \
             kludge {MIGRATE_CMD} [--from <dir>] [--to <file>] [--verify-only] [--force]\n\
         \n\
         OPTIONS:\n  \
             --from <dir>      The old store   (default: ~/.kludge/lance)\n  \
             --to <file>       The database    (default: ~/.kludge/kludge.db, $KLUDGE_DB_PATH)\n  \
             --verify-only     Copy into memory and verify; write and move nothing.\n  \
             --force           Replace a kludge.db holding data (kept as kludge.db.bak-<time>).\n\
         \n\
         Every row is compared byte for byte after the copy and 20 vector searches per\n\
         table must agree; any difference aborts with the old store untouched. On\n\
         success the old directory becomes ~/.kludge/lance.bak-<time>/."
    );
}

/// `kludge migrate-lance <args>`.
pub(crate) fn run_migrate(args: &[String]) -> color_eyre::Result<()> {
    let mut from: Option<PathBuf> = None;
    let mut to: Option<PathBuf> = None;
    let mut opts = kludge_storage::MigrateOptions::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                print_migrate_help();
                return Ok(());
            }
            "--from" => {
                from = Some(
                    it.next()
                        .ok_or_else(|| eyre!("--from needs a directory"))?
                        .into(),
                )
            }
            "--to" => to = Some(it.next().ok_or_else(|| eyre!("--to needs a file"))?.into()),
            "--verify-only" => opts.verify_only = true,
            "--force" => opts.force = true,
            other => {
                return Err(eyre!(
                    "{MIGRATE_CMD}: unknown argument {other:?} (see --help)"
                ));
            }
        }
    }
    let paths = match to {
        Some(t) => StorePaths::at(t),
        None => StorePaths::default_paths(),
    };
    let from = from.unwrap_or_else(|| paths.legacy.clone());
    if !migrate::CAN_MIGRATE {
        return Err(eyre!(
            "this kludge was built without the `lance-migrate` feature: it cannot read {}",
            from.display()
        ));
    }
    if !opts.verify_only && crate::server::server_running() {
        return Err(eyre!(
            "a kludge server is running and holds the store open: `kludge server stop` first"
        ));
    }
    eprintln!(
        "{MIGRATE_CMD}: {} -> {}{}",
        from.display(),
        paths.db.display(),
        if opts.verify_only {
            " (verify only)"
        } else {
            ""
        }
    );
    let report = run(&from, &paths, &opts).map_err(|e| eyre!("{MIGRATE_CMD}: {e}"))?;
    println!("{}", report.summary());
    eprintln!("{}", report.detail());
    Ok(())
}

#[cfg(feature = "lance-migrate")]
fn run(
    from: &std::path::Path,
    paths: &StorePaths,
    opts: &kludge_storage::MigrateOptions,
) -> Result<migrate::MigrationReport, String> {
    migrate::migrate(from, &paths.db, opts)
}

#[cfg(not(feature = "lance-migrate"))]
fn run(
    _from: &std::path::Path,
    _paths: &StorePaths,
    _opts: &kludge_storage::MigrateOptions,
) -> Result<migrate::MigrationReport, String> {
    Err("built without the `lance-migrate` feature".into())
}

/// `kludge db restore-lance [<backup>] [--yes]`.
pub(crate) fn run_restore(args: &[String]) -> color_eyre::Result<()> {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let paths = StorePaths::default_paths();
    let Some(name) = pos.first() else {
        let list = migrate::backups(&paths);
        if list.is_empty() {
            println!("no backups beside {}", paths.db.display());
        } else {
            println!("backups (restore one with `kludge db {RESTORE_SUBCMD} <dir>`):");
            for b in list {
                println!("  {}", b.display());
            }
        }
        return Ok(());
    };
    let backup = {
        let p = PathBuf::from(name.as_str());
        if p.is_absolute() || p.exists() {
            p
        } else {
            paths
                .db
                .parent()
                .unwrap_or(std::path::Path::new("."))
                .join(p)
        }
    };
    if crate::server::server_running() {
        return Err(eyre!(
            "a kludge server is running and holds the store open: `kludge server stop` first"
        ));
    }
    let typed = backup
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    eprintln!(
        "db: will move {} aside (kept) and put {} back as {}",
        paths.db.display(),
        backup.display(),
        paths.legacy.display()
    );
    let need = crate::db_cmd::Confirm::TypeName(typed);
    let tty = std::io::stdin().is_terminal();
    if !crate::db_cmd::confirmed(&need, yes, tty, crate::db_cmd::ask)
        .map_err(|e| eyre!("db: {e}"))?
    {
        eprintln!("db: nothing done");
        return Ok(());
    }
    for line in migrate::restore_backup(&backup, &paths).map_err(|e| eyre!("db: {e}"))? {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_route_here() {
        assert!(is_migrate_command("migrate-lance"));
        assert!(!is_migrate_command("migrate-sled"));
        assert!(is_restore_subcommand("restore-lance"));
        assert!(help_line().contains("migrate-lance"));
        assert!(restore_help().contains("restore-lance"));
    }

    #[test]
    fn unknown_flags_are_refused() {
        let e = run_migrate(&["--nope".to_string()]).unwrap_err();
        assert!(e.to_string().contains("unknown argument"), "{e}");
    }

    /// A migration that fails verification leaves the server running on
    /// the old store, with the line in the chat transcript.
    #[cfg(feature = "lance-migrate")]
    #[test]
    fn a_failed_migration_starts_on_the_old_store_with_a_system_line() {
        use kludge_storage::migrate::LanceStore;
        use kludge_storage::{KvStore, MigrateOptions};
        let dir = crate::search::test_dir("migrate-fail");
        let paths = StorePaths::at(dir.join("kludge.db"));
        {
            let old = LanceStore::open_owned(paths.legacy.clone()).unwrap();
            old.put("scratch/t", b"k", b"v").unwrap();
        }
        fn corrupt(s: &kludge_storage::SqliteStore) {
            s.put("scratch/t", b"k", b"changed").unwrap();
        }
        let opts = MigrateOptions {
            tamper: Some(corrupt),
            ..MigrateOptions::default()
        };
        let opened = kludge_storage::open_with(&paths, &opts).unwrap();
        assert!(opened.sqlite.is_none());
        let services = crate::server::startup_services_on(opened).unwrap();
        assert_eq!(
            services.kv.get("scratch/t", b"k").unwrap().as_deref(),
            Some(&b"v"[..]),
            "serving the old store"
        );
        let chat = services.chat.lock().unwrap_or_else(|e| e.into_inner());
        assert!(chat.transcript_contains("migration failed: verify `scratch/t`"));
        assert!(chat.transcript_contains("still on Lance, run kludge migrate-lance"));
        drop(chat);
        assert!(paths.legacy.is_dir());
        assert!(!paths.db.exists());
    }
}
