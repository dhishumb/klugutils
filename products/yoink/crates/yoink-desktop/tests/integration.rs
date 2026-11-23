//! The 2.0.0 store through the library: the lifecycle the 1.x tests
//! covered (add, settings, custom categories, import), on `vault.db`.

use yoink_core::{
    generator::{self, Format, Spec},
    key::Key,
    model::{CardFields, Category, Entry, Settings},
    store::Store,
};

fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("yoink-int.")
        .tempdir_in("/tmp")
        .unwrap()
}

#[test]
fn full_lifecycle_add_edit_delete_reopen() {
    let t = scratch();
    let db = t.path().join("vault.db");
    let k = Key::generate();
    let s = Store::create(&db, &k).unwrap();
    let mut gh = Entry::new(Category::Login, "github");
    gh.username = Some("vikram".into());
    gh.password = "swordfish".into();
    gh.tags = vec!["work".into()];
    s.put(&gh).unwrap();
    let mut card = Entry::new(Category::CreditCard, "amex personal");
    card.card = Some(CardFields {
        holder: Some("Vikram Gupta".into()),
        number: Some("3782 822463 10005".into()),
        expiry: Some("12/29".into()),
        cvv: Some("1234".into()),
    });
    s.put(&card).unwrap();
    gh.password = "changed".into();
    s.put(&gh).unwrap();
    drop(s);

    let s = Store::open(&db, &k).unwrap();
    let v = s.load_vault().unwrap();
    assert_eq!(v.entries.len(), 2);
    assert_eq!(v.entries[0].password, "changed");
    assert_eq!(v.entries[1], card);
    assert!(s.delete(card.id).unwrap());
    assert_eq!(s.count().unwrap(), 1);
}

#[test]
fn settings_and_custom_categories_persist() {
    let t = scratch();
    let db = t.path().join("vault.db");
    let k = Key::generate();
    let s = Store::create(&db, &k).unwrap();
    assert_eq!(s.settings().unwrap(), Settings::default());
    let set = Settings {
        idle_lock_secs: 900,
        custom_categories: vec!["crypto wallet".into(), "ssh key".into()],
        ..Settings::default()
    };
    s.save_settings(&set).unwrap();
    let mut e = Entry::new(Category::Custom("crypto wallet".into()), "ledger");
    e.password = "12-word phrase".into();
    s.put(&e).unwrap();
    drop(s);
    let s = Store::open(&db, &k).unwrap();
    let back = s.settings().unwrap();
    assert_eq!(back, set);
    assert_eq!(back.available_categories().len(), 5);
    assert_eq!(s.entries().unwrap()[0].category, e.category);
}

#[test]
fn builtin_name_collision_check() {
    assert!(Settings::is_builtin_name("login"));
    assert!(Settings::is_builtin_name("LOGIN"));
    assert!(Settings::is_builtin_name(" Credit Card "));
    assert!(Settings::is_builtin_name("note"));
    assert!(!Settings::is_builtin_name("ssh keys"));
}

#[test]
fn generator_formats_produce_expected_shape() {
    let shape = |format, length| {
        generator::generate(Spec {
            format,
            length,
            ..Spec::default()
        })
    };
    assert_eq!(shape(Format::Password, 24).len(), 24);
    let hex = shape(Format::Hex, 64);
    assert!(
        hex.len() == 64
            && hex
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
    );
    let b64 = shape(Format::Base64Url, 43);
    assert!(
        b64.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    let alnum = shape(Format::Alphanumeric, 32);
    assert!(alnum.len() == 32 && alnum.chars().all(|c| c.is_ascii_alphanumeric()));
}

/// parse → plan → put → reopen, with duplicate detection on a second run.
#[test]
fn import_google_csv_into_the_store_is_idempotent() {
    use yoink_core::import::{self, ImportOptions};
    let t = scratch();
    let db = t.path().join("vault.db");
    let k = Key::generate();
    let s = Store::create(&db, &k).unwrap();
    let csv = "name,url,username,password,note\n\
github.com,https://github.com/login,vikram,hunter2,\n\
\"Bank, The\",https://bank.example/,v@example.com,\"p,w\"\"x\",\"two\nlines\"\n\
passkey.example,https://passkey.example/,,,\n";
    let opts = ImportOptions {
        tag: Some("google".into()),
        allow_duplicates: false,
    };
    let v = s.load_vault().unwrap();
    let report = import::plan_google_csv(&v, csv.as_bytes(), &opts).unwrap();
    assert_eq!((report.new_entries.len(), report.skipped_empty), (2, 1));
    for e in &report.new_entries {
        s.put(e).unwrap();
    }
    drop(s);
    let s = Store::open(&db, &k).unwrap();
    let v = s.load_vault().unwrap();
    let bank = v.entries.iter().find(|e| e.title == "Bank, The").unwrap();
    assert_eq!(bank.password, "p,w\"x");
    assert_eq!(bank.notes.as_deref(), Some("two\nlines"));
    assert_eq!(bank.tags, vec!["google"]);
    let again = import::plan_google_csv(&v, csv.as_bytes(), &opts).unwrap();
    assert_eq!((again.new_entries.len(), again.duplicates.len()), (0, 2));
}
