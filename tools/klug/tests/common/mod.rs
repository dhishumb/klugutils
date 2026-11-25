//! The fixture klug's tests run against: a temp git repo whose products/
//! holds fake tenants (installers that write a fake binary and print their
//! version), a temp KLUG_HOME and a temp HOME. Nothing here calls
//! `security`, `codesign` or plyd (the probe is faked), creates a
//! certificate, or touches the real machine: the context is isolated from
//! klug's own environment, so the developer's XDG_* never point a product's
//! path at their real folders.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use klug::keychain::Deleted;
use klug::probe::{Probe, Proc};
use klug::util::Result;
use klug::{Answers, Ctx, run};

static N: AtomicUsize = AtomicUsize::new(0);

pub type Items = Rc<RefCell<BTreeSet<(String, String)>>>;

/// What the fake keychain, signer and plyd hold; shared with the test.
#[derive(Clone, Default)]
pub struct FakeState {
    pub items: Items,
    /// Code-signing identities: (name, valid).
    pub identities: Rc<RefCell<Vec<(String, bool)>>>,
    pub created: Rc<RefCell<Vec<String>>>,
    pub deleted: Rc<RefCell<Vec<String>>>,
    /// What every binary is signed with (default `fake-codesign`).
    pub signer: Rc<RefCell<String>>,
    /// plyd's answer to "any shell from before the migrate?".
    pub ply_shells: Rc<Cell<Option<bool>>>,
    /// What plyd was asked: (the ply binary, --before).
    pub ply_asked: Rc<RefCell<Vec<(PathBuf, i64)>>>,
    /// The running processes (`ps`); None: they can't be listed.
    pub processes: Rc<RefCell<Option<Vec<Proc>>>>,
    /// Deletes macOS refuses (it would ask): an identity's name, or
    /// `service account`.
    pub refuse: Rc<RefCell<BTreeSet<String>>>,
    /// Every Keychain delete asked for, in order.
    pub delete_calls: Rc<RefCell<Vec<String>>>,
}

/// A fake Keychain, code signer and plyd.
struct Fake(FakeState);

impl Probe for Fake {
    fn keychain_item_exists(&self, service: &str, account: &str) -> Result<bool> {
        Ok(self
            .0
            .items
            .borrow()
            .contains(&(service.to_string(), account.to_string())))
    }
    fn signature(&self, _path: &Path) -> Option<String> {
        Some(self.0.signer.borrow().clone())
    }
    fn identities(&self) -> Result<Vec<(String, bool)>> {
        Ok(self.0.identities.borrow().clone())
    }
    fn create_identity(&self, name: &str, script: &Path) -> Result<()> {
        assert!(script.ends_with("tools/klug/scripts/identity-create.sh"));
        self.0.created.borrow_mut().push(name.to_string());
        self.0
            .identities
            .borrow_mut()
            .push((name.to_string(), true));
        Ok(())
    }
    fn delete_identity(&self, name: &str) -> Deleted {
        self.0.delete_calls.borrow_mut().push(name.to_string());
        if self.0.refuse.borrow().contains(name) {
            return Deleted::Refused("macOS wanted to ask (fake)".to_string());
        }
        self.0.deleted.borrow_mut().push(name.to_string());
        self.0.identities.borrow_mut().retain(|(n, _)| n != name);
        Deleted::Done
    }
    fn scratch_items(&self, services: &[String]) -> Result<Vec<(String, String)>> {
        Ok(klug::keychain::scratch_only(
            self.0
                .items
                .borrow()
                .iter()
                .filter(|(s, _)| services.contains(s))
                .cloned()
                .collect(),
        ))
    }
    fn delete_item(&self, service: &str, account: &str) -> Deleted {
        let key = format!("{service} {account}");
        self.0.delete_calls.borrow_mut().push(key.clone());
        if !klug::keychain::is_scratch_account(account) {
            return Deleted::Failed("not a scratch account".to_string());
        }
        if self.0.refuse.borrow().contains(&key) {
            return Deleted::Refused("macOS wanted to ask (fake)".to_string());
        }
        self.0
            .items
            .borrow_mut()
            .remove(&(service.to_string(), account.to_string()));
        Deleted::Done
    }
    fn processes(&self) -> Option<Vec<Proc>> {
        self.0.processes.borrow().clone()
    }
    fn ply_shells_before(
        &self,
        ply: &Path,
        before: i64,
        _env: &[(String, String)],
    ) -> Option<bool> {
        self.0
            .ply_asked
            .borrow_mut()
            .push((ply.to_path_buf(), before));
        self.0.ply_shells.get()
    }
}

