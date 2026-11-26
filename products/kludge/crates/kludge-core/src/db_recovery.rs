//! `kludge db seal [--check] [--json]` and `kludge db recover [--json]`
//! (7.1): the recovery blob (`kludge_storage::recovery`) - the store's key
//! sealed with age to the user's recovery recipient, opened again with the
//! secret half on a new Mac or after the Keychain item is lost.
//!
//! - `seal` writes the blob now (every opener also reseals a missing or
//!   stale one by itself) and prints the one `recovery:` line; `--check`
//!   only reads the files (no key, no write) and always exits 0.
//! - `recover` refuses while a server answers, reads the age secret
//!   (`AGE-SECRET-KEY-1...`) from `/dev/tty` with echo off when stdin is a
//!   terminal, else one stdin line - never argv or env, never printed -
//!   proves the sealed key opens the store and puts it in this Mac's
//!   Keychain (the account rule), replacing an item only when its key does
//!   not open the store.
//!
//! - `unlock` (7.1) opens the store in the foreground with Keychain
//!   prompts allowed: a self-signed rebuild has a new cdhash, so the
//!   item's partition list asks once ("Always Allow" takes the login
//!   password); headless callers and the server never prompt
//!   (`KEY_NEEDS_PROMPT` names this verb).
//!
//! The `cli_out` contract: 0 ok, 1 failure, 2 usage (a malformed secret).

use std::path::PathBuf;
use std::sync::Arc;

use kludge_storage::DbKey;
use kludge_storage::key::KeyProvider;
use kludge_storage::recovery::{self, RecoverySecret};

use crate::cli_out::{Args, Out, Usage};
use crate::db_transfer::PassInput;

/// `seal`'s usage (the first line is what completions read).
pub(crate) const SEAL_USAGE: &str = "kludge db seal [--check] [--json]\n\
     Seal the store's key to the recovery recipient (~/.config/dhishumb/\n\
     recovery.pub, or $DHISHUMB_RECOVERY_PUB) as db-key.age beside the store.\n\
     --check only reports: sealed, sealed to an old recipient, or not sealed.";

/// `recover`'s usage.
pub(crate) const RECOVER_USAGE: &str = "kludge db recover [--json]\n\
     Open db-key.age with the age secret key (asked on a terminal, one line\n\
     on piped stdin) and put the store's key in this Mac's Keychain. Needs\n\
     the server stopped.";

/// `unlock`'s usage.
pub(crate) const UNLOCK_USAGE: &str = "kludge db unlock [--dry-run|--no-migrate|--keep-rollback|--drop-rollback] [--json]\n\
     Read the store's key in this terminal, where macOS may ask (enter your\n\
     login password, choose Always Allow): a new build reads the Keychain\n\
     item only after that, and the server never waits on a prompt. A\n\
     plaintext store is encrypted, as by any opener. --dry-run: no Keychain;\n\
     migrate a copy and say what the real migration will do. --no-migrate:\n\
     the key only (minted for a plaintext store or none yet), never a\n\
     migration. On Linux the key is in the Secret Service.\n\
     --keep-rollback: migrate, keeping the plaintext as kludge.db.rollback-6x.\n\
     --drop-rollback: remove that copy and the lance.bak-* dirs.";

/// `backup`'s usage.
pub(crate) const BACKUP_USAGE: &str = "kludge db backup --tag <t> [--keep 2] [--json]\n\
     Copy the store to kludge.db.pre-<t> (0600, encrypted under the store's\n\
     key; a plaintext store's key is minted first), checked; the newest\n\
     --keep backups stay. Reads only: a running server is fine.";

/// How `db unlock` runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnlockMode {
    /// The opener path: the key, a plaintext store migrated.
    Open,
    DryRun,
    NoMigrate,
    KeepRollback,
    DropRollback,
}

/// A parsed verb.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cmd {
    Seal {
        check: bool,
        json: bool,
    },
    Recover {
        json: bool,
    },
    Unlock {
        mode: UnlockMode,
        json: bool,
    },
    Backup {
        tag: String,
        keep: usize,
        json: bool,
    },
}

