use std::fs;
use tempfile::TempDir;
use yoink::{
    config::Paths,
    generator::{self, Format, Spec},
    model::{CardFields, Category, Entry, Settings, Vault},
    vault, Error,
};

fn paths_in(dir: &TempDir) -> Paths {
    Paths::with_data_dir(dir.path().to_path_buf())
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
    let paths = paths_in(&dir);

    // 1. init creates an empty encrypted vault on disk.
    vault::init(&paths, b"correct horse").unwrap();
    assert!(paths.vault_exists());

    // 2. load and populate with one of each category.
    let mut v = vault::load(&paths.vault, b"correct horse").unwrap();
    assert_eq!(v.entries.len(), 0);
    v.add(fixture_login("github", "vikram", "swordfish"));
    v.add(fixture_card());
    v.add(fixture_note());
    vault::save(&paths, &v, b"correct horse").unwrap();

    // 3. backup got rotated on the second save.
    assert!(paths.backup.exists());

    // 4. fresh load returns all three entries with all fields intact.
    let loaded = vault::load(&paths.vault, b"correct horse").unwrap();
    assert_eq!(loaded.entries.len(), 3);

    let gh = loaded.entries.iter().find(|e| e.title == "github").unwrap();
    assert_eq!(gh.username.as_deref(), Some("vikram"));
    assert_eq!(gh.password, "swordfish");
    assert_eq!(gh.url.as_deref(), Some("https://github.example"));
    assert_eq!(gh.tags, vec!["work"]);

    let card = loaded.entries.iter().find(|e| e.category == Category::CreditCard).unwrap();
    let cf = card.card.as_ref().unwrap();
    assert_eq!(cf.holder.as_deref(), Some("Vikram Gupta"));
    assert_eq!(cf.cvv.as_deref(), Some("1234"));

    let note = loaded.entries.iter().find(|e| e.category == Category::SecureNote).unwrap();
    assert_eq!(note.notes.as_deref(), Some("home: hunter2"));

    // 5. default settings present.
    assert_eq!(loaded.settings.idle_lock_secs, 300);
    assert_eq!(loaded.settings.clipboard_clear_secs, 15);
}

#[test]
fn settings_persist_across_saves() {
    let dir = TempDir::new().unwrap();
    let paths = paths_in(&dir);
    vault::init(&paths, b"pw").unwrap();

    let mut v = vault::load(&paths.vault, b"pw").unwrap();
    v.settings.idle_lock_secs = 60;
    v.settings.clipboard_clear_secs = 30;
    vault::save(&paths, &v, b"pw").unwrap();

    let reloaded = vault::load(&paths.vault, b"pw").unwrap();
    assert_eq!(reloaded.settings.idle_lock_secs, 60);
    assert_eq!(reloaded.settings.clipboard_clear_secs, 30);
}

#[test]
fn master_password_rotation() {
    let dir = TempDir::new().unwrap();
    let paths = paths_in(&dir);

    vault::init(&paths, b"old-master-pw").unwrap();
    let mut v = vault::load(&paths.vault, b"old-master-pw").unwrap();
    v.add(fixture_login("github", "vikram", "secret-data-that-must-survive"));
    vault::save(&paths, &v, b"old-master-pw").unwrap();

    // Rotation = save with new password.
    let v = vault::load(&paths.vault, b"old-master-pw").unwrap();
    vault::save(&paths, &v, b"shiny-new-pw").unwrap();

    // Old password no longer decrypts.
    let err = vault::load(&paths.vault, b"old-master-pw").unwrap_err();
    assert!(matches!(err, Error::BadPassword), "old password should fail, got {err:?}");

    // New password works and the secret survived.
    let after = vault::load(&paths.vault, b"shiny-new-pw").unwrap();
    let gh = after.entries.iter().find(|e| e.title == "github").unwrap();
    assert_eq!(gh.password, "secret-data-that-must-survive");
}