/// Scripted answers; past the end each one is Enter (an empty line).
#[derive(Clone, Default)]
pub struct Script(pub Rc<RefCell<VecDeque<String>>>);

impl Answers for Script {
    fn line(&self) -> Option<String> {
        Some(self.0.borrow_mut().pop_front().unwrap_or_default())
    }
}

/// The fake installer: builds into target/, installs $HOME/bin/<name>
/// printing the version in VERSION, notes that it ran. FAKE_FAIL=<name>
/// makes it fail; FAKE_WAIT=<name> makes it ask to wait (exit 75).
pub const INSTALLER: &str = r#"#!/bin/sh
set -e
name=$(basename "$(pwd)")
v=$(cat VERSION)
echo "fake installer: $name $v $*"
if [ "${FAKE_FAIL:-}" = "$name" ]; then echo "failing on purpose" >&2; exit 3; fi
if [ "${FAKE_WAIT:-}" = "$name" ]; then echo "waiting on purpose" >&2; exit 75; fi
mkdir -p target/release "$HOME/bin"
echo built > "target/release/$name"
printf '#!/bin/sh\necho "%s %s"\n' "$name" "$v" > "$HOME/bin/$name"
chmod +x "$HOME/bin/$name"
echo "$*" >> "$HOME/ran-$name"
"#;

pub const MANIFEST: &str = r#"[klug]
order = ["a", "b", "c"]
# Never the real /Applications, even though it is writable here.
app_dirs = ["~/Applications"]

