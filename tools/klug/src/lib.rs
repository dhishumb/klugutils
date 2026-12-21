//! klug: installs the klugutils tenants through their own installers, keeps
//! a registry of what this machine has, and proves with snapshot/verify that
//! nothing visible changed. See docs/PLAN.md and docs/klug-phase2.md.

pub mod admin;
pub mod backups;
pub mod check;
pub mod check_running;
pub mod cleanup;
pub mod doctor;
pub mod grant;
pub mod identity;
pub mod install;
pub mod keychain;
pub mod keyring;
pub mod layout;
pub mod live;
pub mod manifest;
pub mod migrate;
pub mod plan;
pub mod plyrestart;
pub mod precheck;
pub mod privacy;
pub mod probe;
pub mod registry;
pub mod report;
pub mod setup;
pub mod snapshot;
pub mod summary;
pub mod sync;
pub mod update;
pub mod util;

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use manifest::Manifest;
use registry::Registry;
use util::{Result, timestamp};
use zeroize::Zeroizing;

/// Where klug works and what it may touch.
pub struct Ctx {
    /// The klugutils checkout (klug.toml, products/).
    pub repo: PathBuf,
    /// The user's home: `~/` in klug.toml.
    pub home: PathBuf,
    /// The registry, logs and snapshots (`KLUG_HOME`, default ~/.klugutils).
    pub klug_home: PathBuf,
    /// Set in every child process, over klug's own environment (tests).
    pub env: Vec<(String, String)>,
    pub probe: Box<dyn probe::Probe>,
    /// Show installer output on the terminal as well as in the log.
    pub echo: bool,
    /// `macos` or `linux`.
    pub os: String,
    /// Only `env` is read, never klug's own environment (tests: the
    /// developer's XDG_* must not point a path at their real folders).
    pub isolated: bool,
    /// Where answers to klug's questions come from (stdin; scripted in tests).
    pub answers: Box<dyn Answers>,
    /// Variables this run set for itself, over `env` and klug's own
    /// environment (setup's DISPLAY when the inherited one names no X
    /// server). Seen by [`Ctx::var`] and every child.
    pub overrides: std::cell::RefCell<Vec<(String, String)>>,
    /// What this run did, for its ending ([`summary`]); reset by [`run`].
    pub run: std::cell::RefCell<summary::Summary>,
}

/// A source of answers, one line each.
pub trait Answers {
    /// The next line without its newline; None at the end of input.
    fn line(&self) -> Option<String>;

    /// Whether a person is there to answer (stdin is a terminal). klug
    /// asks for a password only then.
    fn terminal(&self) -> bool {
        false
    }

    /// The next line, not echoed; wiped when dropped.
    fn secret(&self) -> Option<Zeroizing<String>> {
        self.line().map(Zeroizing::new)
    }

    /// Waits up to `d` for a line at the terminal (`klug privacy fix`'s
    /// "press Enter once it is switched on"). [`Waited::Unsupported`] at
    /// once when there is nothing to wait on (no terminal, the end of
    /// input, scripted answers): the caller then paces itself.
    fn line_within(&self, _d: std::time::Duration) -> Waited {
        Waited::Unsupported
    }
}

/// What came of [`Answers::line_within`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waited {
    /// A line (Enter) came.
    Line(String),
    /// The time ran out with no line.
    TimedOut,
    /// Nothing to wait on; returned at once.
    Unsupported,
}

/// The terminal.
pub struct Stdin;