/// Parse `seal` / `recover` / `unlock` / `backup`'s arguments (pure).
pub(crate) fn parse(verb: &str, args: &[String]) -> Result<Cmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    let check = verb == "seal" && a.flag(&["--check"]);
    let cmd = match verb {
        "seal" => Cmd::Seal { check, json },
        "unlock" => {
            let modes = [
                ("--dry-run", UnlockMode::DryRun),
                ("--no-migrate", UnlockMode::NoMigrate),
                ("--keep-rollback", UnlockMode::KeepRollback),
                ("--drop-rollback", UnlockMode::DropRollback),
            ];
            let given: Vec<UnlockMode> = modes
                .iter()
                .filter(|(f, _)| a.flag(&[*f]))
                .map(|(_, m)| *m)
                .collect();
            if given.len() > 1 {
                return Err(Usage(
                    "--dry-run, --no-migrate, --keep-rollback and --drop-rollback exclude each other"
                        .into(),
                ));
            }
            Cmd::Unlock {
                mode: given.first().copied().unwrap_or(UnlockMode::Open),
                json,
            }
        }
        "backup" => {
            let tag = a
                .value(&["--tag"])?
                .ok_or_else(|| Usage("--tag is required".into()))?;
            if !kludge_storage::upgrade::tag_ok(&tag) {
                return Err(Usage(format!(
                    "`{tag}` is not a tag (letters, digits, . _ -)"
                )));
            }
            let keep = a.number(&["--keep"], 2)?;
            if keep == 0 {
                return Err(Usage("--keep must be at least 1".into()));
            }
            Cmd::Backup { tag, keep, json }
        }
        _ => Cmd::Recover { json },
    };
    a.positionals(0, 0)?;
    Ok(cmd)
}

/// What a verb runs against.
pub(crate) struct Env {
    /// The store (`default_db_path`).
    pub db: PathBuf,
    pub provider: Arc<dyn KeyProvider>,
    /// A server answers the socket.
    pub server_running: bool,
    /// The recipient file (`recovery::recipient_path`; tests hand theirs).
    pub recipient: Option<PathBuf>,
    /// The store's key, for `seal` (the binary: `resolve_key_unsealed`).
    pub key: Box<dyn Fn() -> Result<DbKey, String>>,
    /// An older server's version, if one holds a plaintext store
    /// (`unlock` migrates it like any opener).
    pub older_server: fn() -> Option<String>,
}

/// Run a parsed verb.
pub(crate) fn exec(env: &Env, cmd: Cmd, input: &mut dyn PassInput) -> Out {
    match cmd {
        Cmd::Seal { check, json } => seal(env, check, json),
        Cmd::Recover { json } => recover(env, json, input),
        Cmd::Unlock { mode, json } => match mode {
            UnlockMode::DryRun => dry_run(env, json),
            UnlockMode::DropRollback => drop_rollback(env, json),
            m => unlock(env, m, json),
        },
        Cmd::Backup { tag, keep, json } => backup(env, &tag, keep, json),
    }
}

/// `db unlock --dry-run`: a copy migrated (no Keychain), the plan.
fn dry_run(env: &Env, json: bool) -> Out {
    use kludge_storage::upgrade::DryRun;
    match kludge_storage::upgrade::dry_run(&env.db) {
        Ok(plan) => {
            let value = match &plan {
                DryRun::NothingToMigrate => serde_json::json!({"plan": "nothing"}),
                DryRun::Plan {
                    tables,
                    rows,
                    lance_dirs,
                    bytes,
                    ..
                } => serde_json::json!({
                    "plan": "encrypt", "tables": tables, "rows": rows,
                    "lance_dirs": lance_dirs, "bytes": bytes,
                }),
            };
            Out::data(json, value, format!("{}\n", plan.line()))
        }
        Err(e) => Out::failure(e),
    }
}

/// `db unlock --drop-rollback`.
fn drop_rollback(env: &Env, json: bool) -> Out {
    match kludge_storage::upgrade::drop_rollback(&env.db) {
        Ok(had) => {
            let text = if had {
                format!("{}\n", kludge_storage::upgrade::ROLLBACK_REMOVED)
            } else {
                "nothing to remove: no rollback copy\n".to_string()
            };
            Out::data(json, serde_json::json!({"removed": had}), text)
        }
        Err(e) => Out::failure(e),
    }
}

/// `db backup --tag <t> [--keep n]`.
fn backup(env: &Env, tag: &str, keep: usize, json: bool) -> Out {
    match kludge_storage::upgrade::backup(&env.db, &*env.provider, tag, keep) {
        Ok(b) => {
            let removed: Vec<String> = b.removed.iter().map(|p| p.display().to_string()).collect();
            Out::data(
                json,
                serde_json::json!({
                    "path": b.path.display().to_string(), "tables": b.tables,
                    "rows": b.rows, "removed": removed,
                }),
                format!("{}\n", b.line()),
            )
        }
        Err(e) => Out::failure(e),
    }
}

