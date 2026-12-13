//! The client side of `pluck doctor`, `pluck store …` and `pluck
//! recovery …` (3.17.0). Unlike the other client commands these work on
//! the data dir and the Keychain directly (an export must not send the
//! data over the socket; an import must run with the daemon stopped).
//! Output wording follows Kludge's (docs/plans/pluck-move-mac.md).

use std::path::{Path, PathBuf};

use crate::crypto::{self, Mode, Source, Vault};
use crate::ipc::{self, Request, Response};
use crate::{backup as backups, paths, recovery, secret_input, transfer};

/// `pluck store <verb>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreCmd {
    Export {
        file: PathBuf,
        json: bool,
    },
    Import {
        file: PathBuf,
        replace: bool,
        json: bool,
    },
    Seal {
        check: bool,
        json: bool,
    },
    Recover {
        json: bool,
    },
    /// 3.17.1: a foreground read of the store key with the Keychain's
    /// dialog allowed (a new build's one prompt), proved against the data.
    Unlock {
        json: bool,
    },
    /// 3.17.1: the installer's copy of the data files
    /// (`<data dir>/backup/<label>/`, `backup`).
    Backup {
        label: String,
        json: bool,
    },
    /// Scratch data dirs only: delete their Keychain items.
    ForgetKeychain,
}

/// `pluck recovery <verb>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryCmd {
    Create,
    Rotate,
    Status { json: bool },
}

/// A failed command: its line (printed with the `pluck: ` prefix) and
/// exit code.
pub struct Fail(pub String, pub i32);

fn fail<T>(msg: impl Into<String>) -> Result<T, Fail> {
    Err(Fail(msg.into(), 1))
}

pub fn run_store(cmd: StoreCmd) -> i32 {
    finish(match cmd {
        StoreCmd::Export { file, json } => export(&file, json),
        StoreCmd::Import {
            file,
            replace,
            json,
        } => import(&file, replace, json),
        StoreCmd::Seal { check, json } => seal(check, json),
        StoreCmd::Recover { json } => recover(json),
        StoreCmd::Unlock { json } => unlock(json),
        StoreCmd::Backup { label, json } => backup(&label, json),
        StoreCmd::ForgetKeychain => forget_keychain(),
    })
}

pub fn run_recovery(cmd: RecoveryCmd) -> i32 {
    finish(match cmd {
        RecoveryCmd::Create => create(false),
        RecoveryCmd::Rotate => create(true),
        RecoveryCmd::Status { json } => recovery_status(json),
    })
}

fn finish(r: Result<(), Fail>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(Fail(msg, code)) => {
            say!("{msg}");
            code
        }
    }
}

fn data_dir() -> Result<PathBuf, Fail> {
    paths::dir().ok_or_else(|| Fail("no data directory".into(), 1))
}

/// The instance lock, held for the command: the daemon is stopped and
/// cannot start until we are done (a LaunchAgent copy waits for it).
fn hold_instance_lock(verb: &str) -> Result<std::fs::File, Fail> {
    let path =
        paths::file(crate::brand::LOCK_FILE).ok_or_else(|| Fail("no data directory".into(), 1))?;
    let f =
        std::fs::File::create(&path).map_err(|e| Fail(format!("{}: {e}", path.display()), 1))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => fail(format!(
            "{verb} needs the daemon stopped; run: pluck daemon stop"
        )),
        Err(std::fs::TryLockError::Error(e)) => fail(format!("{verb}: instance lock: {e}")),
    }
}

/// The key, or the store-closed line.
fn usable_key(mode: Mode) -> Result<[u8; 32], Fail> {
    let st = crypto::init(mode);
    st.key().ok_or_else(|| Fail(st.note.clone(), 1))
}

fn passphrase(confirm: bool) -> Result<zeroize::Zeroizing<String>, Fail> {
    let p = secret_input::read("Passphrase: ", confirm).map_err(|e| Fail(e, 1))?;
    if !secret_input::long_enough(&p) {
        return Err(Fail(
            format!(
                "the passphrase needs at least {} characters",
                secret_input::MIN_PASSPHRASE
            ),
            2,
        ));
    }
    Ok(p)
}

fn print_json(v: &impl serde::Serialize) {
    println!("{}", serde_json::to_string(v).unwrap_or_default());
}

fn export(file: &Path, json: bool) -> Result<(), Fail> {
    let dir = data_dir()?;
    if file.exists() {
        return fail(format!("store export: {} already exists", file.display()));
    }
    let key = usable_key(Mode::ReadOnly)?;
    let pass = passphrase(true)?;
    let e = transfer::export(
        &dir,
        file,
        &pass,
        &key,
        &crypto::Keychain,
        &transfer::Here,
        transfer::KDF,
    )
    .map_err(|e| Fail(format!("store export: {e}"), 1))?;
    if json {
        print_json(&e);
    } else {
        println!("exported: {} ({})", e.file, e.counts.words());
        if e.secret_values_missing > 0 {
            println!(
                "note: {} Secret value(s) were not in the Keychain; their labels moved, the values did not",
                e.secret_values_missing
            );
        }
    }
    Ok(())
}

/// UTC `YYYYMMDDTHHMMSSZ` for a backup's name.
fn utc_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn import(file: &Path, replace: bool, json: bool) -> Result<(), Fail> {
    let dir = data_dir()?;
    let _lock = hold_instance_lock("store import")?;
    let key = usable_key(Mode::Owner)?;
    let pass = passphrase(false).map_err(|f| match f.1 {
        2 => Fail(
            "store import: wrong passphrase or not a pluck export".into(),
            1,
        ),
        _ => f,
    })?;
    let i = transfer::import(
        &dir,
        file,
        &pass,
        &key,
        &crypto::Keychain,
        &transfer::Here,
        replace,
        &utc_stamp(),
    )
    .map_err(|e| Fail(e.to_string(), 1))?;
    if let Some(r) =
        recovery::recipient_path().and_then(|p| recovery::read_recipient(&p).ok().flatten())
    {
        let _ = recovery::reseal(&dir, &key, Some(&r));
    }
    if json {
        print_json(&i);
    } else {
        println!("imported: {} ({})", i.file, i.counts.words());
        if let Some(b) = &i.backup {
            println!("the previous store is kept in {b}");
        }
        println!("start Pluck again with: pluck daemon start");
    }
    Ok(())
}