impl Answers for Stdin {
    fn line(&self) -> Option<String> {
        let mut s = String::new();
        match std::io::stdin().read_line(&mut s) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(s.trim_end_matches(['\n', '\r']).to_string()),
        }
    }

    fn terminal(&self) -> bool {
        // SAFETY: isatty on a file descriptor.
        unsafe { libc::isatty(0) == 1 }
    }

    fn line_within(&self, d: std::time::Duration) -> Waited {
        if !self.terminal() {
            return Waited::Unsupported;
        }
        let mut fd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = i32::try_from(d.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: one valid pollfd, alive for the call.
        match unsafe { libc::poll(&mut fd, 1, ms) } {
            0 => Waited::TimedOut,
            n if n < 0 => Waited::Unsupported,
            _ => match self.line() {
                Some(l) => Waited::Line(l),
                None => Waited::Unsupported,
            },
        }
    }

    fn secret(&self) -> Option<Zeroizing<String>> {
        // Echo off (the Enter still echoes: ECHONL), restored after the line.
        // SAFETY: termios calls on fd 0 with a zeroed, then filled, struct.
        let saved = unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) == 0 {
                let old = t;
                t.c_lflag = (t.c_lflag & !libc::ECHO) | libc::ECHONL;
                libc::tcsetattr(0, libc::TCSANOW, &t);
                Some(old)
            } else {
                None
            }
        };
        let mut s = Zeroizing::new(String::new());
        let read = std::io::stdin().read_line(&mut s);
        if let Some(old) = saved {
            // SAFETY: restores the settings read above.
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
        }
        match read {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                while s.ends_with(['\n', '\r']) {
                    s.pop();
                }
                Some(s)
            }
        }
    }
}

impl Ctx {
    /// A variable from `env`, else (unless isolated) from klug's environment.
    pub fn var(&self, key: &str) -> Option<String> {
        if let Some((_, v)) = self.overrides.borrow().iter().rev().find(|(k, _)| k == key) {
            return Some(v.clone());
        }
        self.env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| {
                if self.isolated {
                    None
                } else {
                    std::env::var(key).ok()
                }
            })
    }

    /// Asks `question` and returns the trimmed answer; None at the end of
    /// input.
    pub fn ask(&self, out: &mut dyn Write, question: &str) -> Option<String> {
        let _ = write!(out, "{question}");
        let _ = out.flush();
        let a = self.answers.line();
        if a.is_none() {
            let _ = writeln!(out);
        }
        a.map(|s| s.trim().to_string())
    }

    /// Asks for a secret (not echoed); None at the end of input. The
    /// answer is never written anywhere.
    pub fn ask_secret(&self, out: &mut dyn Write, question: &str) -> Option<Zeroizing<String>> {
        let _ = write!(out, "{question}");
        let _ = out.flush();
        let a = self.answers.secret();
        if a.is_none() {
            let _ = writeln!(out);
        }
        a
    }

    /// A y/N question: only `y` or `yes` is a yes.
    pub fn confirm(&self, out: &mut dyn Write, question: &str) -> bool {
        matches!(
            self.ask(out, &format!("{question} [y/N] "))
                .map(|a| a.to_ascii_lowercase())
                .as_deref(),
            Some("y" | "yes")
        )
    }

    pub fn child_env(&self, cmd: &mut Command) {
        for (k, v) in self.env.iter().chain(self.overrides.borrow().iter()) {
            cmd.env(k, v);
        }
    }

    /// `env` with this run's overrides after it: what a child gets over
    /// klug's own environment.
    pub fn child_vars(&self) -> Vec<(String, String)> {
        let mut v = self.env.clone();
        v.extend(self.overrides.borrow().iter().cloned());
        v
    }

    /// Sets `key` for the rest of this run, for klug and every child.
    pub fn set_override(&self, key: &str, value: &str) {
        self.overrides
            .borrow_mut()
            .push((key.to_string(), value.to_string()));
    }
}

pub const USAGE: &str = "\
klug: install the klugutils tenants, only what changed

