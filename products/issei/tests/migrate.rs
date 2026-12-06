//! `scripts/install.sh` and the old store folder, in a scratch HOME.
//! Moving the store out of `~/.config/issei` ended with klugutils tag
//! `last-migrate`: `--migrate` refuses at once, and every other mode
//! refuses, changing nothing, while the old folder is a real folder and
//! `~/.klugutils/data/issei` is missing. A symlinked old folder (a moved
//! store) and a migrated layout pass the check (`KLUG_GUARD_ONLY=1` stops
//! right after it, before any build).
//!
//! Every run is `KLUG_SCRATCH=1` (ad-hoc signing, no identity, nothing in
//! launchd) with HOME, KLUG_HOME, XDG_RUNTIME_DIR and PLY_STATE_DIR in a
//! temp dir, and the debug binary on `ISSEI_TEST_KEY`: a scratch folder's
//! Keychain account is `db-key-<hash>`, which a debug build answers with
//! the test key, so the Keychain is never touched.
//!
//! The "old" issei is a stand-in script that runs this build.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_issei");

const POINTER: &str = "issei: moving files from the old folder ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then come back to main.";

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
        let old_bin = bin_dir.join("issei");
        std::fs::write(
            &old_bin,
            format!(
                "#!/bin/sh\n# the issei installed before (a test's stand-in)\nexec '{BIN}' \"$@\"\n"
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
            "KLUG_GUARD_ONLY",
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

    /// `install.sh <args>` with this build as the new binary, plus
    /// `extra` variables.
    fn install(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
        let mut c = self.env(Command::new("bash"));
        c.arg(script).args(args).env("ISSEI_BIN", BIN);
        for (k, v) in extra {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    /// A story in the old folder, made by the old issei. This build
    /// always writes `data/issei`, so its folder is then renamed to where
    /// an issei from before the move kept it.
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
        if self.new_dir().exists() && !self.legacy().exists() {
            std::fs::create_dir_all(self.legacy().parent().unwrap()).unwrap();
            std::fs::rename(self.new_dir(), self.legacy()).unwrap();
        }
        assert!(self.legacy().join("issei.db").is_file());
        assert!(!self.new_dir().exists());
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

/// Every entry under `dir` (a file's bytes, a link's target, a folder's
/// name), sorted: what "nothing changed" is checked against.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let meta = std::fs::symlink_metadata(&p).unwrap();
            let bytes = if meta.file_type().is_symlink() {
                std::fs::read_link(&p)
                    .unwrap()
                    .into_os_string()
                    .into_encoded_bytes()
            } else if meta.is_dir() {
                stack.push(p.clone());
                Vec::new()
            } else {
                std::fs::read(&p).unwrap()
            };
            out.push((p, bytes));
        }
    }
    out.sort();
    out
}

/// The run refused with the pointer line and nothing under HOME changed.
fn assert_refused(s: &Scratch, before: &[(PathBuf, Vec<u8>)], out: &Output) {
    let text = all(out);
    assert!(!out.status.success(), "{text}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(POINTER),
        "{text}"
    );
    assert_eq!(snapshot(&s.home), before, "something changed: {text}");
    assert!(!s.new_dir().exists(), "data/issei was made: {text}");
    assert!(!s.bin_dir.join("issei.new").exists(), "{text}");
}

/// The run stopped at `KLUG_GUARD_ONLY=1` after the check passed.
fn assert_layout_ok(out: &Output) {
    let text = all(out);
    assert!(out.status.success(), "{text}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("issei: layout ok"),
        "{text}"
    );
}

#[test]
fn migrate_has_ended_and_refuses_with_the_pointer() {
    let s = Scratch::new();
    s.old_store_with_a_story();
    let before = snapshot(&s.home);
    let out = s.install(&["--migrate"], &[]);
    assert_refused(&s, &before, &out);
    assert!(s.legacy().join("issei.db").is_file());
}

#[test]
fn migrate_refuses_on_a_migrated_layout_too() {
    let s = Scratch::new();
    std::fs::create_dir_all(s.new_dir()).unwrap();
    let before = snapshot(&s.home);
    // Whatever the order: a later --upgrade does not undo the refusal.
    for args in [
        &["--migrate"][..],
        &["--migrate", "--upgrade"][..],
        &["--upgrade", "--migrate"][..],
    ] {
        let out = s.install(args, &[]);
        let text = all(&out);
        assert!(!out.status.success(), "{args:?}: {text}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(POINTER),
            "{args:?}: {text}"
        );
        assert_eq!(snapshot(&s.home), before, "{args:?}: {text}");
    }
}

#[test]
fn an_old_folder_never_moved_stops_every_install_mode() {
    let s = Scratch::new();
    s.old_store_with_a_story();
    let before = snapshot(&s.home);
    for args in [&[][..], &["--upgrade"][..], &["--full"][..]] {
        let out = s.install(args, &[]);
        assert_refused(&s, &before, &out);
        assert!(s.legacy().join("issei.db").is_file());
    }
}

#[test]
fn issei_home_set_skips_the_old_folder_check() {
    let s = Scratch::new();
    s.old_store_with_a_story();
    let elsewhere = s.home.join("elsewhere");
    let out = s.install(
        &["--upgrade"],
        &[
            ("ISSEI_HOME", elsewhere.to_str().unwrap()),
            ("KLUG_GUARD_ONLY", "1"),
        ],
    );
    assert_layout_ok(&out);
}

#[test]
fn a_symlinked_old_folder_passes() {
    let s = Scratch::new();
    std::fs::create_dir_all(s.new_dir()).unwrap();
    std::fs::create_dir_all(s.legacy().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(s.new_dir(), s.legacy()).unwrap();
    for args in [&[][..], &["--upgrade"][..]] {
        assert_layout_ok(&s.install(args, &[("KLUG_GUARD_ONLY", "1")]));
    }
    assert!(!s.bin_dir.join("issei.new").exists());
}

#[test]
fn a_migrated_layout_passes() {
    let s = Scratch::new();
    std::fs::create_dir_all(s.new_dir()).unwrap();
    for args in [&[][..], &["--upgrade"][..]] {
        assert_layout_ok(&s.install(args, &[("KLUG_GUARD_ONLY", "1")]));
    }
    assert!(!s.legacy().exists());
    assert!(!s.bin_dir.join("issei.new").exists());
}

#[test]
fn a_scratch_install_refuses_the_real_home() {
    // KLUG_SCRATCH=1 with HOME at the passwd database's home stops at
    // once: nothing is built, signed or installed (`--help`-cheap). The
    // real home is only compared, never written: ISSEI_BIN is a path
    // that does not exist, so even a broken guard could install nothing.
    let s = Scratch::new();
    let real = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap()
        .dir;
    let mut c = s.env(Command::new("bash"));
    c.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"))
        .arg("--upgrade")
        .env("HOME", &real)
        .env("PREFIX", s.home.join(".local"))
        .env("ISSEI_BIN", s.home.join("no-such-issei"));
    let out = c.output().unwrap();
    let text = all(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("needs a scratch HOME"), "{text}");
}
