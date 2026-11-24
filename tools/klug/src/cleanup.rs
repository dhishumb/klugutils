//! `klug cleanup [--dry-run] [--all]`: what `klug migrate` leaves behind on
//! purpose, for a rollback, removed once the user is ready
//! (docs/plans/klug-cleanup.md):
//!
//! - the migrate backups (`<root>/backups/migrate-*`), once 7 days old
//!   (`--all`: the newer ones too);
//! - the old per-product signing certificates (macOS), once every installed
//!   binary and app is signed by the one identity;
//! - the products' scratch-store items in the Keychain (macOS): generic
//!   passwords of the products' services whose account is `<base>-<12 hex>`,
//!   never `db-key` or any other;
//! - the old-folder links (`~/.ply -> <root>/data/ply`), once no process of
//!   that product started before its move is running.
//!
//! It shows everything first, grouped, then asks once. Keychain deletes
//! run with Keychain dialogs off: one macOS would ask about is refused with
//! a code, never shown. Then klug asks the login keychain password once
//! (checked by a write, as `klug update` does), which unlocks the keychain,
//! and tries those again; what is still refused is left and named.
//!
//! `status`, `update` and `migrate` remind once a migrate backup is 7 days
//! old ([`reminder`]). Nothing is ever removed without the question.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::backups::{self, Backup};
use crate::grant;
use crate::identity;
use crate::keychain::{self, Deleted, Keychain, Wanted};
use crate::layout::{self, MIGRATE_ORDER};
use crate::manifest::Manifest;
use crate::probe::{Probe, Proc};
use crate::registry::Registry;
use crate::util::{Result, add_days, day_of, hostname, human, local_date, local_day, tilde};
use crate::{Ctx, flags};

/// A migrate backup is offered once it is this many days old.
pub const KEEP_DAYS: i64 = 7;

/// What klug asks when macOS refused a delete without a dialog.
pub const PROMPT: &str = "Login keychain password (usually your Mac login password; asked once so klug can delete what macOS refused without asking): ";

/// What happens to a refused delete without the password.
const LEFT: &str = "what macOS refused is left alone";

fn w(e: std::io::Error) -> String {
    e.to_string()
}

/// Remove it, or keep it and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Remove,
    Keep(String),
}

impl Verdict {
    fn removes(&self) -> bool {
        *self == Verdict::Remove
    }
}

// ------------------------------------------------------------- backups

/// `0 days` reads as "made today".
fn age_text(days: i64) -> String {
    match days {
        d if d <= 0 => "made today".to_string(),
        1 => "1 day old".to_string(),
        d => format!("{d} days old"),
    }
}

/// A migrate backup made on `made` (`2026-11-23`), seen on `today`: its age
/// in days and whether it goes. 7 days or more goes; a newer one goes only
/// with `--all`, and says until when it is kept.
pub fn backup_rule(made: &str, today: &str, all: bool) -> (Option<i64>, Verdict) {
    let (Some(m), Some(t)) = (day_of(made), day_of(today)) else {
        return (
            None,
            Verdict::Keep("its date can't be read from its name".to_string()),
        );
    };
    let age = t - m;
    if age >= KEEP_DAYS || all {
        return (Some(age), Verdict::Remove);
    }
    let until = add_days(made, KEEP_DAYS).unwrap_or_default();
    (
        Some(age),
        Verdict::Keep(format!("{}; kept until {until}", age_text(age))),
    )
}

/// The migrate backups (`migrate-*`), oldest first.
fn migrate_backups(ctx: &Ctx) -> Result<Vec<Backup>> {
    Ok(backups::list(ctx)?
        .into_iter()
        .filter(|b| b.name.starts_with("migrate-"))
        .collect())
}

/// The reminder line for these backups, (made, bytes), on `today`: None
/// until one is 7 days old.
pub fn reminder_line(made: &[(String, u64)], today: &str, os: &str) -> Option<String> {
    let t = day_of(today)?;
    let due: Vec<(i64, u64)> = made
        .iter()
        .filter_map(|(d, b)| day_of(d).map(|d| (t - d, *b)))
        .filter(|(age, _)| *age >= KEEP_DAYS)
        .collect();
    let oldest = due.iter().map(|(a, _)| *a).max()?;
    let bytes: u64 = due.iter().map(|(_, b)| b).sum();
    let also = if os == "macos" {
        " and the old certificates"
    } else {
        ""
    };
    Some(if due.len() == 1 {
        format!(
            "cleanup: the migrate backup is {oldest} days old ({}); `klug cleanup` removes it{also}",
            human(bytes)
        )
    } else {
        format!(
            "cleanup: {} migrate backups are {KEEP_DAYS} or more days old (the oldest {oldest} days, {} in all); `klug cleanup` removes them{also}",
            due.len(),
            human(bytes)
        )
    })
}

