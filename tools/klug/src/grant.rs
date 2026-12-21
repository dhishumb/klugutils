//! One password per `klug update` (docs/plans/klug-one-password.md).
//!
//! macOS keeps a partition list on every Keychain item: a rebuilt binary
//! has a new `cdhash:`, so macOS asks before it may read the item, once
//! per item per build. klug asks the login keychain password once per run,
//! at the terminal, checks it with a real write through `security -i`
//! (0.4.1: SecKeychainUnlock takes any password on the unlocked login
//! keychain), and serves a private Unix socket while the installers
//! run. Each installer calls `"${KLUG_GRANT:-:}" <path>` after it signs a
//! build; klug checks that the path is the product's, that the build is
//! signed with klugutils-codesign, and adds the build's cdhash to each of
//! the product's items whose access list already trusts the build. An item
//! whose list trusts only an older certificate is left alone and reported:
//! it needs one Always Allow, once.
//!
//! The password never leaves klug except on `security -i`'s stdin; it is
//! wiped when the run ends. A grant never fails an install.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::Ctx;
use crate::keychain::{self, Checked, Code, Item, Keychain, Kind, SecurityLine, Wanted};
use crate::layout;
use crate::manifest::{Manifest, Tenant};
use crate::registry::Registry;
use crate::util::{Result, tilde};

/// What klug asks, once per run.
pub const PROMPT: &str = "Login keychain password (usually your Mac login password; asked once so new builds can use their Keychain keys): ";

/// What `klug identity create` asks when codesign's key needs it.
pub const KEY_PROMPT: &str = "Login keychain password (usually your Mac login password; asked once so codesign can use the klugutils-codesign key without asking): ";

/// The installers' hook: `"${KLUG_GRANT:-:}" <path>`.
pub const ENV_GRANT: &str = "KLUG_GRANT";
/// The socket `klug grant` talks to.
pub const ENV_SOCK: &str = "KLUG_GRANT_SOCK";
/// The name klug answers to as the hook: a link to klug in the socket's
/// folder, so `"$KLUG_GRANT"` is one word even when klug's path has spaces.
pub const LINK_NAME: &str = "klug-grant";

/// The partition list codesign's key needs so codesign may use it with no
/// dialog (Design 7).
const CODESIGN_PARTITIONS: [&str; 3] = ["apple-tool:", "apple:", "codesign:"];

fn w(e: std::io::Error) -> String {
    e.to_string()
}

// ------------------------------------------------------ a locked keychain

/// What a run does about the login keychain's lock before it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// Unlocked, or macOS doesn't say: go on.
    Go,
    /// Locked, with a person at the terminal: unlock it there first.
    Unlock,
    /// Locked and nobody to ask: start nothing.
    Stop,
}

/// A locked login keychain makes macOS show a password window for every
/// step that uses it (git's credential helper, codesign, each product's
/// own keys), and they queue up. So it is settled before the run starts.
pub fn lock_plan(locked: Option<bool>, terminal: bool) -> Lock {
    match (locked, terminal) {
        (Some(true), true) => Lock::Unlock,
        (Some(true), false) => Lock::Stop,
        _ => Lock::Go,
    }
}

/// Why a run with nobody at the terminal starts nothing.
pub const LOCKED_STOP: &str = "the login keychain is locked, so nothing was started: macOS would show a password window for every step. Unlock it (`security unlock-keychain`: one password, in the terminal) and run this again";

/// Why a run stops when the unlock at the terminal did not take.
pub const STILL_LOCKED: &str = "the login keychain is still locked, so nothing was started. `security unlock-keychain` asks its password again; then run this again";

/// Settles the login keychain's lock before a run that uses the Keychain.
/// Some(why) means stop. At a terminal a locked keychain is unlocked by
/// `security unlock-keychain`, which asks the password itself on the
/// terminal: klug never sees it. Not on other systems or in a scratch run.
pub fn unlocked_first(ctx: &Ctx, out: &mut dyn Write) -> Result<Option<String>> {
    if !cfg!(target_os = "macos") || ctx.os != "macos" || layout::scratch(ctx) {
        return Ok(None);
    }
    let Ok(path) = keychain::login_keychain() else {
        return Ok(None);
    };
    let Ok(kc) = Keychain::open(&path) else {
        return Ok(None);
    };
    match lock_plan(kc.locked(), ctx.answers.terminal()) {
        Lock::Go => Ok(None),
        Lock::Stop => Ok(Some(LOCKED_STOP.to_string())),
        Lock::Unlock => {
            writeln!(
                out,
                "  keychain: the login keychain is locked. Unlocking it here takes one password (usually your Mac login password) and keeps macOS from showing password windows during this run."
            )
            .map_err(w)?;
            out.flush().map_err(w)?;
            let ok = std::process::Command::new("/usr/bin/security")
                .arg("unlock-keychain")
                .arg(&path)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return Ok(Some(STILL_LOCKED.to_string()));
            }
            if kc.locked() == Some(true) {
                writeln!(
                    out,
                    "  keychain: macOS took the password but still reports it locked; going on"
                )
                .map_err(w)?;
            } else {
                writeln!(out, "  keychain: unlocked").map_err(w)?;
            }
            Ok(None)
        }
    }
}

// ------------------------------------------------------------ the password

/// Whether this run asks the password: macOS, not a scratch run, a person
/// at the terminal, and at least one of `tenants` keeps Keychain items.
pub fn wanted(ctx: &Ctx, m: &Manifest, tenants: &[String]) -> bool {
    cfg!(target_os = "macos")
        && ctx.os == "macos"
        && !layout::scratch(ctx)
        && ctx.answers.terminal()
        && tenants
            .iter()
            .any(|n| m.get(n).is_ok_and(Tenant::has_keychain_items))
}

/// Asks `prompt` (not echoed) until `check` accepts the answer, three
/// tries. A refused answer asks again; Enter on the empty line, the end of
/// input, three refused answers or any other failure all mean None: the
/// run goes on as before, with dialogs.
pub fn ask_password(
    ctx: &Ctx,
    out: &mut dyn Write,
    prompt: &str,
    check: &dyn Fn(&str) -> Checked,
) -> Option<Zeroizing<String>> {
    ask_password_or(ctx, out, prompt, check, AS_BEFORE)
}

/// What a run without the password does: the Keychain asks, as before.
const AS_BEFORE: &str = "the Keychain may ask for each new build, as before";

/// [`ask_password`], saying `as_before` when no password was accepted.
pub(crate) fn ask_password_or(
    ctx: &Ctx,
    out: &mut dyn Write,
    prompt: &str,
    check: &dyn Fn(&str) -> Checked,
    as_before: &str,
) -> Option<Zeroizing<String>> {
    for left in (0..3).rev() {
        let Some(pw) = ctx.ask_secret(out, prompt) else {
            let _ = writeln!(out, "  keychain: no answer; {as_before}");
            return None;
        };
        if pw.is_empty() {
            let _ = writeln!(out, "  keychain: skipped; {as_before}");
            return None;
        }
        match check(&pw) {
            Checked::Accepted => return Some(pw),
            Checked::Refused if left > 0 => {
                let _ = writeln!(
                    out,
                    "  the Keychain did not accept that password ({left} more {})",
                    if left == 1 { "try" } else { "tries" }
                );
            }
            Checked::Refused => {}
            Checked::Failed(e) => {
                let _ = writeln!(
                    out,
                    "  keychain: could not check the password ({e}); {as_before}"
                );
                return None;
            }
        }
    }
    let _ = writeln!(
        out,
        "  keychain: the Keychain did not accept three passwords; {as_before}"
    );
    None
}

/// What a password is checked against (0.4.1): one write through
/// `security -i`, the path the grants take. SecKeychainUnlock is no
/// check: on the unlocked login keychain it returns 0 for any password
/// (macOS 27, 2026-11-24), while the writes refuse a wrong one.
pub struct Verifier {
    keychain: PathBuf,
    target: Target,
}

enum Target {
    /// codesign's key (Design 7): `codesign:` added when missing, which a
    /// run wants anyway; else its list written back unchanged.
    Key {
        sha1: String,
        name: String,
        label: String,
        list: Vec<String>,
        adds: bool,
    },
    /// No usable key: one of the run's items, its list written back
    /// unchanged. `from` finds it again.
    Item {
        item: Item,
        from: Wanted,
        list: Vec<String>,
    },
}

impl Verifier {
    /// The key of the identity `key` names (its SHA-1 and name) when the
    /// write can be made on it, else the first of `items` it can be made
    /// on. Err says why there is nothing to check against.
    pub fn find(
        kc: &Keychain,
        key: Option<(&str, &str)>,
        items: &[Wanted],
    ) -> std::result::Result<Verifier, String> {
        let at = |target| Verifier {
            keychain: kc.path().to_path_buf(),
            target,
        };
        let mut why: Vec<String> = Vec::new();
        match key {
            None => why.push("no signing identity".to_string()),
            Some((sha1, name)) => match kc.identity_key(sha1) {
                Ok(Some(k)) if k.alike != 1 => why.push(format!(
                    "{} private keys are labelled {:?}",
                    k.alike, k.label
                )),
                Ok(Some(k)) => match k.partitions {
                    Some(list) => {
                        let adds = !list.iter().any(|p| p == "codesign:");
                        let list = if adds {
                            keychain::with_partitions(&list, &CODESIGN_PARTITIONS)
                        } else {
                            list
                        };
                        match SecurityLine::key_partitions(&k.label, &list, kc.path()) {
                            Ok(_) => {
                                return Ok(at(Target::Key {
                                    sha1: sha1.to_string(),
                                    name: name.to_string(),
                                    label: k.label,
                                    list,
                                    adds,
                                }));
                            }
                            Err(e) => why.push(format!("{name}'s key: {e}")),
                        }
                    }
                    None => why.push(format!("{name}'s key has no partition list")),
                },
                Ok(None) => why.push(format!("{name}'s private key is not in this keychain")),
                Err(e) => why.push(format!("{name}'s key: {e}")),
            },
        }
        for w in items {
            let Ok(found) = kc.find(w) else { continue };
            for f in found {
                let Some(list) = f.access().ok().and_then(|a| a.partitions) else {
                    continue;
                };
                if f.item.kind == Kind::Internet && !matches!(kc.internet_alike(&f.item), Ok(1)) {
                    continue;
                }
                if SecurityLine::partitions(&f.item, &list, kc.path()).is_err() {
                    continue;
                }
                let from = match f.item.kind {
                    Kind::Generic => Wanted {
                        pairs: vec![(f.item.service.clone(), f.item.account.clone())],
                        ..Wanted::default()
                    },
                    Kind::Internet => Wanted {
                        creators: f.item.creator.clone().into_iter().collect(),
                        ..Wanted::default()
                    },
                };
                return Ok(at(Target::Item {
                    item: f.item,
                    from,
                    list,
                }));
            }
        }
        why.push("no product item to check it against".to_string());
        Err(why.join("; "))
    }

