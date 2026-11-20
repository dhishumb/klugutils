use std::fs;
use tempfile::TempDir;
use yoink_core::{
    Error,
    generator::{self, Format, Spec},
    model::{CardFields, Category, Entry, Settings, Vault},
    storage::VaultReader,
    vault,
};
use yoink_desktop::storage::FilesystemStorage;

fn storage_in(dir: &TempDir) -> FilesystemStorage {
    FilesystemStorage::with_data_dir(dir.path().to_path_buf())
}

fn fixture_login(title: &str, user: &str, pw: &str) -> Entry {
    let mut e = Entry::new(Category::Login, title);
    e.username = Some(user.into());
    e.password = pw.into();
    e.url = Some(format!("https://{title}.example"));
    e.tags = vec!["work".into()];
    e
}

fn fixture_card() -> Entry {
    let mut e = Entry::new(Category::CreditCard, "amex personal");
    e.card = Some(CardFields {
        holder: Some("Vikram Gupta".into()),
        number: Some("3782 822463 10005".into()),
        expiry: Some("12/29".into()),
        cvv: Some("1234".into()),
    });
    e
}

fn fixture_note() -> Entry {
    let mut e = Entry::new(Category::SecureNote, "wifi");
    e.notes = Some("home: hunter2".into());
    e
}

#[test]
fn full_lifecycle_init_add_load_rotate() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);

    vault::init(&s, b"correct horse").unwrap();
    assert!(s.exists());

    let mut v = vault::load(&s, b"correct horse").unwrap();
    assert_eq!(v.entries.len(), 0);
    v.add(fixture_login("github", "vikram", "swordfish"));
    v.add(fixture_card());
    v.add(fixture_note());
    vault::save(&s, &v, b"correct horse").unwrap();

    assert!(s.backup.exists());

    let loaded = vault::load(&s, b"correct horse").unwrap();
    assert_eq!(loaded.entries.len(), 3);

    let gh = loaded.entries.iter().find(|e| e.title == "github").unwrap();
    assert_eq!(gh.username.as_deref(), Some("vikram"));
    assert_eq!(gh.password, "swordfish");
    assert_eq!(gh.url.as_deref(), Some("https://github.example"));
    assert_eq!(gh.tags, vec!["work"]);

    let card = loaded
        .entries
        .iter()
        .find(|e| e.category == Category::CreditCard)
        .unwrap();
    let cf = card.card.as_ref().unwrap();
    assert_eq!(cf.holder.as_deref(), Some("Vikram Gupta"));
    assert_eq!(cf.cvv.as_deref(), Some("1234"));

    let note = loaded
        .entries
        .iter()
        .find(|e| e.category == Category::SecureNote)
        .unwrap();
    assert_eq!(note.notes.as_deref(), Some("home: hunter2"));

    assert_eq!(loaded.settings.idle_lock_secs, 300);
    assert_eq!(loaded.settings.clipboard_clear_secs, 15);
}

#[test]
fn settings_persist_across_saves() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    vault::init(&s, b"pw").unwrap();

    let mut v = vault::load(&s, b"pw").unwrap();
    v.settings.idle_lock_secs = 60;
    v.settings.clipboard_clear_secs = 30;
    vault::save(&s, &v, b"pw").unwrap();

    let reloaded = vault::load(&s, b"pw").unwrap();
    assert_eq!(reloaded.settings.idle_lock_secs, 60);
    assert_eq!(reloaded.settings.clipboard_clear_secs, 30);
}

#[test]
fn master_password_rotation() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);

    vault::init(&s, b"old-master-pw").unwrap();
    let mut v = vault::load(&s, b"old-master-pw").unwrap();
    v.add(fixture_login(
        "github",
        "vikram",
        "secret-data-that-must-survive",
    ));
    vault::save(&s, &v, b"old-master-pw").unwrap();

    let v = vault::load(&s, b"old-master-pw").unwrap();
    vault::save(&s, &v, b"shiny-new-pw").unwrap();

    let err = vault::load(&s, b"old-master-pw").unwrap_err();
    assert!(
        matches!(err, Error::BadPassword),
        "old password should fail, got {err:?}"
    );

    let after = vault::load(&s, b"shiny-new-pw").unwrap();
    let gh = after.entries.iter().find(|e| e.title == "github").unwrap();
    assert_eq!(gh.password, "secret-data-that-must-survive");
}

