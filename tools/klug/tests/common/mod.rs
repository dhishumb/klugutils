//! The fixture klug's tests run against: a temp git repo whose products/
//! holds fake tenants (installers that write a fake binary and print their
//! version), a temp KLUG_HOME and a temp HOME. Nothing here calls
//! `security`, `codesign` or plyd (the probe is faked), creates a
//! certificate, or touches the real machine: the context is isolated from
//! klug's own environment, so the developer's XDG_* never point a product's
//! path at their real folders.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use klug::keychain::Deleted;
use klug::probe::{Collection, Job, Keyring, PlyRestart, PlyRestarted, Probe, Proc, Reset};
use klug::util::Result;
use klug::{Answers, Ctx, Waited, run};

static N: AtomicUsize = AtomicUsize::new(0);

pub type Items = Rc<RefCell<BTreeSet<(String, String)>>>;

/// What a test makes happen when klug acts (a restart, a reset, time
/// passing): it changes the fake's state.
pub type Hook = Rc<dyn Fn(&FakeState)>;

/// Ply's sessions: (name, windows_open).
pub type Sessions = Vec<(String, u64)>;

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
    /// launchd's jobs, by label (absent: not loaded).
    pub jobs: Rc<RefCell<BTreeMap<String, Job>>>,
    /// What each product answers its privacy question, by the program's
    /// file name (`tat`); absent: no answer.
    pub asks: Rc<RefCell<BTreeMap<String, String>>>,
    /// Every launchd, TCC, Settings and notification action, in order:
    /// `kickstart <label>`, `tccutil reset <service> <id>`, `open
    /// accessibility`, `notify <title>: <text>`, `load <plist>`, `unload
    /// <label>`.
    pub actions: Rc<RefCell<Vec<String>>>,
    /// What `tccutil reset` does (default: it resets).
    pub reset: Rc<RefCell<Option<Reset>>>,
    pub on_kick: Rc<RefCell<Option<Hook>>>,
    pub on_reset: Rc<RefCell<Option<Hook>>>,
    /// Called after each wait, with `slept` already counted.
    pub on_sleep: Rc<RefCell<Option<Hook>>>,
    /// Seconds klug waited (nothing really waits).
    pub slept: Rc<Cell<u64>>,
    /// `ply ls --json`: (session, windows_open); None: no answer.
    pub ply: Rc<RefCell<Option<Sessions>>>,
    /// When the Mac booted.
    pub boot: Rc<Cell<Option<i64>>>,
    /// Whether the account may use sudo now (None: can't tell).
    pub admin: Rc<Cell<Option<bool>>>,
    /// Linux: the default collection (None: unlocked, a healthy machine).
    pub collection: Rc<RefCell<Option<Collection>>>,
    /// The Login keyring's password; None: there is no Login keyring yet
    /// (the first unlock makes it with the password given).
    pub keyring_password: Rc<RefCell<Option<String>>>,
    /// Every `gnome-keyring-daemon --replace --unlock`, with the password
    /// it got (the fake keeps them to check what reached it).
    pub unlocks: Rc<RefCell<Vec<String>>>,
    /// How many times the keyring's state was read.
    pub keyring_reads: Rc<Cell<u32>>,
    /// gcr-prompter pids (a keyring dialog up).
    pub prompters: Rc<RefCell<Vec<u32>>>,
    /// The X sockets in /tmp/.X11-unix; None: unreadable.
    pub displays: Rc<RefCell<Option<Vec<u32>>>>,
    /// Each time klug ran itself again through the shim: its arguments.
    pub reruns: Rc<RefCell<Vec<Vec<String>>>>,
    /// The person pressed Enter: the next wait for a line gets one (the
    /// scripted answers share this flag).
    pub enter: Rc<Cell<bool>>,
    /// Called when klug registers an app with LaunchServices.
    pub on_register: Rc<RefCell<Option<Hook>>>,
    /// The processes above klug (default: none of them a plyd).
    pub ancestors: Rc<RefCell<Option<Vec<u32>>>>,
    /// Every Ply restart klug did.
    pub ply_restarts: Rc<RefCell<Vec<PlyRestart>>>,
    /// What the restart does instead of succeeding (the daemon didn't stop).
    pub ply_restart_error: Rc<RefCell<Option<String>>>,
    /// Whether the restart reopens a window.
    pub ply_relaunch: Rc<Cell<bool>>,
    pub on_ply_restart: Rc<RefCell<Option<Hook>>>,
    /// `ply store <verb>`'s answer, by verb; absent: no answer.
    pub ply_store: Rc<RefCell<BTreeMap<String, String>>>,
    pub on_ply_unlock: Rc<RefCell<Option<Hook>>>,
    /// The OS line (`os_version`).
    pub os_version: Rc<RefCell<Option<String>>>,
    /// Folders this user may not write in (else access(2) decides).
    pub not_writable: Rc<RefCell<BTreeSet<PathBuf>>>,
    /// What a rename refuses as on another disk (by its source).
    pub other_disk: Rc<RefCell<BTreeSet<PathBuf>>>,
    /// Processes that never go when asked to.
    pub stays: Rc<RefCell<BTreeSet<u32>>>,
    /// Programs (file names) whose questions really run, bounded as the
    /// real probe's are (a hung product).
    pub real_asks: Rc<RefCell<BTreeSet<String>>>,
}