fn current_recipient() -> Result<Option<String>, Fail> {
    match recovery::recipient_path() {
        Some(p) => recovery::read_recipient(&p).map_err(|e| Fail(e, 1)),
        None => Ok(None),
    }
}

fn seal(check: bool, json: bool) -> Result<(), Fail> {
    let dir = data_dir()?;
    let recipient = current_recipient()?;
    if !check {
        let Some(r) = recipient.as_deref() else {
            return fail(format!(
                "store seal: no recovery key (put its public half in {})",
                recovery::recipient_path().map_or_else(
                    || "~/.klugutils/recovery.pub".into(),
                    |p| p.display().to_string()
                )
            ));
        };
        let key = usable_key(Mode::ReadOnly)?;
        recovery::seal_into(&dir, &key, r).map_err(|e| Fail(format!("store seal: {e}"), 1))?;
    }
    let st = recovery::status_of(&dir, recipient.as_deref());
    if json {
        print_json(&st);
    } else {
        println!("{}", st.line());
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct Recovered {
    account: String,
    changed: bool,
}

fn recover(json: bool) -> Result<(), Fail> {
    let dir = data_dir()?;
    let _lock = hold_instance_lock("store recover")?;
    let blob = dir.join(recovery::BLOB_FILE);
    if !blob.exists() {
        return fail(format!(
            "store recover: no sealed key at {}",
            blob.display()
        ));
    }
    let secret = secret_input::read("Recovery key (AGE-SECRET-KEY-1...): ", false)
        .map_err(|e| Fail(e, 1))?;
    let key = recovery::unseal(&dir, &secret).map_err(|e| match e {
        recovery::UnsealError::NotASecret => Fail(
            "store recover: not an age secret key (AGE-SECRET-KEY-1...)".into(),
            2,
        ),
        recovery::UnsealError::NoBlob(p) => Fail(
            format!("store recover: no sealed key at {}", p.display()),
            1,
        ),
        recovery::UnsealError::WrongSecret => Fail(
            "store recover: that secret does not open db-key.age".into(),
            1,
        ),
    })?;
    drop(secret);
    let probes = crypto::probes(&dir);
    if !crypto::opens(&key, &probes) {
        return fail("store recover: the sealed key does not open this store");
    }
    let account = paths::key_account(&dir);
    let vault = crypto::Keychain;
    // Read with dialogs off: an item this build may not read yet is
    // never overwritten blind; `store unlock` asks first.
    let existing = vault
        .get(crypto::KEY_SERVICE, &account)
        .map_err(|e| {
            Fail(
                format!(
                    "store recover: the Keychain item (account {account}) could not be read \
                     without a prompt ({e}); run pluck store unlock first"
                ),
                1,
            )
        })?
        .and_then(|t| crypto::parse_key(&t));
    // Never overwrite an item whose key already opens the data.
    let changed = match existing {
        Some(k) if k == key || (!probes.is_empty() && crypto::opens(&k, &probes)) => false,
        _ => {
            vault
                .set(crypto::KEY_SERVICE, &account, &crypto::key_file_text(&key))
                .map_err(|e| Fail(format!("store recover: {e}"), 1))?;
            let back = vault
                .get(crypto::KEY_SERVICE, &account)
                .ok()
                .flatten()
                .and_then(|t| crypto::parse_key(&t));
            if back != Some(key) {
                return fail("store recover: the Keychain item did not read back");
            }
            true
        }
    };
    if json {
        print_json(&Recovered { account, changed });
    } else if changed {
        println!(
            "recovered: the store key is in {} (account {account})",
            crypto::HERE
        );
    } else {
        println!(
            "recovered: nothing to do, {} already opens the store",
            crypto::HERE_KEY
        );
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct Unlocked {
    account: String,
    /// "keychain", "keyfile" (a pre-3.17 `.key` not moved yet), "test",
    /// "none" (no store key yet: the daemon makes one at its first start).
    source: &'static str,
    checked: Vec<String>,
}

/// The line `store unlock` prints before the Keychain may ask.
#[cfg(not(target_os = "linux"))]
pub const UNLOCK_ASKS: &str = "macOS may ask once whether this build of Pluck may use its store \
     key: choose Always Allow (it asks for your login password)";
/// Linux: the one place Pluck lets the keyring's unlock dialog come up.
#[cfg(target_os = "linux")]
pub const UNLOCK_ASKS: &str = "the keyring may ask for its password (only this command lets it \
     ask; the daemon never does)";

fn unlock(json: bool) -> Result<(), Fail> {
    let dir = data_dir()?;
    let account = paths::key_account(&dir);
    let checked: Vec<String> = crypto::probes(&dir).into_iter().map(|(n, _)| n).collect();
    let done = |source: &'static str, line: String| {
        if json {
            print_json(&Unlocked {
                account: account.clone(),
                source,
                checked: checked.clone(),
            });
        } else {
            println!("{line}");
        }
        Ok(())
    };
    if let Some(k) = crypto::test_key() {
        if !crypto::opens(&k, &crypto::probes(&dir)) {
            return fail(format!(
                "store unlock: {} does not open the store",
                crypto::TEST_KEY_ENV
            ));
        }
        return done(
            "test",
            format!(
                "unlocked: {} (debug build); no Keychain",
                crypto::TEST_KEY_ENV
            ),
        );
    }
    say!("{UNLOCK_ASKS}");
    // The one read that may put up the dialog (a new build's cdhash, a
    // locked login keychain), as a reader: nothing is moved or minted.
    crypto::allow_keychain_ui(true);
    let asked = crypto::resolve(&dir, &account, &crypto::Keychain, Mode::ReadOnly);
    crypto::allow_keychain_ui(false);
    match asked.source {
        Source::Closed if asked.is_locked() && cfg!(target_os = "linux") => {
            return fail(format!(
                "store unlock: the Secret Service did not hand over the store key \
                 (account {account}): {}",
                asked.why.as_deref().unwrap_or("refused")
            ));
        }
        Source::Closed if asked.is_locked() => {
            return fail(format!(
                "store unlock: {} did not hand over the store key (account {account}): {}",
                crypto::STORE_NAME,
                asked.why.as_deref().unwrap_or("refused")
            ));
        }
        Source::Closed if checked.is_empty() && !dir.join(crypto::KEY_FILE).exists() => {
            return done(
                "none",
                "unlocked: nothing to unlock yet (no store key; the daemon makes one at its first start)"
                    .into(),
            );
        }
        Source::Closed => return fail(format!("store unlock: {}", asked.note)),
        Source::KeyFile => {
            return done(
                "keyfile",
                "unlocked: the key is still in .key; the daemon moves it into the Keychain at its next start"
                    .into(),
            );
        }
        Source::Keychain | Source::Test => {}
    }
    // Then as the daemon reads it: no dialog. "Allow" (not "Always
    // Allow") lets the read above through once and this one not.
    let quiet = crypto::resolve(&dir, &account, &crypto::Keychain, Mode::ReadOnly);
    if quiet.key().is_none() || quiet.key() != asked.key() {
        return fail(format!(
            "store unlock: this build read the store key once but not without asking \
             (account {account}); run pluck store unlock again and choose Always Allow"
        ));
    }
    done(
        "keychain",
        format!("unlocked: this build reads the store key (account {account})"),
    )
}

fn backup(label: &str, json: bool) -> Result<(), Fail> {
    let dir = data_dir()?;
    if !backups::valid_label(label) {
        return Err(Fail(
            format!(
                "store backup: {label:?} is not a backup name (letters, digits, '.', '-', '_')"
            ),
            2,
        ));
    }
    let key = usable_key(Mode::ReadOnly)?;
    let r = backups::take(&dir, label, &key).map_err(|e| Fail(format!("store backup: {e}"), 1))?;
    if json {
        print_json(&r);
    } else {
        println!(
            "backup: {} ({} files, {} images{}{})",
            r.dir,
            r.files,
            r.blobs,
            if r.unreadable > 0 {
                format!("; {} the key does not open", r.unreadable)
            } else {
                String::new()
            },
            if r.pruned.is_empty() {
                String::new()
            } else {
                format!("; deleted the older {}", r.pruned.join(", "))
            }
        );
    }
    Ok(())
}

fn forget_keychain() -> Result<(), Fail> {
    let dir = data_dir()?;
    if paths::dir_tag(&dir).is_none() {
        return fail(
            "store forget-keychain: refused for the default data dir (~/.pluck); only scratch data dirs",
        );
    }
    let account = paths::key_account(&dir);
    let vault = crypto::Keychain;
    let key = vault
        .get(crypto::KEY_SERVICE, &account)
        .ok()
        .flatten()
        .and_then(|t| crypto::parse_key(&t));
    let mut removed = 0;
    if let Some(k) = key {
        let refs: Vec<crate::secrets::SecretRef> =
            std::fs::read(dir.join(crate::secrets::METADATA_FILE))
                .ok()
                .and_then(|b| crypto::decrypt_with(&k, &b))
                .and_then(|p| serde_json::from_slice(&p).ok())
                .unwrap_or_default();
        for r in refs {
            if vault
                .delete(
                    crate::brand::KEYCHAIN_SERVICE,
                    &crate::secrets::account(r.id),
                )
                .is_ok()
            {
                removed += 1;
            }
        }
    }
    vault
        .delete(crypto::KEY_SERVICE, &account)
        .map_err(|e| Fail(format!("store forget-keychain: {e}"), 1))?;
    println!("forgot: {account} and {removed} Secret value(s)");
    Ok(())
}

fn create(rotate: bool) -> Result<(), Fail> {
    let path = recovery::recipient_path().ok_or_else(|| Fail("no home directory".into(), 1))?;
    let (secret, recipient) =
        recovery::create_at(&path, rotate).map_err(|e| Fail(e.to_string(), 1))?;
    println!("recipient: {recipient} (in {})", path.display());
    println!();
    println!("{}", *secret);
    println!();
    println!("This is your recovery key. It is shown once and kept nowhere: write it down");
    println!("or put it in a password manager, and keep it offline.");
    if rotate {
        println!("Older copies (backups sealed before this rotation) still open with the old key.");
    }
    // Pluck's own key, sealed now by the daemon that holds it.
    let (_, said) = seal_by_daemon();
    println!();
    println!("{said}");
    println!(
        "Kludge, Issei, Ply, Ermine and Yoink seal at their next start, or now with: {}.",
        PRODUCTS
            .iter()
            .map(|(_, _, cmd)| *cmd)
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

/// Pluck's own seal command.
pub const PLUCK_SEAL: &str = "pluck store seal";

/// Ask the running daemon to seal its store key to the recovery key now
/// (3.17.4, `ipc::Request::Seal`: it holds the key, so nothing reads the
/// Keychain again). (sealed, the line to show, naming the fix when not.)
pub fn seal_by_daemon() -> (bool, String) {
    match ipc::request(&Request::Seal) {
        Ok(Response::Text(line)) => (true, line),
        Ok(Response::Error(e)) => (
            false,
            format!("Pluck is not sealed to the new key ({e}): run `{PLUCK_SEAL}`"),
        ),
        Ok(other) => (
            false,
            format!(
                "Pluck is not sealed to the new key (the daemon answered {}): run `{PLUCK_SEAL}`",
                other.kind()
            ),
        ),
        Err(e) if e == ipc::DAEMON_NOT_RUNNING => (
            false,
            format!(
                "Pluck is not running, so its key is not sealed to the new key yet: run \
                 `{PLUCK_SEAL}` (or start Pluck: it seals at start)"
            ),
        ),
        Err(e) => (
            false,
            format!("Pluck is not sealed to the new key ({e}): run `{PLUCK_SEAL}`"),
        ),
    }
}

/// Installed products for `recovery status`, beside Pluck itself: the
/// binary, the name, the command that seals its key.
const PRODUCTS: &[(&str, &str, &str)] = &[
    ("kludge", "Kludge", "kludge db seal"),
    ("issei", "Issei", "issei store seal"),
    ("ply", "Ply", "ply store seal"),
    ("ermine", "Ermine", "ermine store seal"),
    // 3.35.0: Yoink 2.0.0.
    ("yoink", "Yoink", YOINK_SEAL),
];

/// One installed product's seal, in words.
struct ProductSeal {
    name: String,
    /// What its `--version` said (`7.1.0`), when it said one.
    version: Option<String>,
    word: String,
}

fn product_seals() -> Vec<ProductSeal> {
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    product_seals_with(|bin| {
        crate::sources::cli::find_binary(
            bin,
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            crate::command::is_executable,
        )
    })
}

/// `product_seals` with the binaries `find` finds (tests: a fixture).
fn product_seals_with(find: impl Fn(&str) -> Option<PathBuf>) -> Vec<ProductSeal> {
    let mut out = Vec::new();
    for (bin, name, _) in PRODUCTS {
        let Some(found) = find(bin) else {
            continue;
        };
        let t = std::time::Duration::from_secs(10);
        let said = crate::command::run(&found, &["--version"], t).unwrap_or_default();
        let version = parse_version(&said).map(|(a, b, c)| format!("{a}.{b}.{c}"));
        let word = match *bin {
            "kludge" => kludge_seal_word(&said, || {
                crate::command::run(&found, &["db", "seal", "--check", "--json"], t)
            }),
            "issei" => issei_seal_word(&said, || {
                crate::command::run(&found, &["doctor", "--json"], t)
            }),
            "ply" => ply_seal_word(&said, || {
                crate::command::run(&found, &["store", "status", "--json"], t)
            }),
            "yoink" => yoink_seal_word(&said, || {
                crate::command::run(&found, &["store", "status", "--json"], t)
            }),
            _ => ermine_seal_word(&said, || {
                crate::command::run(&found, &["store", "status", "--json"], t)
            }),
        };
        out.push(ProductSeal {
            name: name.to_string(),
            version,
            word,
        });
    }
    out
}

/// The first Ermine whose `store status --json` says `recovery`.
pub const ERMINE_STORE: (u32, u32, u32) = (2, 0, 0);

/// Ermine's closed-store lines (2.0.0), shown as they are: no key here,
/// a key that does not open it, a build not allowed yet.
const ERMINE_CLOSED: &[&str] = &[
    "ermine: the store is encrypted but this Mac's Keychain has no key for it",
    "ermine: this Mac's Keychain key does not open the store",
    "ermine: this build cannot read the store key without a prompt",
];

/// Ermine 2.0.0+: `ermine store status --json`'s `recovery`; a store
/// Ermine could not open is its line. Only `recovery` is read.
pub fn ermine_seal_word(version: &str, status: impl FnOnce() -> Said) -> String {
    if parse_version(version).is_none_or(|v| v < ERMINE_STORE) {
        return "needs Ermine 2.0.0".into();
    }
    let out = match status() {
        Ok(out) => out,
        Err(crate::command::Failure::Exit(e)) => {
            return e
                .lines()
                .map(str::trim)
                .find(|l| ERMINE_CLOSED.iter().any(|p| l.starts_with(p)))
                .map(str::to_string)
                .unwrap_or_else(|| "unknown (ermine store status --json failed)".into());
        }
        Err(_) => return "unknown (ermine store status --json failed)".into(),
    };
    match serde_json::from_str::<serde_json::Value>(out.trim()) {
        Ok(v) => shared_words(&v, "ermine store seal"),
        Err(_) => "unknown".into(),
    }
}

/// The first Yoink with a store (2.0.0: SQLCipher, `store status --json`).
pub const YOINK_STORE: (u32, u32, u32) = (2, 0, 0);
/// What seals Yoink's key now.
pub const YOINK_SEAL: &str = "yoink store seal";
/// `store status --json`'s `key` when the vault cannot be opened here.
const YOINK_KEY_CLOSED: [&str; 4] = ["missing", "mismatch", "locked", "error"];

/// Yoink 2.0.0+: `yoink store status --json` is Ermine's shape (`{store,
/// exists, encrypted, cipher, service, account, keystore, key, error,
/// entries, key_file, legacy, data_dir, recovery, recipient, sealed_to,
/// blob}`); `recovery` (the shared word, `sealed_to` and `blob` beside
/// it; an object in the shared shape is read too) gives the words. A key
/// that does not open the vault here (`key` missing, mismatch, locked or
/// error; the call still exits 0) adds Yoink's `error` line, which names
/// `yoink store unlock`; a call that exits 3 is that line alone.
pub fn yoink_seal_word(version: &str, status: impl FnOnce() -> Said) -> String {
    if parse_version(version).is_none_or(|v| v < YOINK_STORE) {
        return crate::sources::passwords::NEEDS_NEWER.into();
    }
    let out = match status() {
        Ok(out) => out,
        Err(crate::command::Failure::Exit(e)) => {
            return e
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with("yoink:"))
                .map(str::to_string)
                .unwrap_or_else(|| "unknown (yoink store status --json failed)".into());
        }
        Err(_) => return "unknown (yoink store status --json failed)".into(),
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(out.trim()) else {
        return "unknown".into();
    };
    let word = match v.get("recovery") {
        Some(r @ serde_json::Value::Object(_)) => shared_words(r, YOINK_SEAL),
        Some(serde_json::Value::String(_)) => shared_words(&v, YOINK_SEAL),
        _ => "unknown".into(),
    };
    let key = v.get("key").and_then(|k| k.as_str()).unwrap_or("");
    if !YOINK_KEY_CLOSED.contains(&key) {
        return word;
    }
    let why = v
        .get("error")
        .and_then(|e| e.as_str())
        .filter(|e| !e.trim().is_empty())
        .map(|e| format!("yoink: {}", e.trim_start_matches("yoink: ")))
        .unwrap_or_else(|| format!("the vault key is {key}: run `yoink store unlock`"));
    format!("{word}; {why}")
}

/// The daemon's store, when it did not open (its doctor's line).
fn pluck_closed_line() -> Option<String> {
    daemon_seen()
        .filter(|d| !d.store_open)
        .map(|d| d.store_line)
}

/// `pluck recovery status` as lines (Settings › Security shows the same).
pub fn status_lines() -> Result<Vec<String>, String> {
    let path = recovery::recipient_path();
    let recipient = current_recipient().map_err(|f| f.0)?;
    let own = recovery::status()?;
    let mut lines = vec![match (&recipient, &path) {
        (Some(r), Some(p)) => format!("recovery key: {r} (in {})", p.display()),
        (None, Some(p)) => format!(
            "recovery key: none ({} does not exist; run: pluck recovery create)",
            p.display()
        ),
        _ => "recovery key: none".into(),
    }];
    lines.push(format!(
        "  {:<8} {:<8} {}",
        "Pluck",
        env!("CARGO_PKG_VERSION"),
        seal_words(
            own.recovery,
            own.sealed_to.as_deref(),
            Some(&own.blob),
            PLUCK_SEAL
        )
    ));
    if let Some(l) = pluck_closed_line() {
        lines.push(format!("  {:<8} {:<8} {l}", "", ""));
    }
    for p in product_seals() {
        lines.push(format!(
            "  {:<8} {:<8} {}",
            p.name,
            p.version.as_deref().unwrap_or("?"),
            p.word
        ));
    }
    Ok(lines)
}

fn recovery_status(json: bool) -> Result<(), Fail> {
    if !json {
        for l in status_lines().map_err(|e| Fail(e, 1))? {
            println!("{l}");
        }
        return Ok(());
    }
    let path = recovery::recipient_path();
    let recipient = current_recipient()?;
    let own = recovery::status().map_err(|e| Fail(e, 1))?;
    let (mut others, mut versions) = (serde_json::Map::new(), serde_json::Map::new());
    for p in product_seals() {
        versions.insert(p.name.clone(), p.version.into());
        others.insert(p.name, serde_json::Value::String(p.word));
    }
    print_json(&serde_json::json!({
        "recipient_file": path.map(|p| p.display().to_string()),
        "recipient": recipient,
        "pluck": own,
        "products": others,
        "versions": versions,
    }));
    Ok(())
}

/// A call's answer for the seal words: stdout, or what it said on stderr.
type Said = Result<String, crate::command::Failure>;

/// Issei 2.0.0+: `issei doctor --json`'s `store.recovery` (never
/// `--apply`: as of 2.0.5 a plain `doctor --json` deletes nothing). A
/// store Issei could not open is its line (`parse::store_closed`).
fn issei_seal_word(version: &str, doctor: impl FnOnce() -> Said) -> String {
    use crate::sources::issei::parse;
    let mut closed = None;
    let word = parse::seal_word(version, || match doctor() {
        Ok(out) => Some(out),
        Err(crate::command::Failure::Exit(e)) => {
            closed = parse::store_closed(&e);
            None
        }
        Err(_) => None,
    });
    closed.unwrap_or(word)
}

/// A product's seal in words (3.17.4). A stale one says whether it was
/// sealed to an older key (`sealed_to` named) or not sealed yet (no blob
/// at `blob`), where its status says; else that it is not sealed to the
/// current key. Each names the product's seal command.
pub fn seal_words(
    recovery: &str,
    sealed_to: Option<&str>,
    blob: Option<&str>,
    seal: &str,
) -> String {
    match recovery {
        "sealed" => "sealed to the current key".into(),
        "stale" => {
            let what = if sealed_to.is_some_and(|s| !s.is_empty()) {
                "sealed to an older key"
            } else if blob.is_some_and(|b| !b.is_empty() && !Path::new(b).exists()) {
                "not sealed yet"
            } else {
                "not sealed to the current key"
            };
            format!("{what}; run `{seal}`")
        }
        _ => "unknown (no recovery key)".into(),
    }
}

/// `seal_words` from the shared status shape (`{"recovery", "sealed_to",
/// "blob"}`); `unknown` when `recovery` is not one of the three.
pub fn shared_words(v: &serde_json::Value, seal: &str) -> String {
    let field = |k: &str| v.get(k).and_then(|x| x.as_str());
    match field("recovery") {
        Some(w @ ("sealed" | "stale" | "none")) => {
            seal_words(w, field("sealed_to"), field("blob"), seal)
        }
        _ => "unknown".into(),
    }
}

/// Kludge 7.1.0+: `kludge db seal --check --json`'s `recovery`; a store
/// Kludge could not open is its hint (`parse::store_closed`).
pub fn kludge_seal_word(version: &str, check: impl FnOnce() -> Said) -> String {
    let at_least = parse_version(version).is_some_and(|v| v >= (7, 1, 0));
    if !at_least {
        return "needs Kludge 7.1.0".into();
    }
    let out = match check() {
        Ok(out) => out,
        Err(crate::command::Failure::Exit(e)) => {
            return crate::sources::kludge::parse::store_closed(&e)
                .unwrap_or_else(|| "unknown (kludge db seal --check failed)".into());
        }
        Err(_) => return "unknown (kludge db seal --check failed)".into(),
    };
    match serde_json::from_str::<serde_json::Value>(out.trim()) {
        Ok(v) => shared_words(&v, "kludge db seal"),
        Err(_) => "unknown".into(),
    }
}

/// The first Ply whose `store status --json` says `recovery` and `state`.
pub const PLY_STORE: (u32, u32, u32) = (3, 0, 0);

/// Ply 3.0.0+: `ply store status --json`'s `recovery` (and `state`: a
/// locked one says what unlocks it). Only those two fields are read.
pub fn ply_seal_word(version: &str, status: impl FnOnce() -> Said) -> String {
    if crate::ply::version(version).is_none_or(|v| v < PLY_STORE) {
        return "needs Ply 3.0.0".into();
    }
    let Ok(out) = status() else {
        return "unknown (ply store status --json failed)".into();
    };
    let v = serde_json::from_str::<serde_json::Value>(out.trim()).ok();
    let field = |k: &str| {
        v.as_ref()
            .and_then(|v| v.get(k)?.as_str().map(str::to_string))
    };
    let word = match &v {
        Some(v) => shared_words(v, "ply store seal"),
        None => "unknown".into(),
    };
    match field("state").as_deref() {
        Some("open") | None => word,
        Some(_) => format!("{word}; {}", crate::ply::LOCKED),
    }
}

/// `kludge 7.1.0` (or `7.1.0`, with a suffix) → (7, 1, 0).
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let word = text
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut it = word
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty());
    Some((
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next().and_then(|s| s.parse().ok()).unwrap_or(0),
    ))
}

/// The daemon as `pluck doctor` sees it over the socket.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DaemonSeen {
    pub pid: u32,
    pub version: String,
    pub items: usize,
    pub pinned: usize,
    pub secrets: usize,
    /// From its doctor (None: it did not say).
    pub notes: Option<usize>,
    /// Its store key resolved (its doctor's first line is not `Closed`).
    pub store_open: bool,
    /// That line's note (`crypto::LOCKED_LINE` when locked).
    pub store_line: String,
}

/// The daemon's half of `pluck doctor` in words (`daemon_doctor`):
/// (store open, its note, notes count).
pub fn read_daemon_doctor(text: &str) -> (bool, String, Option<usize>) {
    let mut open = true;
    let mut line = String::new();
    let mut notes = None;
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("store key: ") {
            let (source, note) = rest.split_once(": ").unwrap_or((rest, ""));
            open = source != "Closed";
            line = note.to_string();
        } else if let Some(n) = l.strip_prefix("notes: ") {
            notes = n.trim().parse().ok();
        }
    }
    (open, line, notes)
}

fn daemon_seen() -> Option<DaemonSeen> {
    let Ok(Response::Status {
        pid,
        items,
        pinned,
        secrets,
        version,
        ..
    }) = ipc::request(&Request::Status)
    else {
        return None;
    };
    let (store_open, store_line, notes) = match ipc::request(&Request::Doctor) {
        Ok(Response::Text(t)) => read_daemon_doctor(&t),
        _ => (true, String::new(), None),
    };
    Some(DaemonSeen {
        pid,
        version,
        items,
        pinned,
        secrets,
        notes,
        store_open,
        store_line,
    })
}

fn source_word(s: Source) -> &'static str {
    match s {
        Source::Keychain => "keychain",
        Source::KeyFile => "keyfile",
        Source::Test => "test",
        Source::Closed => "closed",
    }
}