    /// What the check writes to, for messages.
    pub fn what(&self) -> String {
        match &self.target {
            Target::Key { name, .. } => format!("{name}'s key"),
            Target::Item { item, .. } => item.name(),
        }
    }

    /// Whether the check writes codesign's key.
    pub fn is_key(&self) -> bool {
        matches!(self.target, Target::Key { .. })
    }

    /// Makes the write with `pw` and judges it by `security`'s answer and
    /// the list read back.
    pub fn check(&self, pw: &str) -> Checked {
        let (line, want) = match &self.target {
            Target::Key { label, list, .. } => (
                SecurityLine::key_partitions(label, list, &self.keychain),
                list,
            ),
            Target::Item { item, list, .. } => {
                (SecurityLine::partitions(item, list, &self.keychain), list)
            }
        };
        let line = match line {
            Ok(l) => l,
            Err(e) => return Checked::Failed(e),
        };
        let ran = keychain::run_security(&[line], pw);
        keychain::judge(&ran, self.read_back().as_deref(), want)
    }

    fn read_back(&self) -> Option<Vec<String>> {
        let kc = Keychain::open(&self.keychain).ok()?;
        match &self.target {
            Target::Key { sha1, .. } => kc.identity_key(sha1).ok().flatten()?.partitions,
            Target::Item { item, from, .. } => {
                kc.find(from)
                    .ok()?
                    .into_iter()
                    .find(|f| f.item == *item)?
                    .access()
                    .ok()?
                    .partitions
            }
        }
    }

    /// What an accepted check did besides checking: None for an unchanged
    /// rewrite.
    pub fn done(&self) -> Option<String> {
        match &self.target {
            Target::Key {
                name, adds: true, ..
            } => Some(format!(
                "codesign may now use the {name} key without asking (once per Mac)"
            )),
            _ => None,
        }
    }
}

/// Finds what to check a password against, asks it (three tries), and says
/// what the check did. None (and a note) when there is nothing to check
/// against or no password was accepted.
pub(crate) fn ask_checked(
    ctx: &Ctx,
    out: &mut dyn Write,
    prompt: &str,
    kc: &Keychain,
    key: Option<(&str, &str)>,
    items: &[Wanted],
) -> Option<(Zeroizing<String>, Verifier)> {
    ask_checked_or(ctx, out, prompt, kc, key, items, AS_BEFORE)
}

/// [`ask_checked`], saying `as_before` when no password was accepted.
pub(crate) fn ask_checked_or(
    ctx: &Ctx,
    out: &mut dyn Write,
    prompt: &str,
    kc: &Keychain,
    key: Option<(&str, &str)>,
    items: &[Wanted],
    as_before: &str,
) -> Option<(Zeroizing<String>, Verifier)> {
    let v = match Verifier::find(kc, key, items) {
        Ok(v) => v,
        Err(why) => {
            let _ = writeln!(
                out,
                "  keychain: no password asked: nothing to check it against ({why}); {as_before}"
            );
            return None;
        }
    };
    let pw = ask_password_or(ctx, out, prompt, &|p| v.check(p), as_before)?;
    let _ = writeln!(
        out,
        "  keychain: password checked (the Keychain accepted it for {})",
        v.what()
    );
    if let Some(d) = v.done() {
        let _ = writeln!(out, "  keychain: {d}");
    }
    Some((pw, v))
}

/// The run's products' items: what a password is checked against when
/// codesign's key can't be.
pub(crate) fn items_of(m: &Manifest, tenants: &[String]) -> Vec<Wanted> {
    tenants
        .iter()
        .filter_map(|n| m.get(n).ok())
        .map(Wanted::of)
        .filter(|w| !w.is_empty())
        .collect()
}

/// The login password, checked by a write to the login keychain, for one
/// run.
pub struct Password {
    pw: Zeroizing<String>,
    keychain: PathBuf,
}

impl Password {
    /// Asks it when [`wanted`]; None when not asked, skipped or refused.
    pub fn ask(ctx: &Ctx, out: &mut dyn Write, m: &Manifest, tenants: &[String]) -> Option<Self> {
        Self::ask_as(ctx, out, m, tenants, PROMPT)
    }

    /// [`Password::ask`] with `prompt`.
    fn ask_as(
        ctx: &Ctx,
        out: &mut dyn Write,
        m: &Manifest,
        tenants: &[String],
        prompt: &str,
    ) -> Option<Self> {
        if !wanted(ctx, m, tenants) {
            return None;
        }
        let path = match keychain::login_keychain() {
            Ok(p) => p,
            Err(e) => {
                let _ = writeln!(out, "  keychain: {e}; no grants");
                return None;
            }
        };
        let kc = match Keychain::open(&path) {
            Ok(k) => k,
            Err(e) => {
                let _ = writeln!(out, "  keychain: {e}; no grants");
                return None;
            }
        };
        let name = m.identity();
        let sha1 = ctx.probe.identity_sha1(&name);
        let key = sha1.as_deref().map(|s| (s, name.as_str()));
        let (pw, _) = ask_checked(ctx, out, prompt, &kc, key, &items_of(m, tenants))?;
        Some(Password { pw, keychain: path })
    }

    /// Starts the grant service for a run: the identity's SHA-1, codesign's
    /// key (Design 7), the socket. None (and a note) when something is
    /// missing: the run goes on without grants.
    pub fn start(
        self,
        ctx: &Ctx,
        out: &mut dyn Write,
        m: &Manifest,
        reg: &Registry,
    ) -> Option<Grants> {
        let name = m.identity();
        let Some(sha1) = ctx.probe.identity_sha1(&name) else {
            let _ = writeln!(
                out,
                "  keychain: no valid {name} here, so nothing to grant; the Keychain may ask, as before"
            );
            return None;
        };
        // Silent when the check already gave the key `codesign:`.
        if let Ok(kc) = Keychain::open(&self.keychain) {
            codesign_key(out, &kc, &sha1, &name, &self.pw);
        }
        let (app_dir, _) = layout::app_dir(ctx, m, reg);
        match Grants::start(self, sha1, app_dir, temp_dirs(ctx)) {
            Ok(g) => {
                let _ = writeln!(
                    out,
                    "  keychain: each new build is added to its product's Keychain items"
                );
                Some(g)
            }
            Err(e) => {
                let _ = writeln!(
                    out,
                    "  keychain: could not start the grant service ({e}); the Keychain may ask, as before"
                );
                None
            }
        }
    }
}

/// Asks the password and starts the grant service: what `install` and
/// `update` do before their first installer.
pub fn begin(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    tenants: &[String],
) -> Option<Grants> {
    Password::ask(ctx, out, m, tenants)?.start(ctx, out, m, reg)
}

/// [`begin`], and Earwig's administrator password when `at` still wants
/// it: when this run asks the login keychain password, one prompt for
/// both ([`crate::admin::SHARED_KEYCHAIN_PROMPT`]) and only the password
/// the Keychain accepted is offered to sudo (a typo never reaches it);
/// else sudo's own prompt ([`crate::admin::AtStart::ask`]).
pub fn begin_sharing(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    tenants: &[String],
    at: &mut crate::admin::AtStart,
) -> Result<Option<Grants>> {
    if !at.wants() {
        return Ok(begin(ctx, out, m, reg, tenants));
    }
    let share = wanted(ctx, m, tenants);
    let pw = if share {
        at.announce(out)?;
        Password::ask_as(ctx, out, m, tenants, crate::admin::SHARED_KEYCHAIN_PROMPT)
    } else {
        None
    };
    at.ask(ctx, out, reg, pw.as_ref().map(|p| p.pw.as_str()), share)?;
    Ok(pw.and_then(|p| p.start(ctx, out, m, reg)))
}

/// The folders an installer stages a build in besides its own: `$TMPDIR`
/// and `/tmp` (Kludge's `kludge-stage.XXXXXX`).
fn temp_dirs(ctx: &Ctx) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let tmp = ctx
        .var("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    for d in [tmp, PathBuf::from("/tmp")] {
        if let Ok(c) = d.canonicalize()
            && !v.contains(&c)
        {
            v.push(c);
        }
    }
    v
}

// ---------------------------------------------------------- codesign's key

/// Design 7: when the identity's private key has a partition list without
/// `codesign:`, adds `apple-tool:`, `apple:` and `codesign:` (keeping what
/// is there), so codesign signs with no dialog. Says so once; silent when
/// nothing is needed (the usual case: the password check did it).
fn codesign_key(out: &mut dyn Write, kc: &Keychain, sha1: &str, name: &str, pw: &str) {
    let key = match kc.identity_key(sha1) {
        Ok(Some(k)) => k,
        Ok(None) => {
            let _ = writeln!(
                out,
                "  keychain: {name}'s private key isn't in {}",
                kc.path().display()
            );
            return;
        }
        Err(e) => {
            let _ = writeln!(out, "  keychain: could not read {name}'s key ({e})");
            return;
        }
    };
    let Some(list) = key.partitions else {
        return;
    };
    if list.iter().any(|p| p == "codesign:") {
        return;
    }
    if key.alike != 1 {
        let _ = writeln!(
            out,
            "  keychain: {} private keys are labelled {:?}, so codesign's access is left alone",
            key.alike, key.label
        );
        return;
    }
    let new = keychain::with_partitions(&list, &CODESIGN_PARTITIONS);
    let line = match SecurityLine::key_partitions(&key.label, &new, kc.path()) {
        Ok(l) => l,
        Err(e) => {
            let _ = writeln!(out, "  keychain: {name}'s key: {e}");
            return;
        }
    };
    let ran = keychain::run_security(&[line], pw);
    let now = kc
        .identity_key(sha1)
        .ok()
        .flatten()
        .and_then(|k| k.partitions)
        .unwrap_or_default();
    if now.iter().any(|p| p == "codesign:") {
        let _ = writeln!(
            out,
            "  keychain: codesign may now use the {name} key without asking (once per Mac)"
        );
    } else {
        let why = match ran {
            Ok(r) => keychain::write_failure(&r),
            Err(e) => e,
        };
        let _ = writeln!(
            out,
            "  keychain: could not let codesign use the {name} key ({why}); codesign may ask (Always Allow)"
        );
    }
}