usage: klug <command> [args]

  setup [t...] [--no-repair] [--no-admin|--admin] [--no-shell|--shell]
                           the one command for a machine, first time: selects these
                           tenants, then does what update does. `./klug setup kludge
                           ermine yoink issei pluck` on a new or half-moved machine
  update [--no-pull] [--fetch] [--dry-run] [--no-repair] [--allow-unreleased]
         [--no-admin|--admin] [--no-shell|--shell]
                           every time after: on main with nothing uncommitted under
                           products/ or tools/, `git pull --ff-only` (offline: carries
                           on with what is here; diverged: stops; when klug's own
                           source came in, the new klug carries on); then the
                           precheck: a product whose build needs a newer rustc (its
                           Cargo.toml's rust-version) or a system package (klug.toml
                           `needs`) is left out, before any password or build, with
                           the command that fixes it; the others go on; then, for every
                           selected tenant: installs one chosen here but missing, upgrades one whose
                           code or pin changed, adopts one installed outside klug at
                           its pin (one whose files are still in its old folder is
                           left alone, see migrate); then status, and verify against a snapshot taken
                           before; then check (below), and it puts right what it
                           safely can. Stops at the first failure; run it again to
                           carry on. Nothing changed: says so, checks, exits 0. A
                           product whose old and new folders are both there is
                           updated as usual (it uses the new one) and never holds up
                           the others. Linux: the login keyring step below runs inline
                           when a tenant needs it, and a DISPLAY with no X server is
                           replaced by the only one. Earwig selected: a last phase
                           sets up what is not set up yet (see admin below). Every
                           password is asked at the start (see Passwords below)
  check [t...] [--json]    is this machine what klug installed? Per selected product:
                           one copy (its commands on PATH and the usual places; macOS:
                           its app in /Applications, ~/Applications, klug's app
                           folder), what runs is the installed build (its own answer,
                           or Linux's `(deleted)`; `cannot tell` where nothing says),
                           no old folder beside <root>/data/<t>, the installed version
                           is the pin, and when its next build is due, what that build
                           needs (the precheck). One line per product, each finding with a
                           `fix:` line. Read-only; exit 0 clean, 1 with findings.
                           As setup's and update's last phase it repairs: a leftover
                           old folder (of a product klug moved) or a stray copy klug
                           put there moves to <root>/aside/<t>-<date>-<time>/ (one
                           rename, never deleted) once nothing runs on it; Tatami on
                           Linux is switched in place by its installer; a stale plyd
                           gets Ply's own restart question; anything else that must
                           restart is asked about once, for all of them (Enter is yes
                           when each comes back where it was, no when one ends
                           sessions, as Kludge's server; KLUG_RESTART=yes|no for
                           a script; away from a terminal nothing restarts). What is
                           left is in the ending with its command; the update's exit
                           code stays its own. --no-repair: only report
  keyring [--check]        Linux: the login keyring the products keep their store keys
                           in (the session bus, the Secret Service, the default
                           collection, the daemons, a dialog up), read without
                           prompting. Missing or locked: asks your login password
                           (twice to make it) and runs gnome-keyring-daemon --replace
                           --unlock --components=secrets with it on stdin. --check
                           only reports: exit 0 ready, 1 not
  status [--json]          each tenant: selected, installed, pinned, changed, state
  select <t...>            install these tenants on this machine
  deselect <t...>          leave these tenants alone on this machine
  adopt [t...]             record what is installed when it is the pinned version (runs nothing)
  plan [t...]              what install would do, in order, and why (touches nothing)
  install [t...] [--dry-run] [--no-admin|--admin] [--no-shell|--shell]
                           run the plan through each tenant's scripts/install.sh; on a
                           machine with nothing installed, asks which products first.
                           The precheck first, as update's. A new product starts in
                           <root>/data/<t>. Earwig: as setup
  migrate                  ended: moving a product's old folder into <root>/data/<t>
                           ended with klugutils tag last-migrate. It says so and changes
                           nothing; a machine with an old folder checks out that tag,
                           runs ./klug update there, then comes back to main. setup,
                           update and install leave such a product alone (needs you:)
  identity create|show|retire
                           the one signing certificate, klugutils-codesign, and the
                           old per-product ones (retire asks before removing any)
  grant <path...>          run by an installer klug started, after it signs a build:
                           klug adds the build to its product's Keychain items, so
                           macOS doesn't ask for them (no-op outside a klug run)
  grant --list             each product's Keychain items and who may read them
                           (attributes only; no password, no secret)
  grant --fix [t...]       grant each installed build the Keychain items it may not
                           read yet (an update run with no terminal leaves them so):
                           your login password once, in a terminal; no dialog
  grant --setup            check your login keychain password the way update does
                           (a real write, not an unlock) and let codesign use the
                           klugutils-codesign key; installs nothing
  backups [list|delete [name...]]
                           the backups the old migrate made; delete asks about each
  cleanup [--dry-run] [--all]
                           a week after a migrate: removes what it kept for a rollback.
                           Shows it all, then asks once: the migrate backups 7 or more
                           days old (--all: the newer ones too), the old per-product
                           certificates once every binary is signed by klugutils-codesign,
                           the products' scratch-store Keychain items (<base>-<12 hex>,
                           never db-key), and the old-folder links (~/.ply) once no process
                           of the product from before its move runs. Linux: backups and
                           links. status and update say when it is due
  privacy status [--json]  macOS: each product that needs Accessibility (privacy in
                           klug.toml): whether its daemon says it is trusted, whether
                           launchd started it, what it is signed with. Exit 1 when one
                           installed is not trusted
  privacy fix [t...]       restarts an untrusted daemon through launchd when launchd
                           didn't start it; if still untrusted (and you are at the
                           terminal), drops macOS's old row for that product alone
                           (tccutil reset Accessibility <its id>), lets it ask, opens
                           Settings, says what to click and waits up to 3 minutes.
                           update and install run status at the end, and fix
                           when something is untrusted
  admin earwig [--undo] [--dry-run]
                           macOS and Linux: Earwig's one step that needs an administrator
                           (packet capture for programs it did not start). Shows the
                           script the installed earwig gives (`earwig install --dry-run`)
                           and what it changes (macOS: under /Library; Linux: a capture
                           helper under /usr/local/lib/earwig), then, at a terminal and
                           only on `y`, runs exactly it with sudo (your password once).
                           --undo takes it back (`earwig uninstall --dry-run`'s script).
                           status and doctor say whether capture is on.
                           setup, update and install with Earwig selected end with its
                           shell integration (`earwig install --shell-only`, no sudo) and
                           this step, each only when not set up yet, with no question:
                           one statement of what changes, then the script through sudo
                           with the password sudo took at the run's start (Passwords
                           below), right after Earwig's install (Earwig goes first);
                           it never asks one itself. Away from a terminal, in a
                           scratch run, on update after a try that did not finish,
                           when the start's password was refused, and without
                           administrator rights: one line, and the ending names
                           `./klug admin earwig`; never a failed run. It builds and
                           pulls nothing: a few seconds
                           --no-admin / --no-shell leave either out on this machine
                           (remembered; --admin / --shell put it back)
  doctor [--login [--after <s>]]
                           what breaks at a restart: privacy grants, every agent started
                           by launchd, a Ply session in more than one window, errors
                           products logged since boot. --login notifies each problem and
                           writes it to <root>/logs/login.log; quiet when all is well
  doctor --install-agent | --remove-agent | --agent-plist
                           the LaunchAgent dev.dhishumb.klug.login: `doctor --login`
                           60 s after each login (--agent-plist prints it, installs nothing)
  report [--file PATH]     one screenful to photograph or paste for whoever helps: klug's
                           version and checkout, the OS, each product (selected, installed,
                           pin, state, its folder old or new, its daemon and since when,
                           what it is signed with, privacy, its store where its own status
                           command reads no key with dialogs on), Linux's keyring, and the
                           last run with the end of the failed product's log. Read-only:
                           never prompts, starts or stops nothing; no secret, no environment.
                           --file also writes it there
  history                  the runs and their steps
  snapshot [name]          record the visible surface (default name before-<date>)
  verify [name]            compare the surface with a snapshot (default the newest)
  sync <t> <tag>           git subtree pull a tenant's tag into products/<t>