/// `pluck doctor --json` (3.17.1; the installer's before and after): this
/// process's view of the store and the daemon's counts. Never key
/// material, never data.
fn doctor_json(dir: &Path) -> i32 {
    let st = crypto::init(Mode::ReadOnly);
    print_json(&serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "data_dir": dir.display().to_string(),
        "store": {
            "open": st.key().is_some(),
            "source": source_word(st.source),
            "account": st.account,
            "line": st.note,
            "why": st.why,
        },
        "key_file": dir.join(crypto::KEY_FILE).exists(),
        "wide": wide_entries(dir),
        "recovery": recovery::status().ok(),
        "daemon": daemon_seen(),
    }));
    0
}

/// `pluck doctor`: the store, its key, modes and the recovery seal, as
/// this process and the daemon see them. Never key material, never data.
pub fn doctor(json: bool) -> i32 {
    let Some(dir) = paths::dir() else {
        say!("no data directory");
        return 1;
    };
    if json {
        return doctor_json(&dir);
    }
    println!("{} {}", crate::brand::CLI, env!("CARGO_PKG_VERSION"));
    println!("data dir: {}", dir.display());
    let st = crypto::init(Mode::ReadOnly);
    println!(
        "store key: {} (service {}, account {})",
        match st.source {
            Source::Keychain if cfg!(target_os = "linux") => "in the Secret Service",
            Source::Keychain => "in the Keychain",
            Source::KeyFile => "in .key (not moved yet)",
            Source::Test => "test key",
            Source::Closed => "CLOSED",
        },
        crypto::KEY_SERVICE,
        st.account
    );
    println!("  {}", st.note);
    println!(
        ".key file: {}",
        if dir.join(crypto::KEY_FILE).exists() {
            "present"
        } else {
            "none"
        }
    );
    let wide = wide_entries(&dir);
    if wide.is_empty() {
        println!("modes: owner-only (dirs 0700, files 0600)");
    } else {
        println!(
            "modes: {} entries readable by others: {}",
            wide.len(),
            wide.join(", ")
        );
    }
    match recovery::status() {
        Ok(s) => println!("{}", s.line()),
        Err(e) => println!("recovery: {e}"),
    }
    match ipc::request(&Request::Status) {
        Ok(Response::Status {
            pid,
            items,
            pinned,
            secrets,
            version,
            ..
        }) => {
            println!(
                "daemon: running (pid {pid}, {version}): {items} items ({pinned} pinned), {secrets} secrets"
            );
            if let Ok(Response::Text(t)) = ipc::request(&Request::Doctor) {
                for l in t.lines() {
                    println!("  daemon {l}");
                }
            }
        }
        _ => match crate::cli::stop_reason() {
            Some(why) => println!("daemon: not running: {why}"),
            None => println!("daemon: not running"),
        },
    }
    0
}