[tenant.a]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/a"]
version = ["~/bin/a", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
keychain = [["dev.test.a", "db-key"]]
agents = ["dev.test.a"]
sockets = ["~/a.sock"]
config = ["~/.a/config.toml", "~/.a"]
apps = ["~/Applications/A.app"]

[tenant.b]
upstream = "none"
tag = "v2.0.0"
binaries = ["~/bin/b"]
version = ["~/bin/b", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]

[tenant.c]
upstream = "none"
tag = "v1.0.0"
binaries = ["~/bin/c"]
version = ["~/bin/c", "--version"]
install = ["scripts/install.sh"]
upgrade = ["scripts/install.sh", "--upgrade"]
requires = { a = ">=1.0.0" }
"#;

pub struct Fixture {
    pub root: PathBuf,
    pub ctx: Ctx,
    /// The fake Keychain's items.
    pub keychain: Items,
    /// The fake keychain's identities, signer and plyd.
    pub fake: FakeState,
    /// Answers klug's questions get.
    pub answers: Script,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn git_in(dir: &Path, home: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(git_env(home))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A git that reads no user config and has an identity.
pub fn git_env(home: &Path) -> Vec<(String, String)> {
    [
        ("HOME", home.to_str().unwrap()),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "klug test"),
        ("GIT_AUTHOR_EMAIL", "klug@test.invalid"),
        ("GIT_COMMITTER_NAME", "klug test"),
        ("GIT_COMMITTER_EMAIL", "klug@test.invalid"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn executable(path: &Path, text: &str) {
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Fixture {
    pub fn new() -> Fixture {
        Self::with(MANIFEST, &[("a", "1.0.0"), ("b", "2.0.0"), ("c", "1.0.0")])
    }

    pub fn with(manifest: &str, tenants: &[(&str, &str)]) -> Fixture {
        Self::with_installer(manifest, tenants, INSTALLER)
    }

    pub fn with_installer(manifest: &str, tenants: &[(&str, &str)], installer: &str) -> Fixture {
        // Short: a socket path must fit in 104 bytes.
        let root = std::env::temp_dir().join(format!(
            "klugt-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let home = root.join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        write(&repo.join("klug.toml"), manifest);
        for (t, v) in tenants {
            let dir = repo.join("products").join(t);
            executable(&dir.join("scripts/install.sh"), installer);
            write(&dir.join("VERSION"), v);
            write(&dir.join(".gitignore"), "/target\n");
        }
        git_in(&repo, &home, &["init", "-q", "-b", "main"]);
        git_in(&repo, &home, &["add", "-A"]);
        git_in(&repo, &home, &["commit", "-q", "-m", "fixture"]);
        let mut env = git_env(&home);
        // Nothing here starts Ply, but keep any Ply runtime in the scratch dir.
        env.push((
            "XDG_RUNTIME_DIR".into(),
            root.join("run").display().to_string(),
        ));
        env.push((
            "PLY_STATE_DIR".into(),
            root.join("ply").display().to_string(),
        ));
        let klug_home = root.join("klughome");
        // A scratch run passes its root to the installers, as the e2e does.
        env.push(("KLUG_HOME".into(), klug_home.display().to_string()));
        let fake = FakeState::default();
        *fake.signer.borrow_mut() = "fake-codesign".to_string();
        *fake.processes.borrow_mut() = Some(Vec::new());
        let answers = Script::default();
        let ctx = Ctx {
            repo,
            home,
            klug_home,
            env,
            probe: Box::new(Fake(fake.clone())),
            echo: false,
            os: "macos".to_string(),
            isolated: true,
            answers: Box::new(answers.clone()),
        };
        Fixture {
            root,
            ctx,
            keychain: fake.items.clone(),
            fake,
            answers,
        }
    }

    pub fn klug(&self, args: &[&str]) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut out = Vec::new();
        let code = run(&args, &self.ctx, &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    pub fn ok(&self, args: &[&str]) -> String {
        let (code, out) = self.klug(args);
        assert_eq!(code, 0, "klug {args:?} exited {code}:\n{out}");
        out
    }

    pub fn set_env(&mut self, k: &str, v: &str) {
        self.ctx.env.push((k.to_string(), v.to_string()));
    }

    pub fn clear_env(&mut self, k: &str) {
        self.ctx.env.retain(|(key, _)| key != k);
    }

    pub fn home(&self) -> &Path {
        &self.ctx.home
    }

    pub fn product(&self, t: &str) -> PathBuf {
        self.ctx.repo.join("products").join(t)
    }

    /// Installs a binary as another session would: not through klug.
    pub fn outside(&self, t: &str, version: &str) {
        executable(
            &self.home().join("bin").join(t),
            &format!("#!/bin/sh\n# outside klug\necho \"{t} {version}\"\n"),
        );
    }

    pub fn commit(&self, msg: &str) {
        git_in(&self.ctx.repo, self.home(), &["add", "-A"]);
        git_in(&self.ctx.repo, self.home(), &["commit", "-q", "-m", msg]);
    }

    pub fn manifest(&self, text: &str) {
        write(&self.ctx.repo.join("klug.toml"), text);
    }

    pub fn ran(&self, t: &str) -> bool {
        self.home().join(format!("ran-{t}")).exists()
    }

    pub fn status(&self) -> Vec<serde_json::Value> {
        serde_json::from_str(&self.ok(&["status", "--json"])).unwrap()
    }

    pub fn state(&self, t: &str) -> (String, Option<bool>) {
        let rows = self.status();
        let r = rows.iter().find(|r| r["tenant"] == t).unwrap();
        (
            r["state"].as_str().unwrap().to_string(),
            r["changed"].as_bool(),
        )
    }

    /// The tenants `klug plan` would install, in order.
    pub fn planned(&self, args: &[&str]) -> Vec<String> {
        let mut a = vec!["plan"];
        a.extend_from_slice(args);
        self.ok(&a)
            .lines()
            .filter_map(|l| {
                let l = l.trim_start();
                let (n, rest) = l.split_once(". ")?;
                n.parse::<usize>().ok()?;
                Some(rest.split_whitespace().next()?.to_string())
            })
            .collect()
    }

    /// Queues answers to klug's next questions.
    pub fn answer(&self, lines: &[&str]) {
        self.answers
            .0
            .borrow_mut()
            .extend(lines.iter().map(|s| s.to_string()));
    }
}