/// What `status`, `update` and `migrate` print at the end, once a migrate
/// backup is 7 days old.
pub fn reminder(ctx: &Ctx) -> Option<String> {
    let made: Vec<(String, u64)> = migrate_backups(ctx)
        .ok()?
        .into_iter()
        .map(|b| (b.date, b.bytes))
        .collect();
    reminder_line(&made, &local_date(), &ctx.os)
}

/// The day `klug cleanup` starts offering the newest migrate backup (today
/// + 7 when there is none): what `klug migrate`'s done message names.
pub fn due_date(ctx: &Ctx) -> String {
    let today = local_date();
    let newest = migrate_backups(ctx)
        .ok()
        .and_then(|v| {
            v.into_iter()
                .filter_map(|b| day_of(&b.date).map(|_| b.date))
                .max()
        })
        .unwrap_or(today.clone());
    add_days(&newest, KEEP_DAYS)
        .or_else(|| add_days(&today, KEEP_DAYS))
        .unwrap_or_default()
}

// -------------------------------------------------------- certificates

/// Each old identity found, and whether it goes: only when the one
/// identity is there and every installed binary and app signed by a
/// certificate is signed by it (`signs`: each signer's installed paths).
/// Otherwise each is kept, naming what still uses it or what is not on the
/// one identity yet. Unsigned and ad hoc code uses no certificate, so it
/// holds none back (Ermine's `~/.local/bin/ermine` is a wrapper script).
pub fn cert_rule(
    olds: &[String],
    one: &str,
    one_present: bool,
    signs: &std::collections::BTreeMap<String, Vec<String>>,
) -> Vec<(String, Verdict)> {
    let others: Vec<String> = signs
        .iter()
        .filter(|(s, _)| *s != one && *s != "unsigned" && *s != "adhoc")
        .flat_map(|(s, paths)| paths.iter().map(move |p| format!("{p} ({s})")))
        .collect();
    olds.iter()
        .filter(|o| o.as_str() != one)
        .map(|o| {
            let v = if !one_present {
                Verdict::Keep(format!("{one} is missing (`klug identity create`)"))
            } else if let Some(paths) = signs.get(o) {
                Verdict::Keep(format!("it still signs {}", paths.join(", ")))
            } else if !others.is_empty() {
                let shown: Vec<&str> = others.iter().take(3).map(String::as_str).collect();
                let more = if others.len() > 3 {
                    format!(" and {} more", others.len() - 3)
                } else {
                    String::new()
                };
                Verdict::Keep(format!(
                    "not every installed binary is signed by {one} yet: {}{more}",
                    shown.join(", ")
                ))
            } else {
                Verdict::Remove
            };
            (o.clone(), v)
        })
        .collect()
}

// ----------------------------------------------------------- Keychain

/// Where the Keychain work goes: the login keychain through the probe, or
/// (tools/klug/scripts/cleanup-test.sh) a scratch keychain file.
enum Keys<'a> {
    Login(&'a dyn Probe),
    Scratch {
        kc: Keychain,
        /// `--refuse-once`: each delete is refused the first time, as macOS
        /// would when it wants a dialog, so the password retry is tested.
        refuse_once: bool,
        refused: RefCell<BTreeSet<String>>,
    },
}