/// `klug identity create`'s step: asks the password only when codesign's
/// key needs it; the check itself adds `codesign:`.
pub fn identity_key_step(ctx: &Ctx, out: &mut dyn Write, name: &str) {
    if !cfg!(target_os = "macos")
        || ctx.os != "macos"
        || layout::scratch(ctx)
        || !ctx.answers.terminal()
    {
        return;
    }
    let Some(sha1) = ctx.probe.identity_sha1(name) else {
        return;
    };
    let Ok(path) = keychain::login_keychain() else {
        return;
    };
    let Ok(kc) = Keychain::open(&path) else {
        return;
    };
    let needed = matches!(
        kc.identity_key(&sha1),
        Ok(Some(k)) if k.partitions.as_ref().is_some_and(|l| !l.iter().any(|p| p == "codesign:"))
    );
    if !needed {
        return;
    }
    let _ = ask_checked(ctx, out, KEY_PROMPT, &kc, Some((&sha1, name)), &[]);
}

// ------------------------------------------------------------- the scope

/// The product being installed: where its builds may be, its items, and
/// what happened to them.
#[derive(Debug, Default)]
pub struct Scope {
    pub tenant: String,
    /// `<repo>/products/<tenant>`.
    pub products: PathBuf,
    /// Where its binaries and apps go (klug.toml's `binaries` and `apps`).
    pub installed: Vec<PathBuf>,
    /// `$TMPDIR` and `/tmp`, canonical.
    pub tmp: Vec<PathBuf>,
    pub wanted: Wanted,
    /// Requests its installer made.
    pub requests: usize,
    /// Items granted to a build.
    pub granted: BTreeSet<String>,
    /// Items some build of this run satisfies.
    pub covered: BTreeSet<String>,
    /// Items a build was sent for but whose access list doesn't trust it.
    pub untrusted: BTreeSet<String>,
    /// What went wrong (each once, whichever build hit it).
    pub failed: BTreeSet<String>,
}

impl Scope {
    pub fn new(ctx: &Ctx, name: &str, t: &Tenant, app_dir: &Path, tmp: &[PathBuf]) -> Scope {
        Scope {
            tenant: name.to_string(),
            products: ctx.repo.join("products").join(name),
            installed: t
                .binaries
                .iter()
                .chain(&t.apps)
                .map(|p| layout::path(ctx, p, app_dir))
                .collect(),
            tmp: tmp.to_vec(),
            wanted: Wanted::of(t),
            ..Scope::default()
        }
    }

    /// The path, when it is one of this product's builds: inside
    /// `products/<t>/`; one of its binaries or apps where they go, or
    /// staged beside them (`<name>.new`, `.<name>.new`); or in a
    /// `<t>-stage.*` folder in `$TMPDIR` or `/tmp` under one of its
    /// binaries' names. Never a symbolic link.
    pub fn allowed(&self, path: &Path) -> std::result::Result<PathBuf, String> {
        if !path.is_absolute() {
            return Err("not an absolute path".to_string());
        }
        let md = path
            .symlink_metadata()
            .map_err(|_| "no such file".to_string())?;
        if md.file_type().is_symlink() {
            return Err("a symbolic link".to_string());
        }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err("no file name".to_string());
        };
        let parent = parent.canonicalize().map_err(|e| e.to_string())?;
        let full = parent.join(name);
        if let Ok(p) = self.products.canonicalize()
            && full.starts_with(&p)
        {
            return Ok(full);
        }
        let name = name.to_string_lossy();
        let mut names: Vec<String> = Vec::new();
        for i in &self.installed {
            let Some(base) = i.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if i.parent()
                .and_then(|p| p.canonicalize().ok())
                .is_some_and(|p| p == parent)
                && [base.clone(), format!("{base}.new"), format!(".{base}.new")]
                    .contains(&name.to_string())
            {
                return Ok(full);
            }
            names.push(base);
        }
        let staged = parent
            .parent()
            .is_some_and(|p| self.tmp.iter().any(|t| t == p))
            && parent.file_name().is_some_and(|d| {
                d.to_string_lossy()
                    .starts_with(&format!("{}-stage.", self.tenant))
            });
        if staged && names.iter().any(|n| *n == name) {
            return Ok(full);
        }
        Err(format!(
            "not in products/{}, where its binaries go, or its staging folder",
            self.tenant
        ))
    }

    /// What klug says when the product's installer is done.
    pub fn summary(&self) -> Vec<String> {
        let t = &self.tenant;
        let mut v = Vec::new();
        if self.wanted.is_empty() {
            return v;
        }
        if self.requests == 0 {
            v.push(format!(
                "keychain: {t}: its installer asked for no grant; its new build may ask the Keychain, as before"
            ));
            return v;
        }
        if !self.granted.is_empty() {
            v.push(format!(
                "keychain: {t}: granted {} (no Keychain dialog for {})",
                join(&self.granted),
                if self.granted.len() == 1 {
                    "it"
                } else {
                    "them"
                }
            ));
        }
        let need: BTreeSet<String> = self.untrusted.difference(&self.covered).cloned().collect();
        if !need.is_empty() {
            v.push(untrusted_line(t, &need.into_iter().collect::<Vec<_>>()));
        }
        for f in &self.failed {
            v.push(format!("keychain: {t}: {f}"));
        }
        v
    }
}

fn join(items: &BTreeSet<String>) -> String {
    items.iter().cloned().collect::<Vec<_>>().join(", ")
}

// ------------------------------------------------------------ what is owed

/// The one command that settles what a run without the password left
/// owed (0.11.0).
pub const FIX: &str = "./klug grant --fix";

/// One installed build klug may grant: signed with klug's identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub path: PathBuf,
    pub id: String,
    pub cdhash: String,
}

impl Build {
    fn who(&self) -> String {
        format!("{} ({})", self.id, &self.cdhash[..self.cdhash.len().min(8)])
    }

    fn pid(&self) -> String {
        format!("cdhash:{}", self.cdhash)
    }
}

/// One of a product's items as found: its partition list, which installed
/// builds its access list trusts (indices into the builds), whether
/// `security` can name it alone, and what it trusts (for `--list`).
#[derive(Clone, Debug)]
pub struct Seen {
    pub item: Item,
    pub partitions: Option<Vec<String>>,
    pub trusts: Vec<usize>,
    pub writable: bool,
    pub requirements: Vec<String>,
}

/// One item's grant: the whole new list, the IDs it adds, for whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub item: Item,
    pub list: Vec<String>,
    pub adds: Vec<String>,
    pub who: Vec<String>,
}

/// What one product's installed builds are owed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owed {
    pub tenant: String,
    pub wanted: Wanted,
    /// Items a trusted installed build may not read yet: the password
    /// adds it.
    pub due: Vec<Due>,
    /// Items every installed build their access list trusts may read.
    pub allowed: Vec<String>,
    /// Items whose access list trusts no installed build (an older
    /// certificate only). The password cannot add a trusted app (a
    /// scratch keychain, macOS 27, 2026-12-06: errSecAuthFailed for the
    /// right password), so only one Always Allow fixes each.
    pub untrusted: Vec<String>,
    /// What could not be read or written.
    pub failed: Vec<String>,
}

