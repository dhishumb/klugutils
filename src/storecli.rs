//! The client side of `pluck doctor`, `pluck store …` and `pluck
//! recovery …` (3.17.0). Unlike the other client commands these work on
//! the data dir and the Keychain directly (an export must not send the
//! data over the socket; an import must run with the daemon stopped).
//! Output wording follows Kludge's (docs/plans/pluck-move-mac.md).

use std::path::{Path, PathBuf};

use crate::crypto::{self, Mode, Source, Vault};
use crate::ipc::{self, Request, Response};
use crate::{paths, recovery, secret_input, transfer};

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
            return fail(
                "store seal: no recovery key (put its public half in ~/.config/dhishumb/recovery.pub)",
            );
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
    let existing = vault
        .get(crypto::KEY_SERVICE, &account)
        .map_err(|e| Fail(format!("store recover: {e}"), 1))?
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
        println!("recovered: the store key is in this Mac's Keychain (account {account})");
    } else {
        println!("recovered: nothing to do, this Mac's Keychain key already opens the store");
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
    println!("Every product seals its store key to the new recipient at its next start.");
    Ok(())
}

/// Installed products for `recovery status`, beside Pluck itself.
const PRODUCTS: &[(&str, &str)] = &[
    ("kludge", "Kludge"),
    ("issei", "Issei"),
    ("ply", "Ply"),
    ("ermine", "Ermine"),
];

/// One installed product's seal, in words.
struct ProductSeal {
    name: String,
    word: String,
}

fn product_seals() -> Vec<ProductSeal> {
    let mut out = Vec::new();
    for (bin, name) in PRODUCTS {
        let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
        let Some(found) = crate::sources::cli::find_binary(
            bin,
            std::env::var_os("PATH").as_deref(),
            home.as_deref(),
            crate::command::is_executable,
        ) else {
            continue;
        };
        let word = match *bin {
            "kludge" => kludge_seal(&found),
            "issei" => issei_seal(&found),
            _ => "pending their release".into(),
        };
        out.push(ProductSeal {
            name: name.to_string(),
            word,
        });
    }
    out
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
    lines.push(format!("  {:<8} {}", "Pluck", product_word(own.recovery)));
    for p in product_seals() {
        lines.push(format!("  {:<8} {}", p.name, p.word));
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
    let mut others = serde_json::Map::new();
    for p in product_seals() {
        others.insert(p.name, serde_json::Value::String(p.word));
    }
    print_json(&serde_json::json!({
        "recipient_file": path.map(|p| p.display().to_string()),
        "recipient": recipient,
        "pluck": own,
        "products": others,
    }));
    Ok(())
}

/// Issei 2.0.0+: `issei doctor --json`'s `store.recovery`.
fn issei_seal(bin: &Path) -> String {
    let t = std::time::Duration::from_secs(10);
    let version = crate::command::run(bin, &["--version"], t).unwrap_or_default();
    issei_seal_word(&version, || {
        crate::command::run(bin, &["doctor", "--json"], t).ok()
    })
}

fn issei_seal_word(version: &str, doctor: impl FnOnce() -> Option<String>) -> String {
    crate::sources::issei::parse::seal_word(version, doctor)
}

fn product_word(recovery: &str) -> &'static str {
    match recovery {
        "sealed" => "sealed to the current key",
        "stale" => "sealed to an old key (or not yet); it reseals at its next start",
        _ => "unknown (no recovery key)",
    }
}

/// Kludge 7.1.0+: `kludge db seal --check --json`'s `recovery`.
fn kludge_seal(bin: &Path) -> String {
    let t = std::time::Duration::from_secs(10);
    let version = crate::command::run(bin, &["--version"], t).unwrap_or_default();
    kludge_seal_word(&version, || {
        crate::command::run(bin, &["db", "seal", "--check", "--json"], t).ok()
    })
}

/// Pure part of `kludge_seal`: `version` is `kludge --version`'s output.
pub fn kludge_seal_word(version: &str, check: impl FnOnce() -> Option<String>) -> String {
    let at_least = parse_version(version).is_some_and(|v| v >= (7, 1, 0));
    if !at_least {
        return "needs Kludge 7.1.0".into();
    }
    let Some(out) = check() else {
        return "unknown (kludge db seal --check failed)".into();
    };
    let word = serde_json::from_str::<serde_json::Value>(out.trim())
        .ok()
        .and_then(|v| {
            v.get("recovery")
                .and_then(|r| r.as_str())
                .map(str::to_string)
        });
    match word.as_deref() {
        Some(w @ ("sealed" | "stale" | "none")) => product_word(w).into(),
        _ => "unknown".into(),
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

/// `pluck doctor`: the store, its key, modes and the recovery seal, as
/// this process and the daemon see them. Never key material, never data.
pub fn doctor() -> i32 {
    let Some(dir) = paths::dir() else {
        say!("no data directory");
        return 1;
    };
    println!("{} {}", crate::brand::CLI, env!("CARGO_PKG_VERSION"));
    println!("data dir: {}", dir.display());
    let st = crypto::init(Mode::ReadOnly);
    println!(
        "store key: {} (service {}, account {})",
        match st.source {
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
        _ => println!("daemon: not running"),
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

    #[test]
    fn kludge_status_needs_710_and_reads_the_shared_shape() {
        let never = || -> Option<String> { panic!("must not run below 7.1.0") };
        assert_eq!(
            kludge_seal_word("kludge 7.0.0", never),
            "needs Kludge 7.1.0"
        );
        assert_eq!(
            kludge_seal_word("kludge 6.9.12\n", never),
            "needs Kludge 7.1.0"
        );
        assert_eq!(kludge_seal_word("", never), "needs Kludge 7.1.0");
        let sealed = r#"{"recovery":"sealed","recipient":"age1x","sealed_to":"age1x","blob":"/k/db-key.age"}"#;
        assert_eq!(
            kludge_seal_word("kludge 7.1.0", || Some(sealed.into())),
            "sealed to the current key"
        );
        let stale = r#"{"recovery":"stale","recipient":"age1y","sealed_to":"age1x","blob":"/k/db-key.age"}"#;
        assert!(
            kludge_seal_word("kludge 7.2.3", || Some(stale.into()))
                .starts_with("sealed to an old key")
        );
        let none =
            r#"{"recovery":"none","recipient":null,"sealed_to":null,"blob":"/k/db-key.age"}"#;
        assert_eq!(
            kludge_seal_word("kludge 8.0.0", || Some(none.into())),
            "unknown (no recovery key)"
        );
        assert_eq!(
            kludge_seal_word("kludge 7.1.0", || None),
            "unknown (kludge db seal --check failed)"
        );
        assert_eq!(
            kludge_seal_word("kludge 7.1.0", || Some("garbage".into())),
            "unknown"
        );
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