impl Keys<'_> {
    /// The code-signing identities' names.
    fn identities(&self) -> Result<Vec<String>> {
        match self {
            Keys::Login(p) => Ok(p.identities()?.into_iter().map(|(n, _)| n).collect()),
            Keys::Scratch { kc, .. } => Ok(kc.identities()?.into_iter().map(|(n, _)| n).collect()),
        }
    }

    fn scratch_items(&self, services: &[String]) -> Result<Vec<(String, String)>> {
        match self {
            Keys::Login(p) => p.scratch_items(services),
            Keys::Scratch { kc, .. } => {
                let mut v = Vec::new();
                for s in services {
                    for a in kc.generic_accounts(s)? {
                        v.push((s.clone(), a));
                    }
                }
                Ok(keychain::scratch_only(v))
            }
        }
    }

    /// The test's refusal, once per thing.
    fn refuse_first(&self, what: &str) -> Option<Deleted> {
        if let Keys::Scratch {
            refuse_once: true,
            refused,
            ..
        } = self
            && refused.borrow_mut().insert(what.to_string())
        {
            return Some(Deleted::Refused(
                "macOS wanted to ask (--refuse-once)".to_string(),
            ));
        }
        None
    }

    fn delete_item(&self, service: &str, account: &str) -> Deleted {
        if let Some(r) = self.refuse_first(&format!("item {service} {account}")) {
            return r;
        }
        match self {
            Keys::Login(p) => p.delete_item(service, account),
            Keys::Scratch { kc, .. } => kc.delete_scratch_item(service, account),
        }
    }

    fn delete_identity(&self, name: &str) -> Deleted {
        if let Some(r) = self.refuse_first(&format!("identity {name}")) {
            return r;
        }
        match self {
            Keys::Login(p) => p.delete_identity(name),
            Keys::Scratch { kc, .. } => {
                let ids = match kc.identities() {
                    Ok(v) => v,
                    Err(e) => return Deleted::Failed(e),
                };
                let sha1s: Vec<&String> = ids
                    .iter()
                    .filter(|(n, _)| n == name)
                    .map(|(_, h)| h)
                    .collect();
                match sha1s.as_slice() {
                    [h] => kc.delete_identity(h),
                    [] => Deleted::Failed(format!("no identity named {name}")),
                    _ => Deleted::Failed(format!("{name} names more than one identity")),
                }
            }
        }
    }

    /// Asks the keychain's password once, checked by a write (0.4.1's
    /// Verifier: the one identity's key, else a product item), which also
    /// unlocks it. True when it was accepted.
    fn password(&self, ctx: &Ctx, out: &mut dyn Write, m: &Manifest) -> bool {
        let one = m.identity();
        let items = grant::items_of(m, &m.names());
        match self {
            Keys::Login(p) => {
                if !ctx.answers.terminal() {
                    let _ = writeln!(out, "  keychain: no terminal, so no password is asked");
                    return false;
                }
                let Ok(kc) = keychain::login_keychain().and_then(|p| Keychain::open(&p)) else {
                    return false;
                };
                let sha1 = p.identity_sha1(&one);
                let key = sha1.as_deref().map(|s| (s, one.as_str()));
                grant::ask_checked_or(ctx, out, PROMPT, &kc, key, &items, LEFT).is_some()
            }
            Keys::Scratch { kc, .. } => {
                let sha1 = kc
                    .identities()
                    .ok()
                    .and_then(|v| v.into_iter().find(|(n, _)| *n == one).map(|(_, h)| h));
                let key = sha1.as_deref().map(|s| (s, one.as_str()));
                grant::ask_checked_or(ctx, out, PROMPT, kc, key, &items, LEFT).is_some()
            }
        }
    }
}

/// The services whose scratch accounts are offered: each product's
/// `keychain` and `keychain_services` services, without repeats.
fn services(m: &Manifest) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for n in m.names() {
        if let Ok(t) = m.get(&n) {
            for s in Wanted::of(t).generic_services() {
                if !v.contains(&s) {
                    v.push(s);
                }
            }
        }
    }
    v
}

// --------------------------------------------------------------- links

/// One old path that is a symlink.
pub struct Link {
    pub tenant: String,
    pub path: PathBuf,
    pub target: PathBuf,
    pub verdict: Verdict,
}

/// When `name`'s folder moved: its `migrated-at` (Ply's installer writes
/// it), else what klug recorded (`<t>_migrated_at`), else the end of the
/// migrate run that moved it, else the end of the whole migrate.
pub fn moved_at(reg: &Registry, name: &str, new: &Path) -> Result<Option<i64>> {
    if let Some(t) = std::fs::read_to_string(new.join("migrated-at"))
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
    {
        return Ok(Some(t));
    }
    if let Some(t) = reg
        .machine(&format!("{name}_migrated_at"))?
        .and_then(|s| s.parse().ok())
    {
        return Ok(Some(t));
    }
    for r in reg.runs()?.iter().rev() {
        if !r.command.starts_with("migrate") {
            continue;
        }
        if reg
            .steps(r.id)?
            .iter()
            .any(|s| s.tenant == name && s.result == "ok")
        {
            return Ok(Some(r.finished.unwrap_or(r.started)));
        }
    }
    Ok(reg.machine("migrated_at")?.and_then(|s| s.parse().ok()))
}

/// Whether `exe` (a process's executable) is one of the product's
/// binaries, or inside one of its apps.
fn of_product(exe: &str, bins: &[PathBuf], apps: &[PathBuf]) -> bool {
    let p = Path::new(exe);
    bins.iter().any(|b| p == b) || apps.iter().any(|a| p.starts_with(a))
}