impl Owed {
    /// The names of the items due.
    pub fn due_names(&self) -> String {
        self.due
            .iter()
            .map(|d| d.item.name())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// What `builds` are owed by `seen`, one product's items. No builds (the
/// product isn't installed here) owe nothing.
pub fn owed_of(tenant: &str, builds: &[Build], seen: &[Seen]) -> Owed {
    let mut o = Owed {
        tenant: tenant.to_string(),
        ..Owed::default()
    };
    if builds.is_empty() {
        return o;
    }
    for s in seen {
        let name = s.item.name();
        if s.trusts.is_empty() {
            o.untrusted.push(name);
            continue;
        }
        // No partition list: no partition check (macOS writes one, with
        // the first reader's cdhash, at its first read).
        let Some(list) = &s.partitions else {
            o.allowed.push(name);
            continue;
        };
        let mut adds: Vec<String> = Vec::new();
        let mut who: Vec<String> = Vec::new();
        for &i in &s.trusts {
            let Some(b) = builds.get(i) else { continue };
            let pid = b.pid();
            if !list.contains(&pid) && !adds.contains(&pid) {
                adds.push(pid);
                who.push(b.who());
            }
        }
        if adds.is_empty() {
            o.allowed.push(name);
        } else if !s.writable {
            o.failed.push(format!(
                "{name}: left alone (another internet password has the same server, account, protocol, port and path)"
            ));
        } else {
            let add: Vec<&str> = adds.iter().map(String::as_str).collect();
            o.due.push(Due {
                item: s.item.clone(),
                list: keychain::with_partitions(list, &add),
                adds,
                who,
            });
        }
    }
    o
}

/// Where a product's builds are installed: its binaries and apps (links
/// followed), and every program in an app's `Contents/MacOS`.
pub fn build_paths(ctx: &Ctx, t: &Tenant, app_dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if let Ok(c) = p.canonicalize()
            && !v.contains(&c)
        {
            v.push(c);
        }
    };
    for p in t.binaries.iter().chain(&t.apps) {
        let p = layout::path(ctx, p, app_dir);
        if p.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(p.join("Contents/MacOS"))
                .map(|d| d.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            inside.sort();
            add(p);
            for i in inside.into_iter().filter(|i| i.is_file()) {
                add(i);
            }
        } else if p.exists() {
            add(p);
        }
    }
    v
}

/// The installed builds signed with `leaf` (others, scripts and foreign
/// builds, are never granted), with their code for the access checks. A
/// bundle and its main program are one build (one cdhash).
fn installed(ctx: &Ctx, t: &Tenant, app_dir: &Path, leaf: &str) -> (Vec<Build>, Vec<Code>) {
    let (mut builds, mut codes): (Vec<Build>, Vec<Code>) = (Vec::new(), Vec::new());
    for path in build_paths(ctx, t, app_dir) {
        let Ok(code) = Code::open(&path) else {
            continue;
        };
        if code.check_leaf(leaf).is_err() {
            continue;
        }
        let Ok((id, cdhash)) = code.info() else {
            continue;
        };
        if builds.iter().any(|b| b.cdhash == cdhash) {
            continue;
        }
        builds.push(Build { path, id, cdhash });
        codes.push(code);
    }
    (builds, codes)
}

/// `t`'s items in `kc`, as [`Seen`] against `codes` (attributes and access
/// only: no password, no secret, no dialog).
fn seen_of(kc: &Keychain, t: &Tenant, codes: &[Code]) -> (Vec<Seen>, Vec<String>) {
    let (mut seen, mut failed) = (Vec::new(), Vec::new());
    let found = match kc.find(&Wanted::of(t)) {
        Ok(f) => f,
        Err(e) => return (seen, vec![format!("could not read the Keychain ({e})")]),
    };
    for f in found {
        let access = match f.access() {
            Ok(a) => a,
            Err(e) => {
                failed.push(format!("{}: {e}", f.item.name()));
                continue;
            }
        };
        let trusts = (0..codes.len())
            .filter(|&i| access.trusts(&codes[i]))
            .collect();
        let writable = f.item.kind == Kind::Generic || matches!(kc.internet_alike(&f.item), Ok(1));
        seen.push(Seen {
            requirements: access.requirements(),
            item: f.item,
            partitions: access.partitions,
            trusts,
            writable,
        });
    }
    (seen, failed)
}

/// What each of `tenants`' installed builds is owed by its items in `kc`.
pub fn survey(
    ctx: &Ctx,
    kc: &Keychain,
    m: &Manifest,
    app_dir: &Path,
    leaf: &str,
    tenants: &[String],
) -> Vec<Owed> {
    let mut v = Vec::new();
    for n in tenants {
        let Ok(t) = m.get(n) else { continue };
        if !t.has_keychain_items() {
            continue;
        }
        let (builds, codes) = installed(ctx, t, app_dir, leaf);
        let (seen, failed) = seen_of(kc, t, &codes);
        let mut o = owed_of(n, &builds, &seen);
        o.wanted = Wanted::of(t);
        if !builds.is_empty() {
            o.failed.extend(failed);
        }
        v.push(o);
    }
    v
}

/// Writes every due item's list with `security -i` and reads them back:
/// what to say, and whether every one took.
fn grant_owed(keychain: &Path, password: &str, owed: &[Owed]) -> (Vec<String>, bool) {
    let (mut lines, mut all) = (Vec::new(), true);
    for o in owed.iter().filter(|o| !o.due.is_empty()) {
        let todo: Vec<(Item, Vec<String>, Vec<String>)> = o
            .due
            .iter()
            .map(|d| (d.item.clone(), d.list.clone(), d.adds.clone()))
            .collect();
        let (granted, failed, why) = write_lists(keychain, password, &todo, &o.wanted);
        let mut who: Vec<String> = Vec::new();
        for d in &o.due {
            for w in &d.who {
                if !who.contains(w) {
                    who.push(w.clone());
                }
            }
        }
        if !granted.is_empty() {
            lines.push(format!(
                "keychain: {}: granted {} to {} (no Keychain dialog for {})",
                o.tenant,
                join(&granted),
                who.join(", "),
                if granted.len() == 1 { "it" } else { "them" }
            ));
        }
        if !failed.is_empty() {
            all = false;
            lines.push(format!(
                "keychain: {}: could not grant {} ({why})",
                o.tenant,
                join(&failed)
            ));
        }
    }
    (lines, all)
}

/// Sets each item's new list with `security -i`, then reads every list
/// back: (granted, not granted, why). An item counts as granted when its
/// list now holds every ID of its third field.
fn write_lists(
    keychain: &Path,
    password: &str,
    todo: &[(Item, Vec<String>, Vec<String>)],
    wanted: &Wanted,
) -> (BTreeSet<String>, BTreeSet<String>, String) {
    let mut lines = Vec::new();
    let mut why = Vec::new();
    for (item, list, _) in todo {
        match SecurityLine::partitions(item, list, keychain) {
            Ok(l) => lines.push(l),
            Err(e) => why.push(e),
        }
    }
    match keychain::run_security(&lines, password) {
        Ok(r) => {
            let f = keychain::write_failure(&r);
            if !f.is_empty() {
                why.push(f);
            }
        }
        Err(e) => why.push(e),
    }
    let now = Keychain::open(keychain).and_then(|kc| kc.find(wanted));
    let (mut granted, mut failed) = (BTreeSet::new(), BTreeSet::new());
    for (item, _, must) in todo {
        let ok = now.as_ref().is_ok_and(|found| {
            found.iter().any(|f| {
                f.item == *item
                    && f.access()
                        .ok()
                        .and_then(|a| a.partitions)
                        .is_some_and(|l| must.iter().all(|p| l.contains(p)))
            })
        });
        if ok {
            granted.insert(item.name());
        } else {
            failed.insert(item.name());
        }
    }
    if why.is_empty() {
        why.push("the list did not change".to_string());
    }
    (granted, failed, why.join("; "))
}

/// What the ending says for a product whose installed build may not read
/// its items yet, when the run had no password: one command fixes it
/// before macOS asks.
pub fn owed_line(o: &Owed) -> String {
    format!(
        "keychain: {}: its installed build may not read {} yet, so macOS would ask when {} next reads {}; run `{FIX}` in a terminal before that (your login password once, no dialog)",
        o.tenant,
        o.due_names(),
        o.tenant,
        if o.due.len() == 1 { "it" } else { "them" }
    )
}

/// What the ending says for items that trust only an older certificate:
/// the one case the password can't fix.
pub fn untrusted_line(tenant: &str, items: &[String]) -> String {
    format!(
        "keychain: {tenant}: {} {} only an older certificate, so macOS will ask once when {tenant} next reads {}: click Always Allow, not Allow (the password can't do this one; after it, updates grant {} with no dialog)",
        items.join(", "),
        if items.len() == 1 { "trusts" } else { "trust" },
        if items.len() == 1 { "it" } else { "them" },
        if items.len() == 1 { "it" } else { "them" },
    )
}

/// After a run's installers (update, setup, install): every installed
/// build of `tenants` that may not read its items yet (built by a run
/// that had no password, or a program its installer didn't send) gets
/// them with the run's password; with none, the password is asked once
/// when `may_ask` and a person is at the terminal; else the ending says
/// the one command that settles it. Silent when nothing is owed.
pub fn settle(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    tenants: &[String],
    grants: Option<&Grants>,
    may_ask: bool,
) {
    if !cfg!(target_os = "macos") || ctx.os != "macos" || layout::scratch(ctx) {
        return;
    }
    let name = m.identity();
    let Some(leaf) = ctx.probe.identity_sha1(&name) else {
        return;
    };
    let Ok(path) = keychain::login_keychain() else {
        return;
    };
    let Ok(kc) = Keychain::open(&path) else {
        return;
    };
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    let owed: Vec<Owed> = survey(ctx, &kc, m, &app_dir, &leaf, tenants)
        .into_iter()
        .filter(|o| !o.due.is_empty())
        .collect();
    if owed.is_empty() {
        return;
    }
    let asked;
    let (keychain, pw): (&Path, &str) = match grants {
        Some(g) => (g.shared.keychain.as_path(), g.shared.password.as_str()),
        None if may_ask && ctx.answers.terminal() => {
            let _ = writeln!(
                out,
                "  keychain: {} may not read {} Keychain items yet (installed by a run without your password)",
                owed.iter()
                    .map(|o| o.tenant.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                if owed.len() == 1 { "its" } else { "their" }
            );
            let key = Some((leaf.as_str(), name.as_str()));
            let as_before = format!("`{FIX}` grants them later");
            match ask_checked_or(
                ctx,
                out,
                PROMPT,
                &kc,
                key,
                &items_of(m, tenants),
                &as_before,
            ) {
                Some((p, _)) => {
                    asked = p;
                    (path.as_path(), asked.as_str())
                }
                None => {
                    owed_needs(ctx, &owed);
                    return;
                }
            }
        }
        None => {
            owed_needs(ctx, &owed);
            return;
        }
    };
    let (lines, all) = grant_owed(keychain, pw, &owed);
    for l in &lines {
        let _ = writeln!(out, "  {l}");
    }
    if !all {
        let mut run = ctx.run.borrow_mut();
        for l in lines.iter().filter(|l| l.contains("could not grant")) {
            run.need(l.strip_prefix("keychain: ").unwrap_or(l));
        }
        run.next(crate::summary::NEXT_KEYCHAIN, FIX);
    }
}

/// Into the ending: each product owed, and the one command.
fn owed_needs(ctx: &Ctx, owed: &[Owed]) {
    let mut run = ctx.run.borrow_mut();
    for o in owed {
        let l = owed_line(o);
        run.need(l.strip_prefix("keychain: ").unwrap_or(&l));
    }
    run.next(
        crate::summary::NEXT_KEYCHAIN,
        &format!("{FIX}   (in a terminal: your login password once, no Keychain dialog)"),
    );
}

// ------------------------------------------------------------ the service

struct Shared {
    keychain: PathBuf,
    leaf: String,
    password: Zeroizing<String>,
    scope: Mutex<Option<Scope>>,
    stop: AtomicBool,
}

/// The grant service of one run: a Unix socket in a fresh 0700 folder,
/// answered on its own thread until dropped.
pub struct Grants {
    dir: PathBuf,
    sock: PathBuf,
    link: PathBuf,
    app_dir: PathBuf,
    tmp: Vec<PathBuf>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Grants {
    /// Starts serving: grants go to `keychain` (the login keychain, or a
    /// scratch one in tests) for builds whose leaf certificate is `leaf`.
    fn start(pw: Password, leaf: String, app_dir: PathBuf, tmp: Vec<PathBuf>) -> Result<Grants> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("klug-grant-{}-{nanos:08x}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("create {}: {e}", dir.display()))?;
        let sock = dir.join("sock");
        let link = dir.join(LINK_NAME);
        let started = (|| -> Result<UnixListener> {
            let l =
                UnixListener::bind(&sock).map_err(|e| format!("bind {}: {e}", sock.display()))?;
            std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600)).map_err(w)?;
            let exe = std::env::current_exe().map_err(w)?;
            std::os::unix::fs::symlink(&exe, &link).map_err(w)?;
            Ok(l)
        })();
        let listener = match started {
            Ok(l) => l,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let shared = Arc::new(Shared {
            keychain: pw.keychain,
            leaf,
            password: pw.pw,
            scope: Mutex::new(None),
            stop: AtomicBool::new(false),
        });
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.stop.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = conn {
                    s.answer(stream);
                }
            }
        });
        Ok(Grants {
            dir,
            sock,
            link,
            app_dir,
            tmp,
            shared,
            thread: Some(thread),
        })
    }

    /// What every installer gets: the hook and the socket.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            (ENV_GRANT.to_string(), self.link.display().to_string()),
            (ENV_SOCK.to_string(), self.sock.display().to_string()),
        ]
    }

    /// The product whose installer runs next: only its builds and items.
    pub fn enter(&self, ctx: &Ctx, name: &str, t: &Tenant) {
        let scope = Scope::new(ctx, name, t, &self.app_dir, &self.tmp);
        *self.shared.scope.lock().unwrap_or_else(|e| e.into_inner()) = Some(scope);
    }

    /// Its installer is done: what was granted, what needs Always Allow
    /// (also kept for the run's ending).
    pub fn leave(&self, ctx: &Ctx, out: &mut dyn Write) {
        let scope = self
            .shared
            .scope
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        for line in scope.map(|s| s.summary()).unwrap_or_default() {
            let _ = writeln!(out, "  {line}");
            if line.contains("Always Allow") {
                ctx.run
                    .borrow_mut()
                    .need(line.strip_prefix("keychain: ").unwrap_or(&line));
            }
        }
    }
}