/// The line `--no-migrate` prints for a plaintext store.
pub(crate) const KEY_READY: &str =
    "unlocked: the key is ready; the store is encrypted when the new server starts";

/// The line `--no-migrate` prints with no store yet (8.10.0), before the
/// account.
pub(crate) const KEY_READY_NEW: &str = "unlocked: the key is ready for the new store";

/// `db unlock` (the opener path), `--no-migrate` (the key only) and
/// `--keep-rollback` (the migration keeping the plaintext aside): the key
/// proved to open the store. `changed`: this run converted a plaintext
/// store (or, `--no-migrate`, minted its key).
fn unlock(env: &Env, mode: UnlockMode, json: bool) -> Out {
    use kludge_storage::encrypt_migration::{
        FileState, existing, file_state, key_opens, migrate_keeping_rollback, prepare,
    };
    let account = kludge_storage::key::account_for(&env.db);
    let state = match file_state(&env.db) {
        // 8.10.0: the key only, for the store the first start creates -
        // written and read back now (Linux's installer: a Secret Service
        // that cannot keep it fails the install, not the first start).
        Ok(FileState::Missing) if mode == UnlockMode::NoMigrate => {
            // One read (and, minting, one write and its read-back): never
            // a read just to learn whether the item was there.
            return match kludge_storage::key::mint_reporting(&*env.provider, &account) {
                Ok((_, minted)) => Out::data(
                    json,
                    serde_json::json!({"account": account, "changed": minted}),
                    format!("{KEY_READY_NEW} (account {account})\n"),
                ),
                Err(e) => Out::failure(kludge_storage::key::refusal_line(&e, &account)),
            };
        }
        Ok(FileState::Missing) => {
            return Out::data(
                json,
                serde_json::json!({"account": account, "changed": false}),
                format!(
                    "unlocked: nothing to do, there is no store at {}\n",
                    env.db.display()
                ),
            );
        }
        Ok(s) => s,
        Err(e) => return Out::failure(format!("kludge: db unlock: {e}")),
    };
    if mode == UnlockMode::NoMigrate {
        let p = &*env.provider;
        let out = match state {
            // The key minted (written, read back) for the migration the
            // new server runs; an older server may still hold the store.
            FileState::Plaintext => kludge_storage::key::mint_reporting(p, &account)
                .map(|(_, minted)| (KEY_READY.to_string(), minted))
                .map_err(|e| kludge_storage::key::refusal_line(&e, &account)),
            _ => existing(&env.db, p, &account)
                .map(|_| {
                    (
                        format!("unlocked: this build reads the store key (account {account})"),
                        false,
                    )
                })
                .map_err(|e| e.text().to_string()),
        };
        return match out {
            Ok((line, changed)) => Out::data(
                json,
                serde_json::json!({"account": account, "changed": changed}),
                format!("{line}\n"),
            ),
            Err(line) => Out::failure(line),
        };
    }
    let opened = if mode == UnlockMode::KeepRollback && state == FileState::Plaintext {
        match migrate_keeping_rollback(&env.db, &*env.provider, &env.older_server) {
            Ok(Some((k, r))) => Ok((k, Some(r))),
            Ok(None) => prepare(&env.db, &*env.provider, &env.older_server),
            Err(e) => Err(e),
        }
    } else {
        prepare(&env.db, &*env.provider, &env.older_server)
    };
    let (key, report) = match opened {
        Ok(r) => r,
        Err(e) => return Out::failure(e.text().to_string()),
    };
    if let Some(r) = &report {
        eprintln!("kludge: {}", r.line());
    }
    match key_opens(&env.db, &key) {
        Ok(true) => {}
        Ok(false) => return Out::failure(kludge_storage::key::key_wrong_line(&account)),
        Err(e) => return Out::failure(e.text().to_string()),
    }
    recovery::auto_seal(&env.db, &key);
    Out::data(
        json,
        serde_json::json!({"account": account, "changed": report.is_some()}),
        format!("unlocked: this build reads the store key (account {account})\n"),
    )
}

fn state_out(state: &recovery::SealState, json: bool) -> Out {
    Out::data(json, state.json(), format!("{}\n", state.line()))
}