/// The processes of `name` (klug.toml's binaries and apps, as written and
/// with links resolved) started at or before `moved`.
pub fn older(
    ctx: &Ctx,
    m: &Manifest,
    reg: &Registry,
    name: &str,
    moved: i64,
    procs: &[Proc],
) -> Vec<Proc> {
    let Ok(t) = m.get(name) else {
        return Vec::new();
    };
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    let with_real = |v: Vec<PathBuf>| -> Vec<PathBuf> {
        let mut all = v.clone();
        all.extend(v.iter().filter_map(|p| p.canonicalize().ok()));
        all
    };
    let bins = with_real(
        t.binaries
            .iter()
            .map(|b| layout::path(ctx, b, &app_dir))
            .collect(),
    );
    let apps = with_real(
        t.apps
            .iter()
            .map(|a| layout::path(ctx, a, &app_dir))
            .collect(),
    );
    procs
        .iter()
        .filter(|p| p.started <= moved && of_product(&p.exe, &bins, &apps))
        .cloned()
        .collect()
}

/// Whether `target` (a link's, made absolute) is inside `<root>/data/`.
fn into_data(ctx: &Ctx, target: &Path) -> bool {
    let data = ctx.klug_home.join("data");
    if target.starts_with(&data) {
        return true;
    }
    match (target.canonicalize(), data.canonicalize()) {
        (Ok(t), Ok(d)) => t.starts_with(d),
        _ => false,
    }
}

/// The products' old paths that are symlinks, and whether each goes.
pub fn links(ctx: &Ctx, m: &Manifest, reg: &Registry) -> Result<Vec<Link>> {
    let mut v = Vec::new();
    let mut procs: Option<Option<Vec<Proc>>> = None;
    for name in MIGRATE_ORDER {
        let Some(l) = layout::layout(ctx, name) else {
            continue;
        };
        for o in &l.old {
            let is_link = o
                .path
                .symlink_metadata()
                .is_ok_and(|md| md.file_type().is_symlink());
            if !is_link {
                continue;
            }
            let Ok(raw) = std::fs::read_link(&o.path) else {
                continue;
            };
            let target = match o.path.parent() {
                Some(parent) if raw.is_relative() => parent.join(&raw),
                _ => raw,
            };
            let shown = tilde(&o.path, &ctx.home);
            let verdict = if !into_data(ctx, &target) {
                Verdict::Keep(format!(
                    "it does not point into {}/data",
                    tilde(&ctx.klug_home, &ctx.home)
                ))
            } else if let Some(moved) = moved_at(reg, name, &l.new)? {
                let ps = procs.get_or_insert_with(|| ctx.probe.processes());
                match ps {
                    None => Verdict::Keep(
                        "couldn't list the running processes (ps) to see what may still use it"
                            .to_string(),
                    ),
                    Some(ps) => {
                        let old = older(ctx, m, reg, name, moved, ps);
                        if !old.is_empty() {
                            let named: Vec<String> = old
                                .iter()
                                .map(|p| {
                                    let exe = Path::new(&p.exe)
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| p.exe.clone());
                                    format!("{exe} {} started {}", p.pid, local_day(p.started))
                                })
                                .collect();
                            Verdict::Keep(format!(
                                "{}, before the migrate; {} may still use {shown}",
                                named.join(", "),
                                if old.len() == 1 { "it" } else { "they" }
                            ))
                        } else if name == "ply" {
                            ply_shells(ctx, m, moved, &shown)
                        } else {
                            Verdict::Remove
                        }
                    }
                }
            } else {
                Verdict::Keep(format!(
                    "klug can't tell when {name} moved, so not which processes are older"
                ))
            };
            v.push(Link {
                tenant: name.to_string(),
                path: o.path.clone(),
                target,
                verdict,
            });
        }
    }
    Ok(v)
}

/// Ply's shells outlive a plyd restart: plyd is asked whether any shell
/// from before the move still runs (as `klug migrate`'s cleanup does).
fn ply_shells(ctx: &Ctx, m: &Manifest, moved: i64, shown: &str) -> Verdict {
    let ply = m
        .tenant
        .get("ply")
        .and_then(|t| t.binaries.first())
        .map(|b| crate::util::expand(b, &ctx.home));
    let Some(ply) = ply.filter(|p| p.exists()) else {
        return Verdict::Remove;
    };
    match ctx.probe.ply_shells_before(&ply, moved + 1, &ctx.env) {
        Some(false) => Verdict::Remove,
        Some(true) => Verdict::Keep(format!(
            "shells from before the migrate still run under plyd and may use {shown}"
        )),
        None => Verdict::Keep(
            "couldn't ask plyd whether shells from before the migrate still run (`ply daemon shells` gave no answer)"
                .to_string(),
        ),
    }
}