#[test]
fn generator_formats_produce_expected_shape() {
    let pw = generator::generate(Spec {
        format: Format::Password,
        length: 24,
        ..Spec::default()
    });
    assert_eq!(pw.len(), 24);

    let hex = generator::generate(Spec {
        format: Format::Hex,
        length: 64,
        ..Spec::default()
    });
    assert_eq!(hex.len(), 64);
    assert!(
        hex.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
    );

    let b64 = generator::generate(Spec {
        format: Format::Base64Url,
        length: 43,
        ..Spec::default()
    });
    assert_eq!(b64.len(), 43);
    assert!(
        b64.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );

    let alnum = generator::generate(Spec {
        format: Format::Alphanumeric,
        length: 32,
        ..Spec::default()
    });
    assert_eq!(alnum.len(), 32);
    assert!(alnum.chars().all(|c| c.is_ascii_alphanumeric()));
}

#[test]
fn vault_with_default_settings_loads_for_legacy_format() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    vault::save(&s, &Vault::new(), b"pw").unwrap();
    let loaded = vault::load(&s, b"pw").unwrap();
    assert_eq!(loaded.settings.idle_lock_secs, 300);
    assert_eq!(loaded.settings.clipboard_clear_secs, 15);
}

#[test]
fn custom_categories_persist_in_vault() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    vault::init(&s, b"pw").unwrap();

    let mut v = vault::load(&s, b"pw").unwrap();
    v.settings.custom_categories.push("crypto wallet".into());
    v.settings.custom_categories.push("ssh key".into());
    let mut e = Entry::new(Category::Custom("crypto wallet".into()), "ledger");
    e.password = "12-word phrase".into();
    v.add(e);
    vault::save(&s, &v, b"pw").unwrap();

    let loaded = vault::load(&s, b"pw").unwrap();
    assert_eq!(
        loaded.settings.custom_categories,
        vec!["crypto wallet".to_string(), "ssh key".to_string()]
    );

    let avail = loaded.settings.available_categories();
    assert_eq!(avail.len(), 5);
    assert!(avail.contains(&Category::Login));
    assert!(avail.contains(&Category::Custom("crypto wallet".into())));
    assert!(avail.contains(&Category::Custom("ssh key".into())));
}

#[test]
fn builtin_name_collision_check() {
    assert!(Settings::is_builtin_name("login"));
    assert!(Settings::is_builtin_name("LOGIN"));
    assert!(Settings::is_builtin_name(" Credit Card "));
    assert!(Settings::is_builtin_name("note"));
    assert!(!Settings::is_builtin_name("ssh keys"));
    assert!(!Settings::is_builtin_name("crypto wallet"));
}

#[test]
fn vault_relocate_moves_file_and_backup() {
    let src_dir = TempDir::new().unwrap();
    let dst_dir = TempDir::new().unwrap();
    let src = storage_in(&src_dir);

    vault::init(&src, b"pw").unwrap();
    let v = vault::load(&src, b"pw").unwrap();
    vault::save(&src, &v, b"pw").unwrap();
    assert!(src.vault.exists());
    assert!(src.backup.exists());

    let dst_vault = dst_dir.path().join("vault.yoink");
    let dst = FilesystemStorage::from_vault_path(dst_vault.clone());
    fs::rename(&src.vault, &dst.vault).unwrap();
    fs::rename(&src.backup, &dst.backup).unwrap();

    let loaded = vault::load(&dst, b"pw").unwrap();
    assert_eq!(loaded.entries.len(), 0);

    assert!(!src.vault.exists());
    assert!(!src.backup.exists());
    assert!(dst.vault.exists());
    assert!(dst.backup.exists());
}