impl FakeState {
    fn act(&self, a: String) {
        self.actions.borrow_mut().push(a);
    }

    fn hook(&self, h: &Rc<RefCell<Option<Hook>>>) {
        let f = h.borrow().clone();
        if let Some(f) = f {
            f(self);
        }
    }

    /// The product `name` answers `text`.
    pub fn answer(&self, name: &str, text: &str) {
        self.asks
            .borrow_mut()
            .insert(name.to_string(), text.to_string());
    }

    /// launchd's job `label` runs `pid` (None: loaded, not running).
    pub fn job(&self, label: &str, pid: Option<u32>) {
        self.jobs.borrow_mut().insert(
            label.to_string(),
            Job {
                running: pid.is_some(),
                pid,
            },
        );
    }

    /// The running processes: (pid, executable).
    pub fn procs(&self, ps: &[(u32, &Path)]) {
        *self.processes.borrow_mut() = Some(
            ps.iter()
                .map(|(pid, exe)| Proc {
                    pid: *pid,
                    started: 0,
                    exe: exe.display().to_string(),
                })
                .collect(),
        );
    }

    pub fn actions(&self) -> Vec<String> {
        self.actions.borrow().clone()
    }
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
    fn ask(&self, argv: &[String], _env: &[(String, String)]) -> Option<String> {
        let name = Path::new(argv.first()?).file_name()?.to_string_lossy();
        // `kludge server status` first, then `kludge`.
        let full = std::iter::once(name.to_string())
            .chain(argv[1..].iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        let asks = self.0.asks.borrow();
        asks.get(&full).or_else(|| asks.get(name.as_ref())).cloned()
    }
    fn launchd_job(&self, label: &str) -> Option<Job> {
        self.0.jobs.borrow().get(label).cloned()
    }
    fn kickstart(&self, label: &str) -> Result<()> {
        self.0.act(format!("kickstart {label}"));
        if !self.0.jobs.borrow().contains_key(label) {
            return Err(format!("no job {label} (fake)"));
        }
        self.0.hook(&self.0.on_kick);
        Ok(())
    }
    fn launchd_load(&self, plist: &Path) -> Result<()> {
        self.0.act(format!("load {}", plist.display()));
        Ok(())
    }
    fn launchd_unload(&self, label: &str) -> Result<()> {
        self.0.act(format!("unload {label}"));
        self.0.jobs.borrow_mut().remove(label);
        Ok(())
    }
    fn tcc_reset(&self, service: &str, id: &str) -> Reset {
        // As the real probe: a bare or empty identifier never reaches tccutil.
        if let Err(e) = klug::probe::tcc_reset_args(service, id) {
            self.0
                .act(format!("refused tccutil reset {service} {id:?}"));
            return Reset::Unchanged(e);
        }
        self.0.act(format!("tccutil reset {service} {id}"));
        let r = self.0.reset.borrow().clone().unwrap_or(Reset::Done);
        if r == Reset::Done {
            self.0.hook(&self.0.on_reset);
        }
        r
    }
    fn register_app(&self, app: &Path) -> Result<()> {
        self.0.act(format!("lsregister {}", app.display()));
        self.0.hook(&self.0.on_register);
        Ok(())
    }
    fn open_accessibility_settings(&self) -> Result<()> {
        self.0.act("open accessibility".to_string());
        Ok(())
    }
    fn notify(&self, title: &str, text: &str) -> Result<()> {
        self.0.act(format!("notify {title}: {text}"));
        Ok(())
    }
    fn ply_sessions(&self, _ply: &Path, _env: &[(String, String)]) -> Option<Vec<(String, u64)>> {
        self.0.ply.borrow().clone()
    }
    fn boot_time(&self) -> Option<i64> {
        self.0.boot.get()
    }
    fn admin_rights(&self) -> Option<bool> {
        self.0.admin.get()
    }
    fn sleep(&self, d: std::time::Duration) {
        self.0.slept.set(self.0.slept.get() + d.as_secs());
        self.0.hook(&self.0.on_sleep);
    }
    fn keyring(&self, _env: &[(String, String)]) -> Option<Keyring> {
        self.0.keyring_reads.set(self.0.keyring_reads.get() + 1);
        let collection = self
            .0
            .collection
            .borrow()
            .clone()
            .unwrap_or(Collection::Unlocked);
        let running = !matches!(collection, Collection::NotRunning { .. });
        Some(Keyring {
            collection,
            owner: running.then(|| (4242, "gnome-keyring-d".to_string())),
            daemons: if running { vec![4242] } else { Vec::new() },
            prompters: self.0.prompters.borrow().clone(),
        })
    }
    fn keyring_unlock(&self, password: &[u8], _env: &[(String, String)]) -> Result<String> {
        let pw = String::from_utf8(password.to_vec()).unwrap();
        self.0.unlocks.borrow_mut().push(pw.clone());
        let mut have = self.0.keyring_password.borrow_mut();
        let now = match have.as_deref() {
            None => {
                *have = Some(pw);
                Collection::Unlocked
            }
            Some(p) if p == pw => Collection::Unlocked,
            Some(_) => Collection::Locked,
        };
        *self.0.collection.borrow_mut() = Some(now);
        Ok("GNOME_KEYRING_CONTROL=/run/user/1000/keyring\n".to_string())
    }
    fn x_displays(&self) -> Option<Vec<u32>> {
        self.0.displays.borrow().clone()
    }
    fn rerun(&self, _shim: &Path, args: &[String], _env: &[(String, String)]) -> Result<i32> {
        self.0.reruns.borrow_mut().push(args.to_vec());
        Ok(0)
    }
    fn ancestors(&self) -> Option<Vec<u32>> {
        self.0.ancestors.borrow().clone()
    }
    fn ply_restart(&self, r: &PlyRestart) -> Result<PlyRestarted> {
        self.0.act(format!("ply restart {}", r.pid));
        self.0.ply_restarts.borrow_mut().push(r.clone());
        if let Some(e) = self.0.ply_restart_error.borrow().clone() {
            return Err(e);
        }
        self.0.hook(&self.0.on_ply_restart);
        Ok(PlyRestarted {
            windows: 1,
            relaunched: self.0.ply_relaunch.get(),
        })
    }
    fn ply_store(&self, _ply: &Path, verb: &str, _env: &[(String, String)]) -> Option<String> {
        self.0.act(format!("ply store {verb}"));
        if verb == "unlock" {
            self.0.hook(&self.0.on_ply_unlock);
        }
        self.0.ply_store.borrow().get(verb).cloned()
    }
    fn os_version(&self) -> Option<String> {
        self.0.os_version.borrow().clone()
    }
    fn ask_within(
        &self,
        argv: &[String],
        env: &[(String, String)],
        limit: std::time::Duration,
    ) -> Option<String> {
        let name = Path::new(argv.first()?).file_name()?.to_string_lossy();
        if self.0.real_asks.borrow().contains(name.as_ref()) {
            return klug::probe::System.ask_within(argv, env, limit);
        }
        self.ask(argv, env)
    }
    fn writable(&self, dir: &Path) -> bool {
        !self.0.not_writable.borrow().contains(dir) && klug::util::writable(dir)
    }
    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        self.0
            .act(format!("rename {} {}", from.display(), to.display()));
        if self.0.other_disk.borrow().contains(from) {
            return Err(klug::probe::OTHER_DISK.to_string());
        }
        klug::probe::rename_same_disk(from, to)
    }
    fn run_bounded(
        &self,
        argv: &[String],
        env: &[(String, String)],
        _limit: std::time::Duration,
    ) -> Option<String> {
        // `run [ERMINE_DIR=…] <program's name> <args>`
        let mut words: Vec<String> = env
            .iter()
            .filter(|(k, _)| k == "ERMINE_DIR")
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        words.extend(argv.iter().enumerate().map(|(i, a)| {
            if i == 0 {
                Path::new(a)
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                a.clone()
            }
        }));
        self.0.act(format!("run {}", words.join(" ")));
        Some(String::new())
    }
    fn wait_gone(&self, pids: &[u32], _limit: std::time::Duration) -> bool {
        self.0.act(format!("wait {pids:?}"));
        if pids.iter().any(|p| self.0.stays.borrow().contains(p)) {
            return false;
        }
        if let Some(ps) = self.0.processes.borrow_mut().as_mut() {
            ps.retain(|p| !pids.contains(&p.pid));
        }
        true
    }
    fn start(&self, prog: &Path, args: &[String], _env: &[(String, String)]) -> Result<()> {
        self.0
            .act(format!("start {} {}", prog.display(), args.join(" ")));
        Ok(())
    }
}