A release is main, or a klug-* tag, with nothing uncommitted under products/,
tools/ or klug.toml (untracked files don't count): setup and update
install nothing else unless given --allow-unreleased (--allow-untagged is the
old name). Work in progress lives on branches.

On Linux, install, update and setup never run the installer of a
tenant that keeps its store key in the login keyring (Kludge, Issei, Ermine,
Pluck; Yoink once it has a vault) while there is no unlocked default
collection: they stop first and name `klug keyring` (setup and update run it).

An installer that exits 75 changed nothing and asks to wait: install and update
report that product as waiting, go on with the others, and try it again
on the next run. On Linux each installer gets the session's XDG_RUNTIME_DIR,
DBUS_SESSION_BUS_ADDRESS and DISPLAY.

Ply waits that way while a plyd too old to switch to the new build in place
holds shells (on Linux its --upgrade). klug then says what a
restart means (those shells end; sessions, layouts and scrollback come back
from disk) and, at a terminal, asks once (default no). On yes it installs the
new build with its Keychain grant, has the new plyd read the store key before
anything stops, restarts Ply as its `restart now` does, checks `ply store
status` is open (one `ply store unlock` if not) and carries on. On no, away
from a terminal, or run inside one of Ply's own shells, it ends no shell and
says to run it again under klug and answer yes.

setup, update and install end with a short block: one line per
product (ok and its version, FAILED and why, waiting, not run), what the
check repaired, what still needs you, and one `next:` line with the command
to run (or: nothing more to do).

Passwords: setup, update and install ask every password they need at the
start, before anything is built, so the rest of the run needs nothing from you.
Each only when needed, and only at a terminal:
- macOS: your login keychain password (usually your Mac login password), when
  a product they install keeps Keychain items: each new build is then added
  to its items' access, so no Keychain dialog asks for them. It is checked by
  the first write it is needed for (codesign's key), three tries. Enter on the
  empty line skips it (the Keychain asks, as before).
- Linux: the login keyring's password, when it is missing or locked (keyring).
- Earwig's administrator password, when Earwig is selected and its packet
  capture is not set up yet (off, partly, or by an older Earwig; or Earwig not
  installed yet). When the run asks one of the two above, it is the same
  prompt: once the keychain or keyring accepted the password, it is offered to
  sudo once, on a pipe; if sudo's password differs, one line says so and sudo
  asks its own. Otherwise one line says why and sudo asks in the terminal
  (klug never sees that one). Earwig is then installed first and its step runs
  right after it; sudo's timestamp is kept fresh meanwhile and dropped at the
  end (sudo -k). Ctrl-C at sudo's prompt skips only Earwig's step; the ending
  says `./klug admin earwig`. Already set up: nothing asked. Temporary admin
  rights (macOS: in the admin group for a while): without them at the start
  nothing is asked and the rest installs; once you have them,
  `./klug admin earwig` does the step in a few seconds.

environment: KLUG_HOME (the root, default ~/.klugutils), KEEP_BUILD=1 keeps build
dirs, APP_DIR (where .app bundles go), KLUG_SCRATCH=1 (scratch installs: ad hoc
signing, no launchctl, no certificate, no password)
";

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// Runs a klug command; returns its exit code.
pub fn run(args: &[String], ctx: &Ctx, out: &mut dyn Write) -> i32 {
    *ctx.run.borrow_mut() = summary::Summary::default();
    match dispatch(args, ctx, out) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(out, "klug: {e}");
            2
        }
    }
}