fn seal(env: &Env, check: bool, json: bool) -> Out {
    let state = match recovery::state(&env.db, env.recipient.as_deref()) {
        Ok(s) => s,
        Err(e) => return Out::failure(format!("kludge: db seal: {e}")),
    };
    if check {
        return state_out(&state, json);
    }
    let Some(recipient) = state.recipient.clone() else {
        return Out::failure(recovery::SEAL_NO_RECOVERY_KEY);
    };
    let key = match (env.key)() {
        Ok(k) => k,
        Err(e) => return Out::failure(e),
    };
    if let Err(e) = recovery::seal(&env.db, &key, &recipient) {
        return Out::failure(format!("kludge: db seal: {e}"));
    }
    match recovery::state(&env.db, env.recipient.as_deref()) {
        Ok(s) => state_out(&s, json),
        Err(e) => Out::failure(format!("kludge: db seal: {e}")),
    }
}

fn recover(env: &Env, json: bool, input: &mut dyn PassInput) -> Out {
    if env.server_running {
        return Out::failure(recovery::RECOVER_NEEDS_SERVER_STOPPED);
    }
    let blob = recovery::blob_path(&env.db);
    if !blob.is_file() {
        return Out::failure(recovery::no_sealed_key_line(&blob));
    }
    let read = if input.is_tty() {
        input.prompt("age secret key (AGE-SECRET-KEY-1...): ")
    } else {
        input.line()
    };
    let secret = match read {
        Ok(text) => RecoverySecret::new(text),
        Err(e) => return Out::failure(format!("kludge: db recover: read the secret: {e}")),
    };
    match recovery::recover(&env.db, &secret, &*env.provider) {
        Ok(r) => {
            // "this Mac's Keychain"; on Linux "this machine's Secret Service".
            let here = kludge_storage::key::KEY_STORE_HERE;
            let text = if r.changed {
                format!(
                    "recovered: the store key is in {here} (account {})\n",
                    r.account
                )
            } else {
                format!("recovered: nothing to do, {here} key already opens the store\n")
            };
            Out::data(
                json,
                serde_json::json!({"account": r.account, "changed": r.changed}),
                text,
            )
        }
        Err(e) if e.usage => Out {
            notes: vec![e.line],
            usage: true,
            ..Out::default()
        },
        Err(e) => Out::failure(e.line),
    }
}

/// `kludge db list`'s `recovery:` line for the store at `db` (files only).
pub(crate) fn list_line(db: &std::path::Path) -> String {
    match recovery::state(db, recovery::recipient_path().as_deref()) {
        Ok(s) => s.line(),
        Err(e) => format!("recovery: unknown ({e})"),
    }
}

/// `kludge db seal | recover <args>`: the exit code.
pub(crate) fn run(verb: &str, args: &[String]) -> i32 {
    let usage = match verb {
        "seal" => SEAL_USAGE,
        "unlock" => UNLOCK_USAGE,
        "backup" => BACKUP_USAGE,
        _ => RECOVER_USAGE,
    };
    let cmd = match parse(verb, args) {
        Ok(c) => c,
        Err(u) => return Out::usage_error(usage, u).emit(),
    };
    if matches!(
        cmd,
        Cmd::Unlock {
            mode: UnlockMode::Open | UnlockMode::NoMigrate | UnlockMode::KeepRollback,
            ..
        }
    ) {
        // The one opener that always may prompt: it is how a new build
        // gets the user's "Always Allow".
        kludge_storage::key::set_interaction(true);
        // Linux: and the one that may ask a locked keyring, so that the
        // Secret Service raises its unlock dialog - only for a person at
        // a terminal, never for a headless caller.
        use std::io::IsTerminal;
        kludge_storage::key::set_unlock_prompt(
            std::io::stdin().is_terminal() || std::io::stderr().is_terminal(),
        );
    }
    let db = kludge_storage::default_db_path();
    let key_db = db.clone();
    let env = Env {
        db,
        provider: kludge_storage::key::provider(),
        server_running: crate::server::server_running(),
        recipient: recovery::recipient_path(),
        key: Box::new(move || kludge_storage::resolve_key_unsealed(&key_db)),
        older_server: crate::server::older_server_version,
    };
    exec(&env, cmd, &mut crate::db_transfer::TermInput).emit()
}

#[cfg(test)]
#[path = "db_recovery_tests.rs"]
mod tests;