// ------------------------------------------------------------- command

struct Options {
    dry: bool,
    all: bool,
    keychain: Option<PathBuf>,
    refuse_once: bool,
}

fn options(rest: &[String]) -> Result<Options> {
    let usage = "usage: klug cleanup [--dry-run] [--all]";
    let mut o = Options {
        dry: false,
        all: false,
        keychain: None,
        refuse_once: false,
    };
    let mut i = 0;
    let mut plain: Vec<String> = Vec::new();
    while i < rest.len() {
        match rest[i].as_str() {
            // Test-only (tools/klug/scripts/cleanup-test.sh): a scratch
            // keychain file instead of the login keychain, never the login
            // one.
            "--keychain" => {
                let p = rest.get(i + 1).ok_or(usage)?;
                o.keychain = Some(grant::scratch_keychain(p, "cleanup --keychain")?);
                i += 1;
            }
            "--refuse-once" => o.refuse_once = true,
            other => plain.push(other.to_string()),
        }
        i += 1;
    }
    let (fl, names) = flags(&plain, &["--dry-run", "--all"])?;
    if !names.is_empty() {
        return Err(usage.to_string());
    }
    if o.refuse_once && o.keychain.is_none() {
        return Err("--refuse-once needs --keychain (a scratch keychain)".to_string());
    }
    o.dry = fl.iter().any(|f| f == "--dry-run");
    o.all = fl.iter().any(|f| f == "--all");
    Ok(o)
}

fn line(out: &mut dyn Write, what: &str, v: &Verdict) -> Result<()> {
    match v {
        Verdict::Remove => writeln!(out, "  remove  {what}"),
        Verdict::Keep(why) => writeln!(out, "  keep    {what}: {why}"),
    }
    .map_err(w)
}

pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let o = options(rest)?;
    let m = Manifest::load(&ctx.repo)?;
    let reg = if o.dry {
        Registry::open_read(&ctx.klug_home)?
    } else {
        Registry::open(&ctx.klug_home)?
    };
    let keys = match &o.keychain {
        Some(p) => Some(Keys::Scratch {
            kc: Keychain::open(p)?,
            refuse_once: o.refuse_once,
            refused: RefCell::new(BTreeSet::new()),
        }),
        None if ctx.os == "macos" && !layout::scratch(ctx) => Some(Keys::Login(&*ctx.probe)),
        None => None,
    };
    let root = tilde(&ctx.klug_home, &ctx.home);
    writeln!(
        out,
        "klug cleanup: what the migrate kept for a rollback{}",
        if o.dry {
            " (--dry-run: nothing is removed)"
        } else {
            ""
        }
    )
    .map_err(w)?;

    // The migrate backups.
    let today = local_date();
    let backups: Vec<(Backup, Verdict)> = migrate_backups(ctx)?
        .into_iter()
        .map(|b| {
            let (_, v) = backup_rule(&b.date, &today, o.all);
            (b, v)
        })
        .collect();
    writeln!(out, "the migrate backups ({root}/backups):").map_err(w)?;
    if backups.is_empty() {
        writeln!(out, "  none").map_err(w)?;
    }
    for (b, v) in &backups {
        let what = format!("{}  {}", b.name, human(b.bytes));
        match v {
            Verdict::Remove => {
                let age = day_of(&b.date)
                    .zip(day_of(&today))
                    .map(|(m, t)| age_text(t - m))
                    .unwrap_or_default();
                writeln!(out, "  remove  {what}  ({age})").map_err(w)?
            }
            Verdict::Keep(why) => writeln!(out, "  keep    {what}  ({why})").map_err(w)?,
        }
    }
    if !o.all && backups.iter().any(|(_, v)| !v.removes()) {
        writeln!(
            out,
            "  (a backup is kept {KEEP_DAYS} days; `klug cleanup --all` removes the newer ones too)"
        )
        .map_err(w)?;
    }

    // The old certificates and the scratch items.
    let mut certs: Vec<(String, Verdict)> = Vec::new();
    let mut items: Vec<(String, String)> = Vec::new();
    if let Some(k) = &keys {
        let where_ = match &o.keychain {
            Some(p) => p.display().to_string(),
            None => "login keychain".to_string(),
        };
        let one = m.identity();
        writeln!(out, "the old signing certificates ({where_}):").map_err(w)?;
        match k.identities() {
            Ok(names) => {
                let olds: Vec<String> = m
                    .old_identities()
                    .into_iter()
                    .filter(|n| names.contains(n))
                    .collect();
                let signs = identity::signers(ctx, &m)?;
                certs = cert_rule(&olds, &one, names.contains(&one), &signs);
                if certs.is_empty() {
                    writeln!(out, "  none").map_err(w)?;
                }
                for (n, v) in &certs {
                    line(out, n, v)?;
                }
            }
            Err(e) => writeln!(out, "  couldn't list them ({e}); none removed").map_err(w)?,
        }
        writeln!(
            out,
            "test leftovers in the Keychain (scratch accounts, <base>-<12 hex>, of the products' services):"
        )
        .map_err(w)?;
        match k.scratch_items(&services(&m)) {
            Ok(v) => {
                items = v;
                if items.is_empty() {
                    writeln!(out, "  none").map_err(w)?;
                }
                for (s, a) in &items {
                    line(out, &format!("{s} {a}"), &Verdict::Remove)?;
                }
            }
            Err(e) => writeln!(out, "  couldn't list them ({e}); none removed").map_err(w)?,
        }
    } else if ctx.os == "macos" {
        writeln!(
            out,
            "the old certificates and Keychain leftovers: left alone (KLUG_SCRATCH=1)"
        )
        .map_err(w)?;
    }

    // The old-folder links.
    let links = links(ctx, &m, &reg)?;
    writeln!(out, "the old-folder links:").map_err(w)?;
    if links.is_empty() {
        writeln!(out, "  none").map_err(w)?;
    }
    for l in &links {
        line(
            out,
            &format!(
                "{} -> {}",
                tilde(&l.path, &ctx.home),
                tilde(&l.target, &ctx.home)
            ),
            &l.verdict,
        )?;
    }

    let n_backups = backups.iter().filter(|(_, v)| v.removes()).count();
    let n_certs = certs.iter().filter(|(_, v)| v.removes()).count();
    let n_items = items.len();
    let n_links = links.iter().filter(|l| l.verdict.removes()).count();
    let total = n_backups + n_certs + n_items + n_links;
    if total == 0 {
        writeln!(out, "klug cleanup: nothing to remove").map_err(w)?;
        return Ok(0);
    }
    let mut parts = Vec::new();
    for (n, one, many) in [
        (n_backups, "backup", "backups"),
        (n_certs, "certificate", "certificates"),
        (n_items, "Keychain item", "Keychain items"),
        (n_links, "link", "links"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {}", if n == 1 { one } else { many }));
        }
    }
    writeln!(out, "to remove: {}", parts.join(", ")).map_err(w)?;
    if o.dry {
        writeln!(out, "klug cleanup --dry-run: nothing was removed").map_err(w)?;
        return Ok(0);
    }
    if n_certs + n_items > 0 {
        writeln!(
            out,
            "Keychain deletes run with dialogs off: if macOS refuses one (it would have asked), klug asks your login keychain password once and tries again; what is still refused is left and named."
        )
        .map_err(w)?;
    }
    if !ctx.confirm(out, "Remove these?") {
        writeln!(out, "klug cleanup: nothing removed").map_err(w)?;
        return Ok(0);
    }

    let run = reg.start_run(&hostname(), "cleanup")?;
    let mut removed = 0;
    for (b, v) in &backups {
        if !v.removes() {
            continue;
        }
        match backups::remove(&b.path) {
            Ok(()) => {
                removed += 1;
                writeln!(out, "  removed {} ({})", b.name, human(b.bytes)).map_err(w)?;
            }
            Err(e) => writeln!(out, "  could not remove {}: {e}", b.name).map_err(w)?,
        }
    }
    for l in links.iter().filter(|l| l.verdict.removes()) {
        let shown = tilde(&l.path, &ctx.home);
        // Checked again right before: still a link, still into data/.
        let still = l
            .path
            .symlink_metadata()
            .is_ok_and(|md| md.file_type().is_symlink())
            && std::fs::read_link(&l.path).is_ok_and(|t| {
                let t = match l.path.parent() {
                    Some(p) if t.is_relative() => p.join(t),
                    _ => t,
                };
                into_data(ctx, &t)
            });
        if !still {
            writeln!(out, "  kept {shown}: it changed since it was listed").map_err(w)?;
            continue;
        }
        match std::fs::remove_file(&l.path) {
            Ok(()) => {
                removed += 1;
                if l.tenant == "ply" {
                    reg.set_machine("ply_link", "removed")?;
                }
                writeln!(out, "  removed the {shown} link").map_err(w)?;
            }
            Err(e) => writeln!(out, "  could not remove {shown}: {e}").map_err(w)?,
        }
    }
    if let Some(k) = &keys {
        let mut refused_items: Vec<(String, String)> = Vec::new();
        for (s, a) in &items {
            match k.delete_item(s, a) {
                Deleted::Done => {
                    removed += 1;
                    writeln!(out, "  removed {s} {a}").map_err(w)?;
                }
                Deleted::Refused(e) => {
                    writeln!(out, "  not yet removed {s} {a}: {e}").map_err(w)?;
                    refused_items.push((s.clone(), a.clone()));
                }
                Deleted::Failed(e) => {
                    writeln!(out, "  could not remove {s} {a}: {e}").map_err(w)?
                }
            }
        }
        let names: Vec<String> = certs
            .iter()
            .filter(|(_, v)| v.removes())
            .map(|(n, _)| n.clone())
            .collect();
        let left = identity::remove(out, &names, &m.identity(), &|n| k.delete_identity(n))?;
        removed += names.len() - left.len();
        let mut refused_certs: Vec<String> = left
            .into_iter()
            .filter(|(_, d)| matches!(d, Deleted::Refused(_)))
            .map(|(n, _)| n)
            .collect();
        if !refused_items.is_empty() || !refused_certs.is_empty() {
            writeln!(
                out,
                "macOS refused {} delete{} without asking; with your login keychain password klug tries again",
                refused_items.len() + refused_certs.len(),
                if refused_items.len() + refused_certs.len() == 1 { "" } else { "s" }
            )
            .map_err(w)?;
            if k.password(ctx, out, &m) {
                for (s, a) in std::mem::take(&mut refused_items) {
                    match k.delete_item(&s, &a) {
                        Deleted::Done => {
                            removed += 1;
                            writeln!(out, "  removed {s} {a}").map_err(w)?;
                        }
                        Deleted::Refused(e) | Deleted::Failed(e) => {
                            writeln!(out, "  left {s} {a}: {e}").map_err(w)?;
                            refused_items.push((s, a));
                        }
                    }
                }
                let again = std::mem::take(&mut refused_certs);
                let left = identity::remove(out, &again, &m.identity(), &|n| k.delete_identity(n))?;
                removed += again.len() - left.len();
                refused_certs = left.into_iter().map(|(n, _)| n).collect();
            }
            for (s, a) in &refused_items {
                writeln!(
                    out,
                    "  left alone: {s} {a} (macOS would ask; Keychain Access removes it)"
                )
                .map_err(w)?;
            }
            for n in &refused_certs {
                writeln!(out, "  left alone: {n} (macOS would ask; `klug identity retire` or Keychain Access removes it)").map_err(w)?;
            }
        }
    }
    let result = if removed == total { "ok" } else { "some left" };
    reg.finish_run(run, result)?;
    writeln!(out, "klug cleanup: removed {removed} of {total}").map_err(w)?;
    if n_certs > 0 && removed > 0 {
        writeln!(
            out,
            "  (the certificates' trust settings stay: harmless, and macOS asks a password in a dialog to change them)"
        )
        .map_err(w)?;
    }
    Ok(if removed == total { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn backups_are_kept_seven_days_unless_all() {
        let (age, v) = backup_rule("2026-11-23", "2026-11-29", false);
        assert_eq!(age, Some(6));
        assert_eq!(
            v,
            Verdict::Keep("6 days old; kept until 2026-11-30".to_string())
        );
        assert_eq!(
            backup_rule("2026-11-23", "2026-11-26", false).1,
            Verdict::Keep("3 days old; kept until 2026-11-30".to_string())
        );
        assert_eq!(
            backup_rule("2026-11-23", "2026-11-30", false),
            (Some(7), Verdict::Remove)
        );
        assert_eq!(
            backup_rule("2026-11-23", "2026-11-24", true),
            (Some(1), Verdict::Remove)
        );
        assert!(matches!(
            backup_rule("2026-11-xx", "2026-11-24", true).1,
            Verdict::Keep(_)
        ));
    }

    #[test]
    fn the_reminder_appears_at_seven_days_not_six() {
        let b = vec![("2026-11-23".to_string(), 797_470_720u64)];
        assert_eq!(reminder_line(&b, "2026-11-29", "macos"), None);
        assert_eq!(
            reminder_line(&b, "2026-11-30", "macos").as_deref(),
            Some(
                "cleanup: the migrate backup is 7 days old (797.5 MB); `klug cleanup` removes it and the old certificates"
            )
        );
        assert_eq!(
            reminder_line(&b, "2026-12-01", "linux").as_deref(),
            Some("cleanup: the migrate backup is 8 days old (797.5 MB); `klug cleanup` removes it")
        );
        let two = vec![
            ("2026-11-01".to_string(), 1000u64),
            ("2026-11-20".to_string(), 1000u64),
            ("2026-11-29".to_string(), 1000u64),
        ];
        let l = reminder_line(&two, "2026-11-30", "macos").unwrap();
        assert!(l.starts_with("cleanup: 2 migrate backups are 7 or more days old (the oldest 29 days, 2.0 KB in all)"), "{l}");
        assert_eq!(reminder_line(&[], "2026-11-30", "macos"), None);
    }

    #[test]
    fn a_certificate_still_signing_is_kept_and_named() {
        let olds = vec!["ply-codesign".to_string(), "pyre-codesign".to_string()];
        let one = "klugutils-codesign";
        let mut signs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        signs.insert(one.to_string(), vec!["~/.local/bin/kludge".to_string()]);
        // A wrapper script and an ad hoc build use no certificate.
        signs.insert(
            "unsigned".to_string(),
            vec!["~/.local/bin/ermine".to_string()],
        );
        signs.insert("adhoc".to_string(), vec!["~/.local/bin/yoink".to_string()]);
        // Everything on the one identity: both go.
        assert!(
            cert_rule(&olds, one, true, &signs)
                .iter()
                .all(|(_, v)| v.removes())
        );
        // Without the one identity: none.
        assert!(
            cert_rule(&olds, one, false, &signs)
                .iter()
                .all(|(_, v)| !v.removes())
        );
        // ply-codesign still signs plyd: it says so, and pyre's is kept too,
        // naming the binary not yet moved.
        signs.insert(
            "ply-codesign".to_string(),
            vec!["~/.local/bin/plyd".to_string()],
        );
        let r = cert_rule(&olds, one, true, &signs);
        assert_eq!(
            r[0].1,
            Verdict::Keep("it still signs ~/.local/bin/plyd".to_string())
        );
        assert_eq!(
            r[1].1,
            Verdict::Keep(
                "not every installed binary is signed by klugutils-codesign yet: ~/.local/bin/plyd (ply-codesign)"
                    .to_string()
            )
        );
        // The one identity is never offered, even if listed as old.
        let with_one = vec![one.to_string()];
        assert!(cert_rule(&with_one, one, true, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn only_scratch_accounts_are_offered() {
        let v = keychain::scratch_only(vec![
            ("dev.dhishumb.ply".into(), "db-key".into()),
            ("dev.dhishumb.ply".into(), "db-key-0123456789ab".into()),
            ("dev.dhishumb.ermine".into(), "cookies-aaaaaaaaaaaa".into()),
            ("dev.dhishumb.ermine".into(), "cookies".into()),
            ("Pluck".into(), "17".into()),
            ("Pluck".into(), "17-0123456789ab".into()),
            ("dev.dhishumb.ply".into(), "db-key-0123456789AB".into()),
            ("dev.dhishumb.ply".into(), "db-key-0123456789a".into()),
        ]);
        assert_eq!(
            v,
            [
                (
                    "dev.dhishumb.ply".to_string(),
                    "db-key-0123456789ab".to_string()
                ),
                (
                    "dev.dhishumb.ermine".to_string(),
                    "cookies-aaaaaaaaaaaa".to_string()
                ),
                ("Pluck".to_string(), "17-0123456789ab".to_string()),
            ]
        );
    }

    #[test]
    fn a_process_of_the_product_is_matched_by_binary_or_app() {
        let bins = vec![PathBuf::from("/h/.local/bin/plyd")];
        let apps = vec![PathBuf::from("/Applications/Pluck.app")];
        assert!(of_product("/h/.local/bin/plyd", &bins, &apps));
        assert!(of_product(
            "/Applications/Pluck.app/Contents/MacOS/pluck",
            &bins,
            &apps
        ));
        assert!(!of_product("/h/.local/bin/plyd2", &bins, &apps));
        assert!(!of_product("/Applications/Pluck.app2/x", &bins, &apps));
        assert!(!of_product("/bin/zsh", &bins, &apps));
    }
}