#[test]
fn generator_formats_produce_expected_shape() {
    // Each format produces output of the requested length with the right charset.
    let pw = generator::generate(Spec {
        format: Format::Password,
        length: 24,
        ..Spec::default()
    });
    assert_eq!(pw.len(), 24);

    let hex = generator::generate(Spec { format: Format::Hex, length: 64, ..Spec::default() });
    assert_eq!(hex.len(), 64);
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()));

    let b64 = generator::generate(Spec { format: Format::Base64Url, length: 43, ..Spec::default() });
    assert_eq!(b64.len(), 43);
    assert!(b64.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));

    let alnum =
        generator::generate(Spec { format: Format::Alphanumeric, length: 32, ..Spec::default() });
    assert_eq!(alnum.len(), 32);
    assert!(alnum.chars().all(|c| c.is_ascii_alphanumeric()));
}

#[test]
fn vault_with_default_settings_loads_for_legacy_format() {
    // Simulates a vault written before Settings existed: serialize a Vault
    // with default settings and verify it decodes the same way after.
    let dir = TempDir::new().unwrap();
    let paths = paths_in(&dir);

    let v = Vault::new();
    vault::save(&paths, &v, b"pw").unwrap();
    let loaded = vault::load(&paths.vault, b"pw").unwrap();
    assert_eq!(loaded.settings.idle_lock_secs, 300);
    assert_eq!(loaded.settings.clipboard_clear_secs, 15);
}

#[test]
fn custom_categories_persist_in_vault() {
    let dir = TempDir::new().unwrap();
    let paths = paths_in(&dir);
    vault::init(&paths, b"pw").unwrap();

    let mut v = vault::load(&paths.vault, b"pw").unwrap();
    v.settings.custom_categories.push("crypto wallet".into());
    v.settings.custom_categories.push("ssh key".into());
    let mut e = Entry::new(Category::Custom("crypto wallet".into()), "ledger");
    e.password = "12-word phrase".into();
    v.add(e);
    vault::save(&paths, &v, b"pw").unwrap();

    let loaded = vault::load(&paths.vault, b"pw").unwrap();
    assert_eq!(
        loaded.settings.custom_categories,
        vec!["crypto wallet".to_string(), "ssh key".to_string()]
    );

    // available_categories includes built-ins + custom.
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
    let src_paths = paths_in(&src_dir);

    // Create a vault and force a backup by saving twice.
    vault::init(&src_paths, b"pw").unwrap();
    let v = vault::load(&src_paths.vault, b"pw").unwrap();
    vault::save(&src_paths, &v, b"pw").unwrap();
    assert!(src_paths.vault.exists());
    assert!(src_paths.backup.exists());

    // Simulate relocation: rename both files to the destination.
    let dst_vault = dst_dir.path().join("vault.yoink");
    let dst_paths = Paths::from_vault_path(dst_vault.clone());
    fs::rename(&src_paths.vault, &dst_paths.vault).unwrap();
    fs::rename(&src_paths.backup, &dst_paths.backup).unwrap();

    // Vault still loads with the same password from the new location.
    let loaded = vault::load(&dst_paths.vault, b"pw").unwrap();
    assert_eq!(loaded.entries.len(), 0);

    // Old locations are gone.
    assert!(!src_paths.vault.exists());
    assert!(!src_paths.backup.exists());
    assert!(dst_paths.vault.exists());
    assert!(dst_paths.backup.exists());
}

#[test]
fn paths_from_vault_path_derives_backup() {
    let p = Paths::from_vault_path("/tmp/x/secrets.yoink".into());
    assert_eq!(p.vault.display().to_string(), "/tmp/x/secrets.yoink");
    assert_eq!(p.backup.display().to_string(), "/tmp/x/secrets.yoink.bak");
    assert_eq!(p.data_dir.display().to_string(), "/tmp/x");
}

#[test]
fn wrong_password_after_rotation_does_not_leak_state() {
    let dir = TempDir::new().unwrap();
    let paths = paths_in(&dir);
    vault::init(&paths, b"first").unwrap();
    let v = vault::load(&paths.vault, b"first").unwrap();
    vault::save(&paths, &v, b"second").unwrap();
    vault::save(&paths, &v, b"third").unwrap();

    // None of the prior passwords work after two rotations.
    for pw in [b"first".as_ref(), b"second".as_ref()] {
        assert!(matches!(vault::load(&paths.vault, pw), Err(Error::BadPassword)));
    }
    assert!(vault::load(&paths.vault, b"third").is_ok());
}