/// Splits `args` into the flags in `known` and the names; any other flag is
/// an error.
pub fn flags(args: &[String], known: &[&str]) -> Result<(Vec<String>, Vec<String>)> {
    let mut set = Vec::new();
    let mut rest = Vec::new();
    for a in args {
        if known.contains(&a.as_str()) {
            set.push(a.clone());
        } else {
            rest.push(a.clone());
        }
    }
    Ok((set, names(&rest)?))
}

fn names(args: &[String]) -> Result<Vec<String>> {
    for a in args {
        if a.starts_with('-') {
            return Err(format!("unknown option {a}\n\n{USAGE}"));
        }
    }
    Ok(args.to_vec())
}

fn dispatch(args: &[String], ctx: &Ctx, out: &mut dyn Write) -> Result<i32> {
    let Some((cmd, rest)) = args.split_first() else {
        write!(out, "{USAGE}").map_err(w)?;
        return Ok(2);
    };
    match cmd.as_str() {
        "help" | "-h" | "--help" => {
            write!(out, "{USAGE}").map_err(w)?;
            Ok(0)
        }
        "--version" | "version" => {
            writeln!(out, "klug {}", env!("CARGO_PKG_VERSION")).map_err(w)?;
            Ok(0)
        }
        "status" => {
            let json = rest.iter().any(|a| a == "--json");
            names(
                &rest
                    .iter()
                    .filter(|a| *a != "--json")
                    .cloned()
                    .collect::<Vec<_>>(),
            )?;
            if json {
                status(ctx, out, json)
            } else {
                let r = status(ctx, out, json);
                remind(ctx, out, r)
            }
        }
        "select" | "deselect" => {
            let ts = names(rest)?;
            if ts.is_empty() {
                return Err(format!("{cmd} needs tenant names"));
            }
            select(ctx, out, &ts, cmd == "select")
        }
        "adopt" => install::adopt(ctx, out, &names(rest)?),
        "plan" if rest.first().map(String::as_str) == Some("migrate") => {
            migrate::plan_command(ctx, out, &rest[1..])
        }
        "plan" => {
            let m = Manifest::load(&ctx.repo)?;
            let reg = Registry::open_read(&ctx.klug_home)?;
            let p = plan::make(ctx, &m, &reg, &names(rest)?)?;
            install::show_plan(out, &p)?;
            Ok(0)
        }
        "install" => {
            let mut known = vec!["--dry-run"];
            known.extend(admin::AUTO_FLAGS);
            let (fl, ts) = flags(rest, &known)?;
            let dry = fl.iter().any(|a| a == "--dry-run");
            let auto = admin::Auto::from_flags(&fl, &ts)?;
            ctx.run.borrow_mut().begin("install");
            let r = install::install(ctx, out, &ts, dry, &auto);
            summary::finish(ctx, out, r)
        }
        // Ended (src/migrate.rs): says so, changes nothing, exits 1.
        "migrate" => migrate::command(ctx, out, rest),
        "update" => {
            ctx.run.borrow_mut().begin("update");
            let r = setup::update(ctx, out, rest);
            let r = remind(ctx, out, r);
            summary::finish(ctx, out, r)
        }
        "setup" => {
            ctx.run.borrow_mut().begin("setup");
            let r = setup::setup(ctx, out, rest);
            let r = remind(ctx, out, r);
            summary::finish(ctx, out, r)
        }
        "report" => report::command(ctx, out, rest),
        "check" => check::command(ctx, out, rest),
        "keyring" => keyring::command(ctx, out, rest),
        "cleanup" => cleanup::command(ctx, out, rest),
        "privacy" => privacy::command(ctx, out, rest),
        "doctor" => doctor::command(ctx, out, rest),
        "admin" => admin::command(ctx, out, rest),
        "identity" => identity::command(ctx, out, rest),
        "grant" => grant::command(ctx, out, rest),
        "backups" => backups::command(ctx, out, rest),
        "history" => history(ctx, out),
        "snapshot" | "verify" => {
            let ts = names(rest)?;
            if ts.len() > 1 {
                return Err(format!("{cmd} takes at most one name"));
            }
            let name = ts.first().map(String::as_str);
            if cmd == "snapshot" {
                snapshot::snapshot(ctx, out, name)
            } else {
                snapshot::verify(ctx, out, name)
            }
        }
        "sync" => match names(rest)?.as_slice() {
            [t, tag] => sync::sync(ctx, out, t, tag),
            _ => Err("usage: klug sync <tenant> <tag>".to_string()),
        },
        other => Err(format!("unknown command {other}\n\n{USAGE}")),
    }
}