impl Drop for Grants {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees `stop`.
        let _ = UnixStream::connect(&self.sock);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = std::fs::remove_file(&self.link);
        let _ = std::fs::remove_file(&self.sock);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Whether the peer runs as this user (getpeereid).
fn same_user(s: &UnixStream) -> bool {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        use std::os::fd::AsRawFd;
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: a connected socket and two out-parameters.
        let ok = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } == 0;
        // SAFETY: a plain call.
        ok && uid == unsafe { libc::geteuid() }
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    {
        let _ = s;
        false
    }
}

impl Shared {
    fn answer(&self, mut stream: UnixStream) {
        if !same_user(&stream) {
            let _ = stream.write_all(b"klug grant: refused: another user\n");
            return;
        }
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = Vec::new();
        let _ = (&mut stream).take(64 * 1024).read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf);
        let paths: Vec<PathBuf> = text
            .lines()
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect();
        let mut lines = Vec::new();
        {
            let mut guard = self.scope.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                None => lines
                    .push("klug grant: no product is being installed; nothing granted".to_string()),
                Some(scope) => {
                    scope.requests += 1;
                    for p in &paths {
                        lines.extend(self.grant(scope, p));
                    }
                }
            }
        }
        let mut answer = lines.join("\n");
        answer.push('\n');
        let _ = stream.write_all(answer.as_bytes());
    }

    /// One build: checked, then added to each of the product's items that
    /// trusts it and doesn't have it yet.
    fn grant(&self, scope: &mut Scope, path: &Path) -> Vec<String> {
        let shown = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let refused = |why: String| vec![format!("klug grant: {shown}: refused: {why}")];
        if scope.wanted.is_empty() {
            return vec![format!(
                "klug grant: {shown}: {} keeps no Keychain items; nothing to grant",
                scope.tenant
            )];
        }
        let full = match scope.allowed(path) {
            Ok(p) => p,
            Err(why) => return refused(why),
        };
        let code = match Code::open(&full) {
            Ok(c) => c,
            Err(e) => return refused(e),
        };
        if let Err(e) = code.check_leaf(&self.leaf) {
            return refused(format!("not signed with klug's identity ({e})"));
        }
        let (id, cdhash) = match code.info() {
            Ok(i) => i,
            Err(e) => return refused(e),
        };
        let pid = format!("cdhash:{cdhash}");
        let who = format!("{id} ({})", &cdhash[..cdhash.len().min(8)]);
        let found = match Keychain::open(&self.keychain).and_then(|kc| kc.find(&scope.wanted)) {
            Ok(f) => f,
            Err(e) => {
                return vec![format!(
                    "klug grant: {who}: could not read the Keychain ({e})"
                )];
            }
        };
        let mut todo: Vec<(Item, Vec<String>)> = Vec::new();
        let mut already: BTreeSet<String> = BTreeSet::new();
        let kc = Keychain::open(&self.keychain).ok();
        for f in &found {
            let name = f.item.name();
            let access = match f.access() {
                Ok(a) => a,
                Err(e) => {
                    scope.failed.insert(format!("{name}: {e}"));
                    continue;
                }
            };
            if !access.trusts(&code) {
                scope.untrusted.insert(name);
                continue;
            }
            scope.covered.insert(name.clone());
            match access.partitions {
                Some(list) if !list.contains(&pid) => {
                    // `security` matches an internet password by server,
                    // account, protocol, port and path: written only when
                    // those name this item alone.
                    if f.item.kind == Kind::Internet
                        && !matches!(kc.as_ref().map(|k| k.internet_alike(&f.item)), Some(Ok(1)))
                    {
                        scope.failed.insert(format!(
                            "{name}: left alone (another internet password has the same server, account, protocol, port and path)"
                        ));
                        continue;
                    }
                    todo.push((f.item.clone(), keychain::with_partitions(&list, &[&pid])));
                }
                _ => {
                    already.insert(name);
                }
            }
        }
        let mut lines = Vec::new();
        if !todo.is_empty() {
            let todo: Vec<(Item, Vec<String>, Vec<String>)> = todo
                .into_iter()
                .map(|(i, l)| (i, l, vec![pid.clone()]))
                .collect();
            let (granted, failed, why) =
                write_lists(&self.keychain, &self.password, &todo, &scope.wanted);
            if !granted.is_empty() {
                lines.push(format!("klug grant: {who}: granted {}", join(&granted)));
            }
            if !failed.is_empty() {
                lines.push(format!(
                    "klug grant: {who}: could not grant {} ({why})",
                    join(&failed)
                ));
                scope
                    .failed
                    .insert(format!("not granted: {} ({why})", join(&failed)));
            }
            scope.granted.extend(granted);
        }
        if !already.is_empty() {
            lines.push(format!(
                "klug grant: {who}: already allowed: {}",
                join(&already)
            ));
        }
        if lines.is_empty() {
            lines.push(format!(
                "klug grant: {who}: nothing to grant (no item of {}'s trusts it)",
                scope.tenant
            ));
        }
        lines
    }
}

// ------------------------------------------------------------ the commands

/// `klug grant <path>…`: what an installer runs after it signs a build.
/// Prints klug's answer; always exits 0 (a grant never fails an install).
pub fn client(sock: Option<String>, paths: &[String], out: &mut dyn Write) -> i32 {
    let Some(sock) = sock.filter(|s| !s.is_empty()) else {
        let _ = writeln!(
            out,
            "klug grant: not run by klug ({ENV_SOCK} is unset); nothing granted"
        );
        return 0;
    };
    if paths.is_empty() {
        let _ = writeln!(out, "usage: klug grant <path>...");
        return 0;
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut req = String::new();
    for p in paths {
        if p.contains(['\n', '\r']) {
            let _ = writeln!(out, "klug grant: a path with a line break; skipped");
            continue;
        }
        req.push_str(&cwd.join(p).display().to_string());
        req.push('\n');
    }
    let talk = || -> std::io::Result<String> {
        let mut s = UnixStream::connect(&sock)?;
        s.set_read_timeout(Some(Duration::from_secs(300)))?;
        s.write_all(req.as_bytes())?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        Ok(answer)
    };
    match talk() {
        Ok(a) => {
            let _ = write!(out, "{a}");
        }
        Err(e) => {
            let _ = writeln!(out, "klug grant: {e}; nothing granted");
        }
    }
    let _ = out.flush();
    0
}

/// `klug grant …`: `--list`, `--setup`, `--fix`, the test-only `--serve`,
/// else the client.
pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    match rest.first().map(String::as_str) {
        Some("--list") => list(ctx, out),
        Some("--setup") => setup(ctx, out, &rest[1..]),
        Some("--fix") => fix(ctx, out, &rest[1..]),
        Some("--serve") => serve(ctx, out, &rest[1..]),
        _ => Ok(client(ctx.var(ENV_SOCK), rest, out)),
    }
}

/// The value after `key` in `opts`.
fn opt(opts: &[String], key: &str) -> Option<String> {
    opts.iter()
        .position(|a| a == key)
        .and_then(|i| opts.get(i + 1))
        .cloned()
}

/// `--keychain <file>` for the test-only flags: canonical, and never the
/// login keychain.
pub(crate) fn scratch_keychain(path: &str, flag: &str) -> Result<PathBuf> {
    let kc_path = PathBuf::from(path)
        .canonicalize()
        .map_err(|e| format!("--keychain: {e}"))?;
    let login = keychain::login_keychain()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    if login.as_ref() == Some(&kc_path)
        || kc_path
            .file_name()
            .is_some_and(|n| n == "login.keychain-db")
    {
        return Err(format!("klug {flag} never uses the login keychain"));
    }
    Ok(kc_path)
}

/// `klug grant --setup`: asks the login keychain password, checks it the
/// way `klug update` does (a write through `security -i`), lets codesign
/// use the klugutils-codesign key, says what it did and exits. Installs
/// nothing. `--keychain <file> --identity <sha1>` are for
/// tools/klug/scripts/grant-test.sh: a scratch keychain, never the login
/// one.
fn setup(ctx: &Ctx, out: &mut dyn Write, args: &[String]) -> Result<i32> {
    let usage = "usage: klug grant --setup";
    let m = Manifest::load(&ctx.repo)?;
    let (path, sha1, name) = match opt(args, "--keychain") {
        Some(p) => {
            let sha1 = opt(args, "--identity")
                .ok_or("usage: klug grant --setup --keychain <file> --identity <sha1>")?;
            (
                scratch_keychain(&p, "grant --setup")?,
                Some(sha1),
                "test identity".to_string(),
            )
        }
        None => {
            if !args.is_empty() {
                return Err(usage.to_string());
            }
            if !cfg!(target_os = "macos") || ctx.os != "macos" {
                writeln!(out, "klug grant --setup: no Keychain on {}", ctx.os).map_err(w)?;
                return Ok(1);
            }
            if layout::scratch(ctx) {
                writeln!(
                    out,
                    "klug grant --setup: KLUG_SCRATCH=1: no password, no grants"
                )
                .map_err(w)?;
                return Ok(1);
            }
            let name = m.identity();
            (
                keychain::login_keychain()?,
                ctx.probe.identity_sha1(&name),
                name,
            )
        }
    };
    let kc = Keychain::open(&path)?;
    writeln!(
        out,
        "klug grant --setup: checks the password with a write to {}",
        tilde(&path, &ctx.home)
    )
    .map_err(w)?;
    let items = items_of(&m, &m.names());
    let key = sha1.as_deref().map(|s| (s, name.as_str()));
    let Some((pw, v)) = ask_checked(ctx, out, PROMPT, &kc, key, &items) else {
        writeln!(out, "klug grant --setup: nothing set up").map_err(w)?;
        return Ok(1);
    };
    match &sha1 {
        None => writeln!(
            out,
            "  keychain: no valid {name} here, so codesign's access is not set (`klug identity create` makes it)"
        )
        .map_err(w)?,
        Some(_) if v.is_key() && v.done().is_none() => writeln!(
            out,
            "  keychain: codesign could already use the {name} key without asking"
        )
        .map_err(w)?,
        Some(sha1) if !v.is_key() => codesign_key(out, &kc, sha1, &name, &pw),
        Some(_) => {}
    }
    writeln!(
        out,
        "klug grant --setup: done; klug update asks this password once per run and adds each new build to its product's Keychain items"
    )
    .map_err(w)?;
    Ok(0)
}