/// Scripted answers; past the end each one is Enter (an empty line). The
/// flag says whether a person is at the terminal (default not: with one,
/// a tenant with Keychain items would ask the real login keychain). The
/// third is [`FakeState::enter`]: a wait for a line gets one only when a
/// test pressed Enter, else returns at once and klug paces with the
/// probe's (counted) sleep.
#[derive(Clone, Default)]
pub struct Script(
    pub Rc<RefCell<VecDeque<String>>>,
    pub Rc<Cell<bool>>,
    pub Rc<Cell<bool>>,
);

impl Answers for Script {
    fn line(&self) -> Option<String> {
        Some(self.0.borrow_mut().pop_front().unwrap_or_default())
    }
    fn terminal(&self) -> bool {
        self.1.get()
    }
    fn line_within(&self, _d: std::time::Duration) -> Waited {
        if self.2.replace(false) {
            Waited::Line(String::new())
        } else {
            Waited::Unsupported
        }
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
        *fake.ancestors.borrow_mut() = Some(vec![1]);
        let answers = Script(Default::default(), Default::default(), fake.enter.clone());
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
            overrides: Default::default(),
            run: Default::default(),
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

    /// Whether a person is at the terminal. Only for manifests whose
    /// tenants keep no Keychain items (else the real keychain is asked).
    pub fn terminal(&self, on: bool) {
        self.answers.1.set(on);
    }

    /// Answers the closing check's restart question yes, as a script
    /// would (KLUG_RESTART=yes).
    pub fn set_restart_yes(&self) {
        self.ctx.set_override(klug::check::RESTART_ENV, "yes");
    }

    /// Queues answers to klug's next questions.
    pub fn answer(&self, lines: &[&str]) {
        self.answers
            .0
            .borrow_mut()
            .extend(lines.iter().map(|s| s.to_string()));
    }
}