#[test]
fn storage_from_vault_path_derives_backup() {
    let s = FilesystemStorage::from_vault_path("/tmp/x/secrets.yoink".into());
    assert_eq!(s.vault.display().to_string(), "/tmp/x/secrets.yoink");
    assert_eq!(s.backup.display().to_string(), "/tmp/x/secrets.yoink.bak");
    assert_eq!(s.data_dir.display().to_string(), "/tmp/x");
}

#[test]
fn vault_file_starts_with_magic() {
    // `yoink adopt` validates an arbitrary file is a yoink vault by checking
    // the magic bytes at the start. Verify saves actually produce them.
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    vault::save(&s, &Vault::new(), b"pw").unwrap();
    let bytes = fs::read(&s.vault).unwrap();
    assert!(bytes.starts_with(yoink_core::crypto::MAGIC));
}

#[test]
fn wrong_password_after_rotation_does_not_leak_state() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    vault::init(&s, b"first").unwrap();
    let v = vault::load(&s, b"first").unwrap();
    vault::save(&s, &v, b"second").unwrap();
    vault::save(&s, &v, b"third").unwrap();

    for pw in [b"first".as_ref(), b"second".as_ref()] {
        assert!(matches!(vault::load(&s, pw), Err(Error::BadPassword)));
    }
    assert!(vault::load(&s, b"third").is_ok());
}

/// Google / Chrome CSV import end-to-end against a real on-disk vault:
/// parse → plan → add → save → reload, with duplicate detection on a
/// second run.
#[test]
fn import_google_csv_into_vault_is_idempotent() {
    use yoink_core::import::{self, ImportOptions};

    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    vault::init(&s, b"pw").unwrap();

    let csv = "name,url,username,password,note\n\
github.com,https://github.com/login,vikram,hunter2,\n\
\"Bank, The\",https://bank.example/,v@example.com,\"p,w\"\"x\",\"two\nlines\"\n\
passkey.example,https://passkey.example/,,,\n";

    let opts = ImportOptions {
        tag: Some("google".into()),
        allow_duplicates: false,
    };

    let mut v = vault::load(&s, b"pw").unwrap();
    let report = import::plan_google_csv(&v, csv.as_bytes(), &opts).unwrap();
    assert_eq!(report.new_entries.len(), 2);
    assert_eq!(report.duplicates.len(), 0);
    assert_eq!(report.skipped_empty, 1);
    for e in report.new_entries {
        v.add(e);
    }
    vault::save(&s, &v, b"pw").unwrap();

    let v = vault::load(&s, b"pw").unwrap();
    assert_eq!(v.entries.len(), 2);
    let bank = v.entries.iter().find(|e| e.title == "Bank, The").unwrap();
    assert_eq!(bank.password, "p,w\"x");
    assert_eq!(bank.notes.as_deref(), Some("two\nlines"));
    assert_eq!(bank.tags, vec!["google"]);
    assert_eq!(bank.category, Category::Login);
    assert!(v.find("github").len() == 1);

    // Re-importing the same file adds nothing.
    let report = import::plan_google_csv(&v, csv.as_bytes(), &opts).unwrap();
    assert_eq!(report.new_entries.len(), 0);
    assert_eq!(report.duplicates.len(), 2);
}

/// A failed write must never leave the live vault missing: the temp
/// file is written first, and only then is the old vault rotated.
#[test]
fn save_failure_leaves_live_vault_intact() {
    let dir = TempDir::new().unwrap();
    let s = storage_in(&dir);
    let mut v = Vault::new();
    v.add(fixture_login("github", "vikram", "swordfish"));
    vault::save(&s, &v, b"pw").unwrap();
    let before = fs::read(&s.vault).unwrap();

    // Make the temp path un-writable by planting a directory there.
    let tmp = {
        let mut p = s.vault.as_os_str().to_owned();
        p.push(".tmp");
        std::path::PathBuf::from(p)
    };
    fs::create_dir(&tmp).unwrap();

    assert!(vault::save(&s, &v, b"pw").is_err());
    assert!(s.vault.exists(), "live vault must survive a failed save");
    assert_eq!(fs::read(&s.vault).unwrap(), before);
    assert!(
        !s.backup.exists(),
        "no rotation should happen before the write succeeds"
    );
}