/// `klug grant --list`: each product's items in the login keychain, read
/// by their attributes and access (no password, no secret, no dialog).
fn list(ctx: &Ctx, out: &mut dyn Write) -> Result<i32> {
    let m = Manifest::load(&ctx.repo)?;
    let path = keychain::login_keychain()?;
    let kc = Keychain::open(&path)?;
    let name = m.identity();
    let sha1 = ctx
        .probe
        .identity_sha1(&name)
        .map(|s| s.to_ascii_lowercase());
    writeln!(
        out,
        "{} ({name}: {})",
        tilde(&path, &ctx.home),
        sha1.as_deref().unwrap_or("missing")
    )
    .map_err(w)?;
    if let Some(h) = &sha1 {
        let state = match kc.identity_key(h) {
            Ok(Some(k)) if k.alike != 1 => format!(
                "{} private keys are labelled {:?}, so klug leaves codesign's access alone",
                k.alike, k.label
            ),
            Ok(Some(k)) => match k.partitions {
                Some(l) if l.iter().any(|p| p == "codesign:") => {
                    "codesign may use it without asking".to_string()
                }
                Some(l) => format!(
                    "its partition list ({}) has no codesign:, so codesign may ask; the next klug update adds it",
                    l.join(", ")
                ),
                None => "no partition list".to_string(),
            },
            Ok(None) => "its private key is not in this keychain".to_string(),
            Err(e) => e,
        };
        writeln!(out, "{name}'s key: {state}").map_err(w)?;
    }
    let locked = kc.locked() == Some(true);
    if locked {
        writeln!(
            out,
            "the login keychain is locked: macOS shows no item's access until it is unlocked (logging in, or any app that asks), so what is owed can't be told now"
        )
        .map_err(w)?;
    }
    let app_dir = app_dir_of(ctx, &m);
    let mut owed: Vec<Owed> = Vec::new();
    let mut unread = 0;
    for n in m.names() {
        let t = m.get(&n)?;
        if !t.has_keychain_items() {
            continue;
        }
        let (builds, codes) = match &sha1 {
            Some(h) => installed(ctx, t, &app_dir, h),
            None => (Vec::new(), Vec::new()),
        };
        let (seen, failed) = seen_of(&kc, t, &codes);
        unread += failed.len();
        for f in &failed {
            writeln!(out, "{n}: {f}").map_err(w)?;
        }
        if seen.is_empty() && failed.is_empty() {
            writeln!(out, "{n}: no items").map_err(w)?;
        }
        for s in &seen {
            let parts = match &s.partitions {
                Some(l) if l.len() == 1 => "1 partition ID".to_string(),
                Some(l) => format!("{} partition IDs", l.len()),
                None => "no partition list".to_string(),
            };
            let ours = sha1.as_ref().is_some_and(|h| {
                s.requirements
                    .iter()
                    .any(|r| r.to_ascii_lowercase().contains(&format!("h\"{h}\"")))
            });
            writeln!(
                out,
                "{n}: {}  ({parts}; {})",
                s.item.name(),
                if ours {
                    "klug grants it to new builds"
                } else {
                    "trusts only an older certificate: one Always Allow from a new build, once"
                }
            )
            .map_err(w)?;
            for r in &s.requirements {
                writeln!(out, "    trusts: {r}").map_err(w)?;
            }
            for &i in &s.trusts {
                let b = &builds[i];
                let may = s.partitions.as_ref().is_none_or(|l| l.contains(&b.pid()));
                writeln!(
                    out,
                    "    installed {}: {}",
                    b.who(),
                    if may {
                        "may read it with no dialog".to_string()
                    } else {
                        format!("not allowed yet: macOS would ask (`{FIX}` adds it)")
                    }
                )
                .map_err(w)?;
            }
            if s.trusts.is_empty() && !builds.is_empty() {
                writeln!(
                    out,
                    "    no installed build of {n} is trusted: macOS asks when it reads this; click Always Allow"
                )
                .map_err(w)?;
            }
        }
        owed.push(owed_of(&n, &builds, &seen));
    }
    let due: Vec<&Owed> = owed.iter().filter(|o| !o.due.is_empty()).collect();
    if due.is_empty() && unread > 0 {
        writeln!(
            out,
            "owed: unknown; {unread} item{} could not be read{}",
            if unread == 1 { "" } else { "s" },
            if locked {
                " (the login keychain is locked)"
            } else {
                ""
            }
        )
        .map_err(w)?;
    } else if due.is_empty() {
        writeln!(
            out,
            "owed: nothing; every installed build may read the items its access list trusts it for"
        )
        .map_err(w)?;
    } else {
        for o in &due {
            writeln!(out, "owed: {}: {}", o.tenant, o.due_names()).map_err(w)?;
        }
        writeln!(
            out,
            "`{FIX}` in a terminal grants them (your login password once, no dialog)"
        )
        .map_err(w)?;
    }
    Ok(0)
}

/// Where apps go, for the read-only commands: as a run would put them, or
/// APP_DIR, else /Applications when there is no registry yet.
fn app_dir_of(ctx: &Ctx, m: &Manifest) -> PathBuf {
    match Registry::open_read(&ctx.klug_home) {
        Ok(reg) => layout::app_dir(ctx, m, &reg).0,
        Err(_) => ctx
            .var("APP_DIR")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/Applications")),
    }
}

/// `klug grant --fix [t…]`: grants every installed build of klug's
/// products (or of `t…`) the items it may not read yet, with the login
/// password asked once, at a terminal; the one command a run without the
/// password names. Says, and leaves to one Always Allow, an item that
/// trusts only an older certificate. `--keychain <file> --identity
/// <sha1>` are for tools/klug/scripts/grant-test.sh (a scratch keychain,
/// never the login one; the password from stdin).
fn fix(ctx: &Ctx, out: &mut dyn Write, args: &[String]) -> Result<i32> {
    let m = Manifest::load(&ctx.repo)?;
    let scratch_kc = opt(args, "--keychain");
    let mut names: Vec<String> = Vec::new();
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
        } else if a == "--keychain" || a == "--identity" {
            skip = true;
        } else if a.starts_with('-') {
            return Err(format!(
                "usage: klug grant --fix [product...]; unknown option {a}"
            ));
        } else {
            m.get(a)?;
            names.push(a.clone());
        }
    }
    if names.is_empty() {
        names = m.names();
    }
    let (path, sha1, name) = match &scratch_kc {
        Some(p) => (
            scratch_keychain(p, "grant --fix")?,
            Some(opt(args, "--identity").ok_or(
                "usage: klug grant --fix --keychain <file> --identity <sha1> [product...]",
            )?),
            "test identity".to_string(),
        ),
        None => {
            if !cfg!(target_os = "macos") || ctx.os != "macos" {
                writeln!(out, "klug grant --fix: no Keychain on {}", ctx.os).map_err(w)?;
                return Ok(0);
            }
            if layout::scratch(ctx) {
                writeln!(
                    out,
                    "klug grant --fix: KLUG_SCRATCH=1: no password, no grants"
                )
                .map_err(w)?;
                return Ok(1);
            }
            let name = m.identity();
            (
                keychain::login_keychain()?,
                ctx.probe.identity_sha1(&name),
                name,
            )
        }
    };
    let Some(sha1) = sha1 else {
        writeln!(
            out,
            "klug grant --fix: no valid {name} here, so there is nothing klug can grant (`klug identity create` makes it)"
        )
        .map_err(w)?;
        return Ok(1);
    };
    let kc = Keychain::open(&path)?;
    if kc.locked() == Some(true) {
        writeln!(
            out,
            "klug grant --fix: the keychain is locked, so no item's access can be read; nothing granted. Unlock it (log in, or open Keychain Access) and run `{FIX}` again"
        )
        .map_err(w)?;
        return Ok(1);
    }
    let app_dir = app_dir_of(ctx, &m);
    let owed = survey(ctx, &kc, &m, &app_dir, &sha1, &names);
    for o in &owed {
        if !o.untrusted.is_empty() {
            writeln!(out, "  {}", untrusted_line(&o.tenant, &o.untrusted)).map_err(w)?;
        }
        for f in &o.failed {
            writeln!(out, "  keychain: {}: {f}", o.tenant).map_err(w)?;
        }
    }
    let due: Vec<Owed> = owed.into_iter().filter(|o| !o.due.is_empty()).collect();
    if due.is_empty() {
        writeln!(
            out,
            "klug grant --fix: nothing owed; every installed build may already read its items"
        )
        .map_err(w)?;
        return Ok(0);
    }
    for o in &due {
        writeln!(out, "  owed: {}: {}", o.tenant, o.due_names()).map_err(w)?;
    }
    if scratch_kc.is_none() && !ctx.answers.terminal() {
        writeln!(
            out,
            "klug grant --fix: not a terminal, so no password is asked; run `{FIX}` in Terminal"
        )
        .map_err(w)?;
        return Ok(1);
    }
    let key = Some((sha1.as_str(), name.as_str()));
    let as_before = "nothing granted; macOS asks when each build first reads its items";
    let Some((pw, _)) =
        ask_checked_or(ctx, out, PROMPT, &kc, key, &items_of(&m, &names), as_before)
    else {
        writeln!(out, "klug grant --fix: nothing granted").map_err(w)?;
        return Ok(1);
    };
    let (lines, all) = grant_owed(&path, &pw, &due);
    for l in &lines {
        writeln!(out, "  {l}").map_err(w)?;
    }
    writeln!(
        out,
        "klug grant --fix: {}",
        if all {
            "done; no Keychain dialog for these builds"
        } else {
            "not everything was granted (above)"
        }
    )
    .map_err(w)?;
    Ok(if all { 0 } else { 1 })
}