/// After `status`, `update` and `migrate`: one line once a migrate backup
/// is 7 days old (`klug cleanup`). Never on an error.
fn remind(ctx: &Ctx, out: &mut dyn Write, r: Result<i32>) -> Result<i32> {
    if r.is_ok()
        && let Some(l) = cleanup::reminder(ctx)
    {
        writeln!(out, "{l}").map_err(w)?;
    }
    r
}

pub(crate) fn status(ctx: &Ctx, out: &mut dyn Write, json: bool) -> Result<i32> {
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open_read(&ctx.klug_home)?;
    let mut rows = Vec::new();
    let mut modes = Vec::new();
    for n in m.names() {
        let t = m.get(&n)?;
        let i = live::Info::gather(ctx, &reg, &n, t)?;
        let mut row = serde_json::json!({
            "tenant": n,
            "selected": i.selected,
            "installed": i.installed,
            "pinned": t.tag,
            "changed": i.changed(),
            "state": i.state(),
        });
        // Earwig, installed: whether packet capture is set up (its own
        // read-only answer, bounded; never sudo).
        if n == admin::TENANT
            && i.installed.is_some()
            && let Some(c) = admin::capture(ctx, &m)
        {
            row["capture"] = serde_json::json!(c.word());
            modes.push(format!("{n}: {}", c.line()));
        }
        rows.push(row);
    }
    if json {
        let s = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?;
        writeln!(out, "{s}").map_err(w)?;
        return Ok(0);
    }
    writeln!(
        out,
        "{:<8} {:<9} {:<10} {:<9} {:<8} state",
        "tenant", "selected", "installed", "pinned", "changed"
    )
    .map_err(w)?;
    for r in rows {
        let changed = match r["changed"].as_bool() {
            Some(true) => "yes",
            Some(false) => "no",
            None => "-",
        };
        writeln!(
            out,
            "{:<8} {:<9} {:<10} {:<9} {:<8} {}",
            r["tenant"].as_str().unwrap_or(""),
            if r["selected"].as_bool() == Some(true) {
                "yes"
            } else {
                "no"
            },
            r["installed"].as_str().unwrap_or("-"),
            r["pinned"].as_str().unwrap_or(""),
            changed,
            r["state"].as_str().unwrap_or("")
        )
        .map_err(w)?;
    }
    for l in modes {
        writeln!(out, "{l}").map_err(w)?;
    }
    Ok(0)
}