/// The daemon's half of `pluck doctor` (`Request::Doctor`).
pub fn daemon_doctor() -> String {
    let st = crypto::state();
    let notes = crate::notes::count();
    format!("store key: {:?}: {}\nnotes: {notes}", st.source, st.note)
}

/// Names under `dir` with group or other permission bits.
fn wide_entries(dir: &Path) -> Vec<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut out = Vec::new();
        let mut check = |p: &Path, name: String| {
            if let Ok(m) = std::fs::symlink_metadata(p)
                && !m.file_type().is_symlink()
                && m.permissions().mode() & 0o077 != 0
            {
                out.push(format!("{name} ({:o})", m.permissions().mode() & 0o777));
            }
        };
        check(dir, ".".into());
        for sub in [PathBuf::new(), PathBuf::from(paths::BLOBS_DIR)] {
            if let Ok(rd) = std::fs::read_dir(dir.join(&sub)) {
                for e in rd.flatten() {
                    let name = sub.join(e.file_name()).display().to_string();
                    check(&e.path(), name);
                }
            }
        }
        out
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::command::Failure;

    #[test]
    fn yoink_status_needs_200_and_reads_either_recovery_shape() {
        let never = || -> Said { panic!("must not run below 2.0.0") };
        assert_eq!(yoink_seal_word("yoink 1.2.0", never), "needs Yoink 2.0.0");
        assert_eq!(yoink_seal_word("", never), "needs Yoink 2.0.0");
        // Issei's shape: the word with sealed_to and blob beside it.
        let flat = r#"{"store":"/x/vault.db","exists":true,"encrypted":true,"account":"db-key","key":{},"entries":3,"recovery":"sealed","sealed_to":"age1x","blob":"/x/db-key.age"}"#;
        assert_eq!(
            yoink_seal_word("yoink 2.0.0", || Ok(flat.into())),
            "sealed to the current key"
        );
        // The shared shape as its own object.
        let nested = r#"{"store":"/x/vault.db","recovery":{"recovery":"stale","recipient":"age1y","sealed_to":"age1x","blob":"/x/db-key.age"}}"#;
        assert_eq!(
            yoink_seal_word("yoink 2.1.0", || Ok(nested.into())),
            "sealed to an older key; run `yoink store seal`"
        );
        // 2.0.0 as built: locked still answers (exit 0), saying so in
        // key and error (measured against the real binary, 2026-11-23).
        let locked_status = r#"{"account":"db-key-b05e9989ec53","blob":null,"cipher":null,"encrypted":true,"entries":null,"error":"this build of yoink is not yet allowed to read the vault key from the Keychain (account db-key-b05e9989ec53); run once in a terminal: yoink store unlock","exists":true,"key":"locked","recovery":"none","sealed_to":null}"#;
        assert_eq!(
            yoink_seal_word("yoink 2.0.0", || Ok(locked_status.into())),
            "unknown (no recovery key); yoink: this build of yoink is not yet allowed to read \
             the vault key from the Keychain (account db-key-b05e9989ec53); run once in a \
             terminal: yoink store unlock"
        );
        let missing = r#"{"key":"missing","error":null,"recovery":"none"}"#;
        assert!(
            yoink_seal_word("yoink 2.0.0", || Ok(missing.into()))
                .ends_with("the vault key is missing: run `yoink store unlock`")
        );
        // Locked (exit 3): Yoink's line, naming the unlock.
        let locked = "yoink: the vault is locked: ...; run in a terminal: yoink store unlock\n";
        assert!(
            yoink_seal_word("yoink 2.0.0", || Err(Failure::Exit(locked.into())))
                .contains("yoink store unlock")
        );
        assert_eq!(
            yoink_seal_word("yoink 2.0.0", || Err(Failure::TimedOut)),
            "unknown (yoink store status --json failed)"
        );
    }

    /// `pluck recovery status` lists Yoink: the fixture as the only tool
    /// found (nothing real runs).
    #[cfg(unix)]
    #[test]
    fn recovery_status_lists_yoink_from_its_store_status() {
        assert!(
            PRODUCTS
                .iter()
                .any(|(b, n, _)| *b == "yoink" && *n == "Yoink")
        );
        let bin = crate::sources::passwords::fixture::yoink("recovery-yoink", false);
        let found = bin.clone();
        let seals = product_seals_with(|b| (b == "yoink").then(|| found.clone()));
        assert_eq!(seals.len(), 1);
        assert_eq!(seals[0].name, "Yoink");
        assert_eq!(seals[0].version.as_deref(), Some("2.0.0"));
        assert_eq!(seals[0].word, "sealed to the current key");
        // Locked: the line that names the unlock.
        std::fs::write(bin.parent().unwrap().join("locked"), "").unwrap();
        let found = bin.clone();
        let seals = product_seals_with(|b| (b == "yoink").then(|| found.clone()));
        assert!(
            seals[0].word.contains("yoink store unlock"),
            "{}",
            seals[0].word
        );
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    #[test]
    fn kludge_status_needs_710_and_reads_the_shared_shape() {
        let never = || -> Said { panic!("must not run below 7.1.0") };
        assert_eq!(
            kludge_seal_word("kludge 7.0.0", never),
            "needs Kludge 7.1.0"
        );
        assert_eq!(
            kludge_seal_word("kludge 6.9.12\n", never),
            "needs Kludge 7.1.0"
        );
        assert_eq!(kludge_seal_word("", never), "needs Kludge 7.1.0");
        // 7.1.0's banner line, as `kludge --version` prints it.
        let banner = include_str!("sources/testdata/kludge-7.1-version.txt");
        let sealed = include_str!("sources/testdata/kludge-7.1-db-seal-check.json");
        assert_eq!(
            kludge_seal_word(banner, || Ok(sealed.into())),
            "sealed to the current key"
        );
        let stale = r#"{"recovery":"stale","recipient":"age1y","sealed_to":"age1x","blob":"/k/db-key.age"}"#;
        assert_eq!(
            kludge_seal_word("kludge 7.2.3", || Ok(stale.into())),
            "sealed to an older key; run `kludge db seal`"
        );
        // No blob where it says: not sealed yet.
        let never = r#"{"recovery":"stale","recipient":"age1y","sealed_to":null,"blob":"/nonexistent-pluck-test/db-key.age"}"#;
        assert_eq!(
            kludge_seal_word("kludge 7.2.3", || Ok(never.into())),
            "not sealed yet; run `kludge db seal`"
        );
        let none =
            r#"{"recovery":"none","recipient":null,"sealed_to":null,"blob":"/k/db-key.age"}"#;
        assert_eq!(
            kludge_seal_word("kludge 8.0.0", || Ok(none.into())),
            "unknown (no recovery key)"
        );
        assert_eq!(
            kludge_seal_word("kludge 7.1.0", || Err(Failure::TimedOut)),
            "unknown (kludge db seal --check failed)"
        );
        assert_eq!(
            kludge_seal_word("kludge 7.1.0", || Ok("garbage".into())),
            "unknown"
        );
        // 7.1.0 headless, a build the Keychain has not allowed yet: the hint.
        let unlock = include_str!("sources/testdata/kludge-7.1-cannot-read-key-stderr.txt");
        assert_eq!(
            kludge_seal_word("kludge 7.1.0", || Err(Failure::Exit(unlock.into()))),
            "Open a terminal and run `kludge db unlock`"
        );
    }

    #[test]
    fn issei_status_needs_200_and_a_closed_store_is_its_line() {
        let never = || -> Said { panic!("must not run below 2.0.0") };
        assert_eq!(issei_seal_word("issei 1.8.0", never), "needs Issei 2.0.0");
        let doctor = include_str!("sources/testdata/issei-2.0-doctor.json");
        assert_eq!(
            issei_seal_word("issei 2.0.5", || Ok(doctor.into())),
            "sealed to the current key"
        );
        let refused = include_str!("sources/testdata/issei-2.0.2-not-allowed-stderr.txt");
        assert_eq!(
            issei_seal_word("issei 2.0.5", || Err(Failure::Exit(refused.into()))),
            refused.trim()
        );
        assert_eq!(
            issei_seal_word("issei 2.0.5", || Err(Failure::Exit("boom".into()))),
            "unknown (issei doctor --json failed)"
        );
    }

    #[test]
    fn ply_status_needs_300_and_reads_only_recovery_and_state() {
        let never = || -> Said { panic!("must not run below 3.0.0") };
        for v in ["ply 2.8.1", "ply 2.99.0\n", "", "ply"] {
            assert_eq!(ply_seal_word(v, never), "needs Ply 3.0.0", "{v:?}");
        }
        let open = include_str!("sources/testdata/ply-3.0-store-status.json");
        assert_eq!(
            ply_seal_word("ply 3.0.2", || Ok(open.into())),
            "sealed to the current key"
        );
        let locked = include_str!("sources/testdata/ply-3.0-store-status-locked.json");
        assert_eq!(
            ply_seal_word("ply 3.0.4", || Ok(locked.into())),
            "not sealed to the current key; run `ply store seal`; \
             Ply's saved state is locked: run `ply store unlock`"
        );
        assert_eq!(
            ply_seal_word("ply 3.0.0", || Err(Failure::TimedOut)),
            "unknown (ply store status --json failed)"
        );
        assert_eq!(ply_seal_word("ply 3.1.0", || Ok("{}".into())), "unknown");
    }

    #[test]
    fn ermine_status_needs_200_and_a_closed_store_is_its_line() {
        let never = || -> Said { panic!("must not run below 2.0.0") };
        for v in ["ermine 1.18.2", "", "ermine"] {
            assert_eq!(ermine_seal_word(v, never), "needs Ermine 2.0.0", "{v:?}");
        }
        let status = include_str!("sources/testdata/ermine-2.0-store-status.json");
        assert_eq!(
            ermine_seal_word("ermine 2.0.0", || Ok(status.into())),
            "sealed to the current key"
        );
        let closed = "ermine: this build cannot read the store key without a prompt \
                      (account db-key); run in a terminal: ermine store unlock\n";
        assert_eq!(
            ermine_seal_word("ermine 2.0.0", || Err(Failure::Exit(closed.into()))),
            closed.trim()
        );
        assert_eq!(
            ermine_seal_word("ermine 2.0.1", || Err(Failure::Exit("boom".into()))),
            "unknown (ermine store status --json failed)"
        );
        assert_eq!(
            ermine_seal_word("ermine 2.1.0", || Ok("{}".into())),
            "unknown"
        );
    }

    #[test]
    fn a_stale_seal_says_never_sealed_or_an_older_key_and_the_fix() {
        let dir = crate::paths::test_dir("seal-words");
        let blob = dir.join("db-key.age");
        let b = blob.to_string_lossy().into_owned();
        // Sealed_to named: an older key, whatever the blob.
        assert_eq!(
            seal_words("stale", Some("age1old"), Some(&b), PLUCK_SEAL),
            "sealed to an older key; run `pluck store seal`"
        );
        // No blob: not sealed yet.
        assert_eq!(
            seal_words("stale", None, Some(&b), PLUCK_SEAL),
            "not sealed yet; run `pluck store seal`"
        );
        // A blob but no word of whom it was sealed to, or no blob path:
        // only that it is not sealed to the current key.
        std::fs::write(&blob, b"age-encryption.org/v1").unwrap();
        assert_eq!(
            seal_words("stale", None, Some(&b), "ermine store seal"),
            "not sealed to the current key; run `ermine store seal`"
        );
        assert_eq!(
            seal_words("stale", None, None, "ply store seal"),
            "not sealed to the current key; run `ply store seal`"
        );
        assert_eq!(
            seal_words("sealed", None, None, PLUCK_SEAL),
            "sealed to the current key"
        );
        assert_eq!(
            seal_words("none", None, None, PLUCK_SEAL),
            "unknown (no recovery key)"
        );
        // Pluck's own status: what `status_lines` shows after a create.
        let (_s, r) = recovery::generate();
        std::fs::remove_file(&blob).unwrap();
        let own2 = recovery::status_of(&dir, Some(&r));
        assert_eq!(
            seal_words(
                own2.recovery,
                own2.sealed_to.as_deref(),
                Some(&own2.blob),
                PLUCK_SEAL
            ),
            "not sealed yet; run `pluck store seal`"
        );
        recovery::seal_into(&dir, &[1u8; 32], &r).unwrap();
        let own3 = recovery::status_of(&dir, Some(&r));
        assert_eq!(
            seal_words(
                own3.recovery,
                own3.sealed_to.as_deref(),
                Some(&own3.blob),
                PLUCK_SEAL
            ),
            "sealed to the current key"
        );
        let (_s, newer) = recovery::generate();
        let own4 = recovery::status_of(&dir, Some(&newer));
        assert_eq!(
            seal_words(
                own4.recovery,
                own4.sealed_to.as_deref(),
                Some(&own4.blob),
                PLUCK_SEAL
            ),
            "sealed to an older key; run `pluck store seal`"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_daemon_doctor_line_reads_back() {
        let open = "store key: Keychain: Keychain (account db-key)\nnotes: 4";
        assert_eq!(
            read_daemon_doctor(open),
            (true, "Keychain (account db-key)".into(), Some(4))
        );
        let locked = format!("store key: Closed: {}\nnotes: 0", crypto::LOCKED_LINE);
        assert_eq!(
            read_daemon_doctor(&locked),
            (false, crypto::LOCKED_LINE.into(), Some(0))
        );
        assert_eq!(read_daemon_doctor(""), (true, String::new(), None));
    }

    #[test]
    fn versions_and_stamps() {
        assert_eq!(parse_version("kludge 7.1.0"), Some((7, 1, 0)));
        assert_eq!(parse_version("7.10.2-beta"), Some((7, 10, 2)));
        assert_eq!(parse_version("kludge"), None);
        let s = utc_stamp();
        assert_eq!(s.len(), 16, "{s}");
        assert!(s.starts_with("20") && s.ends_with('Z'));
    }
}