/// `klug grant --serve --keychain <file> --identity <sha1> --tenant <t>
/// -- <command…>` (tools/klug/scripts/grant-test.sh): the grant service
/// against a scratch keychain, for one command. The keychain's password
/// is the first line on stdin. Never the login keychain.
fn serve(ctx: &Ctx, out: &mut dyn Write, args: &[String]) -> Result<i32> {
    let usage = "usage: klug grant --serve --keychain <file> --identity <sha1> --tenant <t> -- <command...>";
    let split = args.iter().position(|a| a == "--").ok_or(usage)?;
    let (opts, cmd) = (&args[..split], &args[split + 1..]);
    let (Some(kc_path), Some(leaf), Some(tenant)) = (
        opt(opts, "--keychain"),
        opt(opts, "--identity"),
        opt(opts, "--tenant"),
    ) else {
        return Err(usage.to_string());
    };
    if cmd.is_empty() {
        return Err(usage.to_string());
    }
    let kc_path = scratch_keychain(&kc_path, "grant --serve")?;
    let m = Manifest::load(&ctx.repo)?;
    let t = m.get(&tenant)?;
    let kc = Keychain::open(&kc_path)?;
    let pw = ctx.answers.secret().unwrap_or_default();
    let mut env: Vec<(String, String)> = Vec::new();
    // The same check as a real run: a write through `security -i`.
    let checked = match Verifier::find(&kc, Some((&leaf, "test identity")), &[Wanted::of(t)]) {
        Err(why) => {
            writeln!(
                out,
                "klug grant: nothing to check the password against ({why}); no grants"
            )
            .map_err(w)?;
            false
        }
        Ok(v) => match v.check(&pw) {
            Checked::Accepted => {
                writeln!(
                    out,
                    "klug grant: password checked (the Keychain accepted it for {})",
                    v.what()
                )
                .map_err(w)?;
                if let Some(d) = v.done() {
                    writeln!(out, "klug grant: {d}").map_err(w)?;
                }
                true
            }
            Checked::Refused => {
                writeln!(
                    out,
                    "klug grant: wrong password for {}: the Keychain did not accept it for {}; no grants",
                    kc_path.display(),
                    v.what()
                )
                .map_err(w)?;
                false
            }
            Checked::Failed(e) => {
                writeln!(
                    out,
                    "klug grant: could not check the password ({e}); no grants"
                )
                .map_err(w)?;
                false
            }
        },
    };
    let grants = if checked {
        codesign_key(out, &kc, &leaf, "test identity", &pw);
        let app_dir = ctx
            .var("APP_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| ctx.home.join("Applications"));
        let g = Grants::start(
            Password {
                pw,
                keychain: kc_path,
            },
            leaf,
            app_dir,
            temp_dirs(ctx),
        )?;
        g.enter(ctx, &tenant, t);
        env = g.env();
        Some(g)
    } else {
        None
    };
    out.flush().map_err(w)?;
    let mut c = std::process::Command::new(&cmd[0]);
    c.args(&cmd[1..]);
    ctx.child_env(&mut c);
    for (k, v) in &env {
        c.env(k, v);
    }
    let status = c.status().map_err(|e| format!("{}: {e}", cmd[0]))?;
    if let Some(g) = &grants {
        g.leave(ctx, out);
    }
    drop(grants);
    Ok(status.code().unwrap_or(1))
}

/// Whether klug runs as the installers' hook (`$KLUG_GRANT`, a link named
/// `klug-grant`): then it is `klug grant` whatever the arguments.
pub fn invoked_as_hook(argv0: &str) -> bool {
    Path::new(argv0).file_name().is_some_and(|n| n == LINK_NAME)
}

/// For main: the hook's or `klug grant <path>`'s work, with no checkout
/// needed. None when this is not a client call.
pub fn main_client(argv0: &str, args: &[String]) -> Option<i32> {
    let paths: &[String] = if invoked_as_hook(argv0) {
        args
    } else if args.first().map(String::as_str) == Some("grant")
        && !matches!(
            args.get(1).map(String::as_str),
            Some("--list" | "--setup" | "--fix" | "--serve")
        )
    {
        &args[1..]
    } else {
        return None;
    };
    Some(client(
        std::env::var(ENV_SOCK).ok(),
        paths,
        &mut std::io::stdout(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answers, probe::System};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    struct Lines(RefCell<VecDeque<String>>, bool);

    impl Answers for Lines {
        fn line(&self) -> Option<String> {
            self.0.borrow_mut().pop_front()
        }
        fn terminal(&self) -> bool {
            self.1
        }
    }

    fn ctx(answers: &[&str], terminal: bool) -> Ctx {
        let root = std::env::temp_dir().join(format!("klug-grant-unit-{}", std::process::id()));
        Ctx {
            repo: root.join("repo"),
            home: root.join("home"),
            klug_home: root.join("klughome"),
            env: Vec::new(),
            probe: Box::new(System),
            echo: false,
            os: "macos".to_string(),
            isolated: true,
            answers: Box::new(Lines(
                RefCell::new(answers.iter().map(|s| s.to_string()).collect()),
                terminal,
            )),
            overrides: Default::default(),
            run: Default::default(),
        }
    }

    const MANIFEST: &str = "[klug]\n[tenant.a]\nupstream='u'\ntag='v1.0.0'\nversion=['a']\ninstall=['x']\nkeychain=[['dev.test.a','db-key']]\n[tenant.b]\nupstream='u'\ntag='v1.0.0'\nversion=['b']\ninstall=['x']\n";

    #[test]
    fn an_empty_line_skips_and_means_no_grants() {
        let c = ctx(&[""], true);
        let mut out = Vec::new();
        let checked = RefCell::new(0);
        let pw = ask_password(&c, &mut out, PROMPT, &|_| {
            *checked.borrow_mut() += 1;
            Checked::Accepted
        });
        assert!(pw.is_none());
        assert_eq!(*checked.borrow(), 0, "nothing was checked");
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with(PROMPT), "{text}");
        assert!(text.contains("keychain: skipped"), "{text}");
    }

    /// What `security -i` says when the login keychain refuses the
    /// password (the user's run, 2026-11-24), and what it says when a
    /// write takes.
    const REFUSED: &str = "keychain: \"/Users/me/Library/Keychains/login.keychain-db\"\nclass: \"genp\"\nsecurity: SecKeychainItemSetAccessWithPassword: The user name or passphrase you entered is not correct.\nset-key-partition-list: returned 1\n";
    const TOOK: &str =
        "keychain: \"/Users/me/Library/Keychains/login.keychain-db\"\nclass: 0x00000010 \n";

    /// A check as Verifier::check makes it, with `security`'s answer made
    /// up from `right`: the write takes only for that password. Counts the
    /// writes.
    fn fake_check<'a>(right: &'a str, writes: &'a RefCell<usize>) -> impl Fn(&str) -> Checked + 'a {
        let want: Vec<String> = CODESIGN_PARTITIONS.iter().map(|p| p.to_string()).collect();
        move |pw: &str| {
            *writes.borrow_mut() += 1;
            let ran = if pw == right {
                Ok(keychain::Ran::of(true, TOOK, pw))
            } else {
                Ok(keychain::Ran::of(false, REFUSED, pw))
            };
            keychain::judge(&ran, Some(&want), &want)
        }
    }

    #[test]
    fn a_refused_password_asks_again_and_three_is_the_limit() {
        let writes = RefCell::new(0);
        let check = fake_check("s3cret pw", &writes);
        let c = ctx(&["wrong1", "wrong2", "s3cret pw"], true);
        let mut out = Vec::new();
        let pw = ask_password(&c, &mut out, PROMPT, &check);
        assert_eq!(pw.as_deref().map(String::as_str), Some("s3cret pw"));
        assert_eq!(*writes.borrow(), 3);
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches(PROMPT).count(), 3, "{text}");
        assert!(
            text.contains("the Keychain did not accept that password (2 more tries)")
                && text.contains("the Keychain did not accept that password (1 more try)"),
            "{text}"
        );
        assert!(
            !text.contains("s3cret") && !text.contains("wrong1"),
            "{text}"
        );

        // Three refusals: a fourth line is never read or tried.
        let writes = RefCell::new(0);
        let check = fake_check("never typed", &writes);
        let c = ctx(&["a", "b", "c", "never typed"], true);
        let mut out = Vec::new();
        assert!(ask_password(&c, &mut out, PROMPT, &check).is_none());
        assert_eq!(*writes.borrow(), 3);
        assert_eq!(c.answers.line().as_deref(), Some("never typed"));
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches(PROMPT).count(), 3, "{text}");
        assert!(text.contains("did not accept three passwords"), "{text}");
    }

    #[test]
    fn another_failure_is_reported_once_and_never_shows_the_password() {
        let pw = "pa ss\"w0rd";
        // security echoing the password back (it doesn't, but klug must
        // not show it if it did): only redacted error lines are kept.
        let raw = format!(
            "security: SecItemCopyMatching: The specified item could not be found in the keychain. ({pw})\nset-key-partition-list: returned 1\n"
        );
        let ran = keychain::Ran::of(false, &raw, pw);
        let writes = RefCell::new(0);
        let c = ctx(&[pw, "second"], true);
        let mut out = Vec::new();
        let got = ask_password(&c, &mut out, PROMPT, &|_| {
            *writes.borrow_mut() += 1;
            keychain::judge(&Ok(ran.clone()), None, &[])
        });
        assert!(got.is_none());
        assert_eq!(*writes.borrow(), 1, "not asked again");
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("could not check the password (security: SecItemCopyMatching"),
            "{text}"
        );
        assert!(text.contains("<password>"), "{text}");
        assert!(!text.contains("pa ss"), "{text}");
    }

    #[test]
    fn asked_only_at_a_terminal_for_products_with_items_and_never_scratch() {
        let m = Manifest::parse(MANIFEST).unwrap();
        let a = vec!["a".to_string()];
        let b = vec!["b".to_string()];
        let mac = cfg!(target_os = "macos");
        assert_eq!(wanted(&ctx(&[], true), &m, &a), mac);
        assert!(!wanted(&ctx(&[], false), &m, &a), "not a terminal");
        assert!(!wanted(&ctx(&[], true), &m, &b), "b has no items");
        let mut c = ctx(&[], true);
        c.env.push(("KLUG_SCRATCH".into(), "1".into()));
        assert!(!wanted(&c, &m, &a), "a scratch run");
        let mut c = ctx(&[], true);
        c.os = "linux".into();
        assert!(!wanted(&c, &m, &a), "linux");
        // Not asked means nothing is read from the terminal.
        let c = ctx(&["typed"], false);
        let mut out = Vec::new();
        assert!(Password::ask(&c, &mut out, &m, &a).is_none());
        assert!(out.is_empty());
    }

    #[test]
    fn the_path_allowlist() {
        let root = std::env::temp_dir().join(format!("klug-grant-allow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |p: &str| {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
            p
        };
        let tmp = root.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let scope = Scope {
            tenant: "kludge".into(),
            products: root.join("repo/products/kludge"),
            installed: vec![root.join("bin/kludge"), root.join("Apps/K.app")],
            tmp: vec![tmp.canonicalize().unwrap()],
            ..Scope::default()
        };
        for ok in [
            "repo/products/kludge/target/release/kludge",
            "repo/products/kludge/dist/K.app",
            "bin/kludge",
            "bin/kludge.new",
            "bin/.kludge.new",
            "Apps/.K.app.new",
            "tmp/kludge-stage.Ab12Cd/kludge",
        ] {
            assert!(scope.allowed(&mk(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "repo/products/pluck/target/release/pluck",
            "repo/products/kludge-other/kludge",
            "bin/pluck",
            "bin/kludge.old",
            "elsewhere/kludge",
            "tmp/pluck-stage.Ab12Cd/kludge",
            "tmp/kludge-stage.Ab12Cd/other",
            "tmp/kludge",
        ] {
            assert!(scope.allowed(&mk(bad)).is_err(), "{bad}");
        }
        // `..` can't climb out, a link is refused, and so is a missing path.
        let sneaky = root.join("repo/products/kludge/../pluck/target/release/pluck");
        assert!(scope.allowed(&sneaky).is_err());
        let link = root.join("repo/products/kludge/link");
        std::os::unix::fs::symlink(root.join("elsewhere/kludge"), &link).unwrap();
        assert!(scope.allowed(&link).is_err());
        assert!(scope.allowed(&root.join("bin/missing")).is_err());
        assert!(scope.allowed(Path::new("relative/kludge")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn summaries_name_what_needs_always_allow() {
        let mut s = Scope {
            tenant: "pluck".into(),
            wanted: Wanted {
                pairs: vec![("dev.dhishumb.pluck".into(), "db-key".into())],
                services: vec!["Pluck".into()],
                creators: vec![],
            },
            ..Scope::default()
        };
        assert!(s.summary()[0].contains("its installer asked for no grant"));
        s.requests = 2;
        s.granted.insert("dev.dhishumb.pluck db-key".into());
        s.covered.insert("dev.dhishumb.pluck db-key".into());
        // Another binary of the same run was not trusted by the db-key,
        // but one was: only the Secrets need Always Allow.
        s.untrusted.insert("dev.dhishumb.pluck db-key".into());
        s.untrusted.insert("Pluck 2".into());
        s.untrusted.insert("Pluck 995".into());
        let v = s.summary();
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[0].contains("granted dev.dhishumb.pluck db-key"), "{v:?}");
        assert!(
            v[1].contains("Pluck 2, Pluck 995 trust only an older certificate, so macOS will ask once when pluck next reads them: click Always Allow, not Allow"),
            "{v:?}"
        );
        let none = Scope::default();
        assert!(none.summary().is_empty());
    }

    #[test]
    fn the_hook_is_one_word_and_works_without_a_service() {
        assert!(invoked_as_hook("/var/folders/x/klug-grant-1-2/klug-grant"));
        assert!(!invoked_as_hook("/Users/me/klug"));
        let mut out = Vec::new();
        assert_eq!(client(None, &["/x".to_string()], &mut out), 0);
        assert!(String::from_utf8(out).unwrap().contains("nothing granted"));
        let mut out = Vec::new();
        assert_eq!(
            client(Some("/nonexistent/sock".into()), &["/x".into()], &mut out),
            0
        );
        assert!(String::from_utf8(out).unwrap().contains("nothing granted"));
    }

    fn build(id: &str, c: char) -> Build {
        Build {
            path: PathBuf::from(format!("/x/{id}")),
            id: id.to_string(),
            cdhash: c.to_string().repeat(40),
        }
    }

    fn seen(item: Item, partitions: Option<&[&str]>, trusts: &[usize]) -> Seen {
        Seen {
            item,
            partitions: partitions.map(|l| l.iter().map(|p| p.to_string()).collect()),
            trusts: trusts.to_vec(),
            writable: true,
            requirements: Vec::new(),
        }
    }

    #[test]
    fn what_installed_builds_are_owed() {
        let app = build("com.dhishumb.pluck", 'a');
        let old = format!("cdhash:{}", "9".repeat(40));
        let mine = app.pid();
        let mut inet = Item::generic("example.com", "me");
        inet.kind = Kind::Internet;
        let mut unwritable = seen(inet, Some(&["apple-tool:"]), &[0]);
        unwritable.writable = false;
        let items = [
            // A run with no password installed this build: owed.
            seen(
                Item::generic("dev.dhishumb.pluck", "db-key"),
                Some(&["apple-tool:", &old]),
                &[0],
            ),
            // Already granted.
            seen(
                Item::generic("dev.dhishumb.pluck", "other"),
                Some(&[&old, &mine]),
                &[0],
            ),
            // Trusts only an older certificate: the Always Allow case.
            seen(Item::generic("Pluck", "2"), Some(&[&old]), &[]),
            // No partition list: no partition check.
            seen(Item::generic("Pluck", "3"), None, &[0]),
            unwritable,
        ];
        let o = owed_of("pluck", std::slice::from_ref(&app), &items);
        assert_eq!(o.due.len(), 1, "{o:?}");
        let d = &o.due[0];
        assert_eq!(d.item.name(), "dev.dhishumb.pluck db-key");
        // The whole list is kept, in order, with the build's ID added.
        assert_eq!(
            d.list,
            vec!["apple-tool:".to_string(), old.clone(), mine.clone()]
        );
        assert_eq!(d.adds, vec![mine.clone()]);
        assert_eq!(
            d.who,
            vec![format!("com.dhishumb.pluck ({})", "a".repeat(8))]
        );
        assert_eq!(o.allowed, ["dev.dhishumb.pluck other", "Pluck 3"]);
        assert_eq!(o.untrusted, ["Pluck 2"]);
        assert_eq!(o.failed.len(), 1);
        assert!(
            o.failed[0].starts_with("example.com me: left alone"),
            "{o:?}"
        );
        assert_eq!(o.due_names(), "dev.dhishumb.pluck db-key");

        // Not installed here: nothing owed, nothing to click.
        let none = owed_of("pluck", &[], &items);
        assert!(none.due.is_empty() && none.untrusted.is_empty() && none.allowed.is_empty());

        // Two trusted builds (an app and a helper) missing from one item:
        // one write adds both, each once.
        let helper = build("ermine-cli", 'b');
        let both = [seen(
            Item::generic("dev.dhishumb.ermine", "db-key"),
            Some(&[]),
            &[0, 1, 0],
        )];
        let o = owed_of("ermine", &[app.clone(), helper.clone()], &both);
        assert_eq!(o.due[0].adds, vec![app.pid(), helper.pid()]);
        assert_eq!(o.due[0].list, vec![app.pid(), helper.pid()]);
        // A trust index past the builds is ignored, never a panic.
        let stray = [seen(Item::generic("s", "a"), Some(&[]), &[7])];
        assert_eq!(
            owed_of("t", std::slice::from_ref(&app), &stray).allowed,
            ["s a"]
        );
    }

    #[test]
    fn the_ending_names_one_command_for_owed_and_always_allow_only_for_old_certificates() {
        let o = Owed {
            tenant: "pluck".into(),
            due: vec![Due {
                item: Item::generic("dev.dhishumb.pluck", "db-key"),
                list: vec![],
                adds: vec![],
                who: vec![],
            }],
            ..Owed::default()
        };
        let l = owed_line(&o);
        assert!(l.contains("run `./klug grant --fix` in a terminal"), "{l}");
        assert!(l.contains("dev.dhishumb.pluck db-key"), "{l}");
        assert!(!l.contains("Always Allow"), "{l}");
        let one = untrusted_line("pluck", &["Pluck 2".to_string()]);
        assert!(
            one.contains("Pluck 2 trusts only an older certificate"),
            "{one}"
        );
        assert!(one.contains("click Always Allow, not Allow"), "{one}");
        let two = untrusted_line("pluck", &["Pluck 2".into(), "Pluck 995".into()]);
        assert!(two.contains("Pluck 2, Pluck 995 trust only"), "{two}");
        assert!(two.contains("next reads them"), "{two}");

        // With no password the ending gets the need and the one command.
        let c = ctx(&[], false);
        owed_needs(&c, std::slice::from_ref(&o));
        let run = c.run.borrow();
        assert!(run.has_need(l.strip_prefix("keychain: ").unwrap()));
        let lines = run.lines(&|_| None, 0).join("\n");
        assert!(lines.contains("next: ./klug grant --fix"), "{lines}");
    }

    #[test]
    fn settle_does_nothing_off_macos_or_in_a_scratch_run() {
        let m = Manifest::parse(MANIFEST).unwrap();
        let reg_dir =
            std::env::temp_dir().join(format!("klug-grant-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&reg_dir);
        let reg = Registry::open(&reg_dir).unwrap();
        let a = vec!["a".to_string()];
        let mut c = ctx(&["typed"], true);
        c.env.push(("KLUG_SCRATCH".into(), "1".into()));
        let mut out = Vec::new();
        settle(&c, &mut out, &m, &reg, &a, None, true);
        let mut c = ctx(&["typed"], true);
        c.os = "linux".into();
        settle(&c, &mut out, &m, &reg, &a, None, true);
        assert!(out.is_empty());
        assert_eq!(
            c.answers.line().as_deref(),
            Some("typed"),
            "nothing was asked"
        );
        let _ = std::fs::remove_dir_all(&reg_dir);
    }

    #[test]
    fn a_locked_keychain_is_unlocked_at_a_terminal_and_stops_a_run_without_one() {
        assert_eq!(lock_plan(Some(true), true), Lock::Unlock);
        assert_eq!(lock_plan(Some(true), false), Lock::Stop);
        for terminal in [true, false] {
            assert_eq!(lock_plan(Some(false), terminal), Lock::Go);
            assert_eq!(lock_plan(None, terminal), Lock::Go, "macOS doesn't say");
        }
        assert!(LOCKED_STOP.contains("security unlock-keychain"));
        assert!(STILL_LOCKED.contains("security unlock-keychain"));
    }

    #[test]
    fn the_lock_is_not_looked_at_off_macos_or_in_a_scratch_run() {
        let mut c = ctx(&["typed"], true);
        c.env.push(("KLUG_SCRATCH".into(), "1".into()));
        let mut out = Vec::new();
        assert_eq!(unlocked_first(&c, &mut out), Ok(None));
        let mut c = ctx(&["typed"], true);
        c.os = "linux".into();
        assert_eq!(unlocked_first(&c, &mut out), Ok(None));
        assert!(out.is_empty());
    }
}
