//! `scripts/install.sh --migrate` end to end in a scratch HOME
//! (docs/plans/klug-migrate.md, wave 2): the store made where issei
//! kept it before klugutils (`~/.config/issei`), then moved to
//! `~/.klugutils/data/issei` by the installer and read from there; an
//! injected failure after the rename or after the install leaves the old
//! folder and the old binary in place.
//!
//! Every run is `KLUG_SCRATCH=1` (ad-hoc signing, no identity, nothing in
//! launchd) with HOME, KLUG_HOME, XDG_RUNTIME_DIR and PLY_STATE_DIR in a
//! temp dir, and the debug binary on `ISSEI_TEST_KEY`: a scratch folder's
//! Keychain account is `db-key-<hash>`, which a debug build answers with
//! the test key, so the Keychain is never touched (checked at the end).
//!
//! The "old" issei is a stand-in script that runs a binary: this build by
//! default, or `ISSEI_MIGRATE_OLD_BIN` (for instance a 3.2.1 debug build)
//! to make the old store with the previous release's code.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_issei");

struct Scratch {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    klug: PathBuf,
    run: PathBuf,
    ply: PathBuf,
    bin_dir: PathBuf,
    old_bin: PathBuf,
}

impl Scratch {
    /// A scratch HOME with the "old" issei installed in `~/.local/bin`.
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        let bin_dir = home.join(".local").join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let old_real = std::env::var_os("ISSEI_MIGRATE_OLD_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(BIN));
        let old_bin = bin_dir.join("issei");
        std::fs::write(
            &old_bin,
            format!(
                "#!/bin/sh\n# the issei installed before --migrate (a test's stand-in)\nexec '{}' \"$@\"\n",
                old_real.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&old_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            klug: home.join(".klugutils"),
            run: root.join("run"),
            ply: root.join("ply-state"),
            _tmp: tmp,
            home,
            bin_dir,
            old_bin,
        }
    }

    fn legacy(&self) -> PathBuf {
        self.home.join(".config").join("issei")
    }

    fn new_dir(&self) -> PathBuf {
        self.klug.join("data").join("issei")
    }

    /// `cmd` with the scratch environment and nothing of the caller's
    /// that could point issei elsewhere.
    fn env(&self, mut cmd: Command) -> Command {
        let key = std::env::var("ISSEI_TEST_KEY")
            .expect("ISSEI_TEST_KEY is set for cargo (.cargo/config.toml)");
        cmd.env("HOME", &self.home)
            .env("KLUG_HOME", &self.klug)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("PLY_STATE_DIR", &self.ply)
            .env("KLUG_SCRATCH", "1")
            .env("PREFIX", self.home.join(".local"))
            .env("ISSEI_TEST_KEY", key)
            .env("ISSEI_KLUDGE_COMMAND", "issei-no-kludge-under-cargo");
        for var in [
            "ISSEI_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "BIN_DIR",
            "ISSEI_BIN",
            "SIGN_IDENTITY",
            "ISSEI_CODESIGN_CERT",
            "ISSEI_SKIP_CODESIGN",
            "ISSEI_INSTALL_POSTCHECK",
            "ISSEI_INSTALL_FAIL_POSTCHECK",
            "KLUG_MIGRATE_FAIL_AFTER",
            "SKIP_BUILD",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// The issei at `bin` with the scratch environment.
    fn issei(&self, bin: &Path, args: &[&str]) -> Output {
        let mut c = self.env(Command::new(bin));
        c.args(args);
        c.output().unwrap()
    }

    /// `install.sh --migrate` with this build as the new binary, plus
    /// `extra` variables.
    fn migrate(&self, extra: &[(&str, &str)]) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
        let mut c = self.env(Command::new("bash"));
        c.arg(script).arg("--migrate").env("ISSEI_BIN", BIN);
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    /// A story in the old folder, made by the old issei.
    fn old_store_with_a_story(&self) {
        let text = self.home.join("story.txt");
        std::fs::write(
            &text,
            "Move the store to klugutils\n\nIt should open from data/issei.\n",
        )
        .unwrap();
        let out = self.issei(
            &self.old_bin,
            &[
                "story",
                "add",
                "MIG-1",
                "--from-file",
                text.to_str().unwrap(),
            ],
        );
        assert!(out.status.success(), "story add: {}", all(&out));
        assert!(self.legacy().join("issei.db").is_file());
        assert!(!self.new_dir().exists());
    }

    /// The story, read by the issei at `bin`.
    fn story_via(&self, bin: &Path) -> String {
        let out = self.issei(bin, &["story", "show", "MIG-1"]);
        assert!(out.status.success(), "story show: {}", all(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Where the issei at `bin` says the store is, and its accounts.
    fn where_via(&self, bin: &Path) -> serde_json::Value {
        let out = self.issei(bin, &["store", "where", "--json"]);
        assert!(out.status.success(), "store where: {}", all(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// No Keychain item was made for any account this scratch run used
    /// (the test key answered them all). Never asks about `db-key`.
    fn no_keychain_items(&self, accounts: &[String]) {
        if !cfg!(target_os = "macos") {
            return;
        }
        for a in accounts {
            assert!(
                a.starts_with("db-key-"),
                "a scratch run used the account {a:?}"
            );
            let out = Command::new("security")
                .args(["find-generic-password", "-s", "dev.dhishumb.issei", "-a"])
                .arg(a)
                .output()
                .unwrap();
            assert!(
                !out.status.success(),
                "a Keychain item {a} was made by a scratch run"
            );
        }
    }
}

fn all(out: &Output) -> String {
    format!(
        "exit {:?}\n--- stdout\n{}\n--- stderr\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn accounts(w: &serde_json::Value) -> Vec<String> {
    ["account", "legacy_account", "new_account"]
        .iter()
        .filter_map(|k| w[k].as_str().map(String::from))
        .collect()
}

#[test]
fn migrate_moves_the_store_and_the_story_reads_from_data_issei() {
    let s = Scratch::new();
    s.old_store_with_a_story();
    // This build says where (3.2.1 has no `store where`); the old
    // folder is the root while data/issei does not exist.
    let before = s.where_via(Path::new(BIN));
    assert_eq!(before["root"], serde_json::json!(s.legacy()), "{before}");
    let old_script = std::fs::read(&s.old_bin).unwrap();

    let out = s.migrate(&[]);
    assert!(out.status.success(), "--migrate: {}", all(&out));
    let text = all(&out);
    assert!(text.contains("moved "), "{text}");
    assert!(text.contains("the store opens from"), "{text}");

    // The folder moved whole, by rename.
    assert!(!s.legacy().exists(), "the old folder is still there");
    assert!(s.new_dir().join("issei.db").is_file());
    // The installed issei is the new build; the old one is issei.prev.
    let installed = s.bin_dir.join("issei");
    assert_ne!(std::fs::read(&installed).unwrap(), old_script);
    assert_eq!(
        std::fs::read(s.bin_dir.join("issei.prev")).unwrap(),
        old_script
    );
    // The story is read from data/issei.
    let story = s.story_via(&installed);
    assert!(story.contains("Move the store to klugutils"), "{story}");
    let after = s.where_via(&installed);
    assert_eq!(after["root"], serde_json::json!(s.new_dir()), "{after}");
    assert_eq!(after["migrated"], true);

    // Again: nothing moves, it installs as --upgrade does.
    let again = s.migrate(&[]);
    assert!(again.status.success(), "--migrate again: {}", all(&again));
    assert!(all(&again).contains("already moved"), "{}", all(&again));
    assert!(!s.legacy().exists());
    let story = s.story_via(&installed);
    assert!(story.contains("Move the store to klugutils"), "{story}");

    let mut seen = accounts(&before);
    seen.extend(accounts(&after));
    s.no_keychain_items(&seen);
}

/// The old folder and the old binary are as they were, and the old
/// issei still reads the story there.
fn assert_rolled_back(s: &Scratch, old_script: &[u8], out: &Output, why: &str) {
    assert!(
        !out.status.success(),
        "--migrate failing on {why} passed: {}",
        all(out)
    );
    let text = all(out);
    assert!(text.contains(why), "{text}");
    assert!(text.contains("is back in"), "{text}");
    assert!(s.legacy().join("issei.db").is_file(), "{text}");
    assert!(!s.new_dir().exists(), "data/issei is left behind: {text}");
    assert_eq!(
        std::fs::read(s.bin_dir.join("issei")).unwrap(),
        old_script,
        "the old binary is not back"
    );
    let story = s.story_via(&s.old_bin);
    assert!(story.contains("Move the store to klugutils"), "{story}");
}

#[test]
fn a_failure_after_the_rename_puts_the_folder_back() {
    let s = Scratch::new();
    s.old_store_with_a_story();
    let old_script = std::fs::read(&s.old_bin).unwrap();
    let out = s.migrate(&[("KLUG_MIGRATE_FAIL_AFTER", "rename")]);
    assert_rolled_back(&s, &old_script, &out, "KLUG_MIGRATE_FAIL_AFTER=rename");
    assert!(
        !s.bin_dir.join("issei.new").exists(),
        "the staged build is left behind"
    );
    // A second run, without the failure, finishes.
    let out = s.migrate(&[]);
    assert!(
        out.status.success(),
        "--migrate after a failure: {}",
        all(&out)
    );
    assert!(!s.legacy().exists());
    let story = s.story_via(&s.bin_dir.join("issei"));
    assert!(story.contains("Move the store to klugutils"), "{story}");
    s.no_keychain_items(&accounts(&s.where_via(&s.bin_dir.join("issei"))));
}

#[test]
fn a_failure_after_the_install_restores_the_folder_and_the_binary() {
    let s = Scratch::new();
    s.old_store_with_a_story();
    let old_script = std::fs::read(&s.old_bin).unwrap();
    let out = s.migrate(&[("KLUG_MIGRATE_FAIL_AFTER", "install")]);
    assert_rolled_back(&s, &old_script, &out, "KLUG_MIGRATE_FAIL_AFTER=install");
    // The new build is kept aside, not installed.
    assert!(s.bin_dir.join("issei.new").is_file());
    s.no_keychain_items(&accounts(&s.where_via(Path::new(BIN))));
}

#[test]
fn a_failed_post_check_after_the_move_puts_both_back() {
    // The installer's own post-check hook: the new build's check after
    // the swap fails, the previous binary goes back, then the folder.
    let s = Scratch::new();
    s.old_store_with_a_story();
    let old_script = std::fs::read(&s.old_bin).unwrap();
    let out = s.migrate(&[
        ("ISSEI_INSTALL_POSTCHECK", "list --json"),
        ("ISSEI_INSTALL_FAIL_POSTCHECK", "1"),
    ]);
    assert_rolled_back(
        &s,
        &old_script,
        &out,
        "the new issei did not open the store in",
    );
    assert!(s.bin_dir.join("issei.new").is_file());
}

#[test]
fn a_store_whose_key_is_under_a_hash_is_not_moved() {
    // Without KLUG_SCRATCH the rule is the real one: a store in a
    // scratch HOME is filed under db-key-<hash> (its folder is not the
    // passwd database's home), like one under $XDG_CONFIG_HOME, and is
    // refused before anything is signed, staged or moved.
    // ISSEI_SKIP_CODESIGN keeps any identity out of it regardless.
    let s = Scratch::new();
    s.old_store_with_a_story();
    let old_script = std::fs::read(&s.old_bin).unwrap();
    let mut c = s.env(Command::new("bash"));
    c.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"))
        .arg("--migrate")
        .env("ISSEI_BIN", BIN)
        .env("ISSEI_SKIP_CODESIGN", "1")
        .env_remove("KLUG_SCRATCH");
    let out = c.output().unwrap();
    let text = all(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("refusing to move"), "{text}");
    assert!(text.contains("db-key-"), "{text}");
    assert!(s.legacy().join("issei.db").is_file());
    assert!(!s.new_dir().exists());
    assert_eq!(std::fs::read(s.bin_dir.join("issei")).unwrap(), old_script);
    assert!(!s.bin_dir.join("issei.new").exists());
}

#[test]
fn a_scratch_install_refuses_the_real_home() {
    // KLUG_SCRATCH=1 with HOME at the passwd database's home stops at
    // once: nothing is built, signed or moved (`--help`-cheap). The
    // real home is only compared, never written: ISSEI_BIN is a path
    // that does not exist, so even a broken guard could install nothing.
    let s = Scratch::new();
    let real = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap()
        .dir;
    let mut c = s.env(Command::new("bash"));
    c.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"))
        .arg("--migrate")
        .env("HOME", &real)
        .env("PREFIX", s.home.join(".local"))
        .env("ISSEI_BIN", s.home.join("no-such-issei"));
    let out = c.output().unwrap();
    let text = all(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("needs a scratch HOME"), "{text}");
}