pub(crate) fn select(ctx: &Ctx, out: &mut dyn Write, ts: &[String], on: bool) -> Result<i32> {
    let m = Manifest::load(&ctx.repo)?;
    for t in ts {
        let tenant = m.get(t)?;
        if on && !tenant.allowed_on(&ctx.os) {
            return Err(format!(
                "{t} is not for {} (platforms in klug.toml)",
                ctx.os
            ));
        }
    }
    let reg = Registry::open(&ctx.klug_home)?;
    for t in ts {
        reg.set_selected(t, on)?;
    }
    writeln!(
        out,
        "{}: {}",
        if on { "selected" } else { "deselected" },
        ts.join(" ")
    )
    .map_err(w)?;
    Ok(0)
}

fn history(ctx: &Ctx, out: &mut dyn Write) -> Result<i32> {
    let reg = Registry::open_read(&ctx.klug_home)?;
    let runs = reg.runs()?;
    if runs.is_empty() {
        writeln!(out, "no runs yet").map_err(w)?;
    }
    for r in runs {
        let took = r
            .finished
            .map(|f| format!(", {}s", f - r.started))
            .unwrap_or_default();
        writeln!(
            out,
            "run {}  {}  {}  {}{took}  ({})",
            r.id,
            timestamp(r.started),
            r.command,
            r.result.as_deref().unwrap_or("unfinished"),
            r.host
        )
        .map_err(w)?;
        for s in reg.steps(r.id)? {
            let log = s
                .log_path
                .map(|p| {
                    format!(
                        "  log: {}",
                        util::tilde(std::path::Path::new(&p), &ctx.home)
                    )
                })
                .unwrap_or_default();
            writeln!(
                out,
                "  {:<8} {} -> {}  {}  {}s{log}",
                s.tenant,
                s.from_version.as_deref().unwrap_or("none"),
                s.to_version.as_deref().unwrap_or("none"),
                s.result,
                s.seconds
            )
            .map_err(w)?;
        }
    }
    Ok(0)
}
