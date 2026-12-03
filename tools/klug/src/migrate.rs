//! `klug migrate [products...]` and `klug plan migrate`: once per machine,
//! each installed product's folder moves into `<root>/data/<t>` through its
//! own installer's `--migrate` (docs/plans/klug-migrate.md, Design 4 and
//! "Settled while planning the build").
//!
//! 1. Detect what is installed (version commands, old and new folders).
//! 2. Preflight; nothing changes if any check fails: a `klug-*` tag, every
//!    selected product builds (klug.toml `build`), disk space for the
//!    backup, the signing identity, a snapshot.
//! 3. Copy the old recovery.pub to `<root>/recovery.pub` (mode 600).
//! 4. Back up each product's old folders to
//!    `<root>/backups/migrate-<date>[-n]/<t>.tar` (mode 600; Kludge's
//!    `models/` left out).
//! 5. Run each installer's `--migrate` in [`MIGRATE_ORDER`], stopping at the
//!    first failure. A second run carries on: moved products are skipped.
//! 6. `klug verify` against the snapshot (moves, signatures, rebuilt
//!    binaries and klug's own upgrades are expected).
//! 7. Cleanup, once verify passes and every installed product is moved:
//!    empty old folders, stale sockets in them, `.prev` leftovers, the old
//!    recovery.pub, Ply's `~/.ply` symlink when plyd says it is safe.
//!    Backups are kept.
//! 8. The run, its steps and logs are in the registry and `<root>/logs/`.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::grant;
use crate::install::{
    Exit, WAITING, clean, installer_env, kept, record_ok, run_installer, run_installer_exit,
    say_waiting, session_env, waiting_outcome,
};
use crate::layout::{self, Layout, MIGRATE_ORDER};
use crate::live::{self, Info, git};
use crate::manifest::Manifest;
use crate::plyrestart;
use crate::probe::SecretService;
use crate::registry::{Registry, Step};
use crate::snapshot;
use crate::summary::Outcome as Said;
use crate::util::{
    Result, dir_size, free_bytes, hostname, human, local_date, now_secs, private_dir, set_mode,
    tilde, walk, write_private,
};
use crate::{Ctx, flags, identity};

/// What migrate does with one product.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// In `data/<t>` and current: skipped.
    Migrated,
    /// Its old folder(s) move into `data/<t>`.
    Pending,
    /// In `data/<t>` already but not the current build: `--migrate` (which
    /// then acts as `--upgrade`) brings it up to date.
    Upgrade,
    /// Installed, with no folder yet: `data/<t>` is made, then `--migrate`.
    Fresh,
    /// Old and new folders both there: klug won't guess which is current.
    Conflict(String),
    /// Left alone, and why.
    Skip(String),
}

/// One product as migrate sees it.
pub struct Item {
    pub name: String,
    pub layout: Layout,
    pub installed: Option<String>,
    pub state: State,
}

impl Item {
    fn work(&self) -> bool {
        matches!(self.state, State::Pending | State::Upgrade | State::Fresh)
    }

    fn what(&self, home: &Path) -> String {
        let olds: Vec<String> = self
            .layout
            .present()
            .iter()
            .map(|p| tilde(p, home))
            .collect();
        let new = tilde(&self.layout.new, home);
        match &self.state {
            State::Migrated => format!("in {new}, current: skipped"),
            State::Pending => format!("moves {} -> {new}", olds.join(" + ")),
            State::Upgrade => format!("in {new} already; --migrate upgrades it"),
            State::Fresh => format!("no folder yet: {new} is made first"),
            State::Conflict(why) | State::Skip(why) => why.clone(),
        }
    }
}

/// The products migrate looks at, in [`MIGRATE_ORDER`]; `only` narrows it.
pub fn detect(ctx: &Ctx, m: &Manifest, reg: &Registry, only: &[String]) -> Result<Vec<Item>> {
    for n in only {
        let t = m.get(n)?;
        if layout::product(n).is_none() {
            return Err(format!(
                "{n} is not one of the seven products; nothing to migrate"
            ));
        }
        if !t.allowed_on(&ctx.os) {
            return Err(format!(
                "{n} is not for {} (platforms in klug.toml)",
                ctx.os
            ));
        }
    }
    let mut items = Vec::new();
    for name in MIGRATE_ORDER {
        let Some(t) = m.tenant.get(name) else {
            continue;
        };
        let named = only.iter().any(|n| n == name);
        if (!only.is_empty() && !named) || !t.allowed_on(&ctx.os) {
            continue;
        }
        let Some(layout) = layout::layout(ctx, name) else {
            continue;
        };
        let info = Info::gather(ctx, reg, name, t)?;
        let installed = info.installed.clone();
        let current = installed.as_deref() == Some(t.pin())
            || (info.recorded() && info.changed() == Some(false));
        let present = layout.present();
        let shown: Vec<String> = present.iter().map(|p| tilde(p, &ctx.home)).collect();
        let new = layout.new_exists();
        let state = if !present.is_empty() && new {
            State::Conflict(format!(
                "both {} and {} exist: move one aside, then run migrate again",
                shown.join(" + "),
                tilde(&layout.new, &ctx.home)
            ))
        } else if !named && !info.selected && (installed.is_some() || !present.is_empty()) {
            State::Skip(format!(
                "not selected here; `klug migrate {name}` moves it anyway"
            ))
        } else if !present.is_empty() {
            if installed.is_some() || named {
                State::Pending
            } else {
                State::Skip(format!(
                    "not installed, but {} is there; `klug migrate {name}` installs it and moves the folder",
                    shown.join(" + ")
                ))
            }
        } else if new {
            match (&installed, current) {
                (Some(_), true) => State::Migrated,
                (Some(_), false) => State::Upgrade,
                (None, _) if named => State::Upgrade,
                (None, _) => State::Skip("not installed".to_string()),
            }
        } else if installed.is_some() || named {
            State::Fresh
        } else {
            State::Skip("not installed".to_string())
        };
        items.push(Item {
            name: name.to_string(),
            layout,
            installed,
            state,
        });
    }
    Ok(items)
}

/// The products whose binary is installed but whose folder has not moved:
/// cleanup waits for them (they still read the old recovery.pub).
pub fn unmigrated(ctx: &Ctx, m: &Manifest) -> Result<Vec<String>> {
    let mut v = Vec::new();
    for name in MIGRATE_ORDER {
        let Some(t) = m.tenant.get(name) else {
            continue;
        };
        if !t.allowed_on(&ctx.os) || live::installed_version(ctx, t).is_none() {
            continue;
        }
        if let Some(l) = layout::layout(ctx, name)
            && !l.migrated()
        {
            v.push(name.to_string());
        }
    }
    Ok(v)
}

/// The flags that let an unreleased checkout install anyway.
pub const ALLOW_UNRELEASED: [&str; 2] = ["--allow-unreleased", "--allow-untagged"];

/// Whether this checkout is one to install from: `main`, or exactly at a
/// `klug-*` tag (an older release, detached or not), with no uncommitted
/// change to what klug builds (products/, tools/, klug.toml, the shim;
/// untracked files never count). Never asks the network. `Ok` says where
/// (`main at 1a2b3c4`, `at klug-2026.11.27.2`); `Err` why not, with the
/// git command that fixes it.
pub fn check_release(ctx: &Ctx) -> std::result::Result<String, String> {
    let tag = git(
        ctx,
        &[
            "describe",
            "--tags",
            "--exact-match",
            "--match",
            "klug-*",
            "HEAD",
        ],
    )
    .ok();
    let branch = git(ctx, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok();
    let short = git(ctx, &["rev-parse", "--short", "HEAD"]).map_err(|e| e.to_string())?;
    let at = match (&tag, branch.as_deref()) {
        (_, Some("main")) => format!("main at {short}"),
        (Some(t), _) => format!("at {t}"),
        (None, Some(b)) => {
            return Err(format!(
                "HEAD is on branch {b}, not main: main is what installs (`git checkout main`)"
            ));
        }
        (None, None) => {
            return Err(format!(
                "HEAD is detached at {short}, neither on main nor at a klug-* tag (`git checkout main`)"
            ));
        }
    };
    let dirty = git(
        ctx,
        &[
            "status",
            "--porcelain",
            "--untracked-files=no",
            "--",
            "products",
            "tools",
            "klug.toml",
            "klug",
        ],
    )
    .map_err(|e| e.to_string())?;
    if dirty.is_empty() {
        Ok(at)
    } else {
        Err(format!(
            "{at}, with uncommitted changes under products/, tools/ or klug.toml (`git status` lists them; `git stash` sets them aside)"
        ))
    }
}

/// The recovery recipient's move: what is to do.
enum Recovery {
    /// No old file: nothing to copy.
    Nothing,
    /// Copy old to new.
    Copy(PathBuf, PathBuf),
    /// The new one is there (and the old one, if still there, is the same).
    Done,
    /// A different `<root>/recovery.pub` is there: never overwritten.
    Conflict(PathBuf, PathBuf),
}

fn recovery(ctx: &Ctx) -> Recovery {
    let (old, new) = layout::recovery_pub(ctx);
    let Some(old) = old.filter(|o| o.is_file()) else {
        return if new.is_file() {
            Recovery::Done
        } else {
            Recovery::Nothing
        };
    };
    if !new.exists() {
        return Recovery::Copy(old, new);
    }
    match (std::fs::read(&old), std::fs::read(&new)) {
        (Ok(a), Ok(b)) if a == b => Recovery::Done,
        _ => Recovery::Conflict(old, new),
    }
}

/// The first free name: `<prefix>-<date>`, then `-2`, `-3`, ...
pub(crate) fn free_name(exists: impl Fn(&str) -> bool, prefix: &str) -> String {
    let base = format!("{prefix}-{}", local_date());
    if !exists(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|n| !exists(n))
        .unwrap_or(base)
}

/// The snapshot migrate verifies against: the one its first run took, else
/// a new `migrate-<date>[-n]`. (name, already taken)
fn snapshot_name(ctx: &Ctx, reg: &Registry) -> Result<(String, bool)> {
    if let Some(n) = reg.machine("migrate_snapshot")?
        && snapshot::exists(ctx, &n)
    {
        return Ok((n, true));
    }
    Ok((free_name(|n| snapshot::exists(ctx, n), "migrate"), false))
}

/// The paths a product's backup leaves out.
fn excludes(m: &Manifest, it: &Item) -> Vec<PathBuf> {
    m.tenant
        .get(&it.name)
        .map(|t| it.layout.excludes(&t.backup_exclude))
        .unwrap_or_default()
}

/// What the backups need: the bytes in the old folders, without what each
/// product's `backup_exclude` leaves out.
fn backup_bytes(m: &Manifest, items: &[&Item]) -> u64 {
    items
        .iter()
        .map(|it| {
            let ex = excludes(m, it);
            it.layout
                .present()
                .iter()
                .map(|p| dir_size(p, &ex))
                .sum::<u64>()
        })
        .sum()
}

/// Room asked for besides the backup itself.
const DISK_SLACK: u64 = 256 * 1024 * 1024;

/// Archives the product's old folders into `<dir>/<name>.tar`, mode 600,
/// leaving out sockets and its excludes. The paths in it are relative to
/// the home (or to `/` for a folder outside it).
pub fn backup(
    ctx: &Ctx,
    dir: &Path,
    name: &str,
    l: &Layout,
    excludes: &[PathBuf],
) -> Result<Option<PathBuf>> {
    let present = l.present();
    if present.is_empty() {
        return Ok(None);
    }
    let base = if present.iter().all(|p| p.starts_with(&ctx.home)) {
        ctx.home.clone()
    } else {
        PathBuf::from("/")
    };
    let mut list: Vec<u8> = Vec::new();
    for p in &present {
        for (f, _) in walk(p, excludes)? {
            let rel = f.strip_prefix(&base).map_err(|e| e.to_string())?;
            list.extend_from_slice(rel.as_os_str().as_encoded_bytes());
            list.push(0);
        }
    }
    let listfile = dir.join(format!(".{name}.list"));
    write_private(&listfile, &list)?;
    let tar = dir.join(format!("{name}.tar"));
    let mut cmd = std::process::Command::new("tar");
    cmd.arg("-cf")
        .arg(&tar)
        .arg("-C")
        .arg(&base)
        .args(["--null", "--no-recursion", "-T"])
        .arg(&listfile)
        // No AppleDouble `._` entries for extended attributes.
        .env("COPYFILE_DISABLE", "1");
    let res = crate::util::capture(cmd, std::time::Duration::from_secs(3600));
    let _ = std::fs::remove_file(&listfile);
    match res {
        Ok((true, _)) => {}
        Ok((false, text)) => return Err(format!("tar for {name}: {}", text.trim())),
        Err(e) => return Err(format!("tar for {name}: {e}")),
    }
    set_mode(&tar, 0o600)?;
    Ok(Some(tar))
}

/// Writes to the terminal and to klug's own log for the run.
struct Tee<'a> {
    out: &'a mut dyn Write,
    log: Option<File>,
}

impl Write for Tee<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.write_all(buf)?;
        if let Some(f) = self.log.as_mut() {
            let _ = f.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

fn w(e: std::io::Error) -> String {
    e.to_string()
}

fn show_items(out: &mut dyn Write, ctx: &Ctx, items: &[Item]) -> Result<()> {
    if items.is_empty() {
        writeln!(out, "  (no product to look at)").map_err(w)?;
    }
    for it in items {
        writeln!(
            out,
            "  {:<7} {:<14} {}",
            it.name,
            it.installed.as_deref().unwrap_or("not installed"),
            it.what(&ctx.home)
        )
        .map_err(w)?;
    }
    Ok(())
}

/// The command line an installer runs with, as printed.
fn shown_command(t: &crate::manifest::Tenant, env: &[(String, String)]) -> String {
    let mut vars: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    vars.push("KLUG=1".to_string());
    format!("{} {}", vars.join(" "), t.migrate_command().join(" "))
}

/// A regular file someone may run.
fn is_program(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Linux, `plan migrate`'s preflight: the session every installer gets,
/// whether a Secret Service is on its bus, and whether a keyring prompt
/// could show.
fn plan_session(ctx: &Ctx, out: &mut dyn Write) -> Result<()> {
    let env = session_env(ctx);
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let shown: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    writeln!(
        out,
        "  session: each installer gets {}",
        if shown.is_empty() {
            "nothing (no XDG_RUNTIME_DIR, no session bus, no DISPLAY)".to_string()
        } else {
            shown.join(" ")
        }
    )
    .map_err(w)?;
    if get("XDG_RUNTIME_DIR").is_none() {
        writeln!(
            out,
            "  session: no XDG_RUNTIME_DIR: Ply's installer can't find a running plyd's socket; run klug from a login session"
        )
        .map_err(w)?;
    }
    let mut probe_env = ctx.env.clone();
    probe_env.extend(env.iter().cloned());
    let ss = if get("DBUS_SESSION_BUS_ADDRESS").is_some() {
        ctx.probe.secret_service(&probe_env)
    } else {
        None
    };
    let line = match (get("DBUS_SESSION_BUS_ADDRESS"), ss) {
        (None, _) => "no session bus: the products that keep a store key (Kludge, Issei, Ply, Yoink, Ermine, Pluck) can't reach the Secret Service; run klug from your X session".to_string(),
        (Some(_), Some(SecretService::Running)) => {
            "org.freedesktop.secrets is on the session bus (each store key goes there)".to_string()
        }
        (Some(_), Some(SecretService::Activatable)) => {
            "the session bus starts org.freedesktop.secrets when a product asks (D-Bus activation)".to_string()
        }
        (Some(_), Some(SecretService::Absent)) => {
            "nothing provides org.freedesktop.secrets on the session bus: start gnome-keyring first, else Kludge, Issei and Pluck refuse to make a store key and their installs fail (and roll back)".to_string()
        }
        (Some(_), None) => "could not ask the session bus (busctl)".to_string(),
    };
    writeln!(out, "  secret service: {line}").map_err(w)?;
    {
        let k = crate::keyring::state(ctx);
        writeln!(
            out,
            "  login keyring: {}",
            if crate::keyring::ready(&k) {
                "unlocked".to_string()
            } else {
                format!(
                    "not ready: {}; migrate stops before Kludge, Issei, Ermine, Pluck (and a Yoink with a vault) until `./klug keyring` fixes it",
                    crate::keyring::why(&k)
                )
            }
        )
        .map_err(w)?;
    }
    if get("DISPLAY").is_none() {
        writeln!(
            out,
            "  display: none (DISPLAY is unset, as over ssh): if the login keyring is locked, its unlock prompt can't show and a product waiting for its key gives up and rolls back; run klug migrate from a terminal in your X session"
        )
        .map_err(w)?;
    }
    Ok(())
}

/// Linux, `plan migrate`'s step 5: which of the product's programs run
/// now, and for Ply what its installer does with a running plyd.
fn plan_running(
    ctx: &Ctx,
    out: &mut dyn Write,
    name: &str,
    t: &crate::manifest::Tenant,
) -> Result<()> {
    let mut running = Vec::new();
    for b in &t.binaries {
        let path = crate::util::expand(b, &ctx.home);
        for pid in crate::probe::running_from(&path) {
            let file = path.file_name().map(|f| f.to_string_lossy().into_owned());
            running.push(format!("{} (pid {pid})", file.unwrap_or_default()));
        }
    }
    if running.is_empty() {
        return Ok(());
    }
    writeln!(out, "     running now: {}", running.join(", ")).map_err(w)?;
    if name == "ply" {
        writeln!(
            out,
            "     its --migrate switches a running plyd to the new build in place (the shells live). If it finds one that can't switch, it installs nothing, stops nothing and exits {WAITING}; klug then says what a restart ends and, at a terminal, asks once (default no): on yes it installs the new build, has it read the store key, restarts Ply and moves it; on no Ply waits and the others go on"
        )
        .map_err(w)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- plan

/// `klug plan migrate [products...] [--allow-untagged]`: every step migrate
/// would take on this machine. Read-only: no registry, snapshot, backup or
/// folder is made, and nothing is built.
pub fn plan_command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let (fl, only) = flags(rest, &ALLOW_UNRELEASED)?;
    let allow_untagged = !fl.is_empty();
    ctx.run.borrow_mut().started = true;
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open_read(&ctx.klug_home)?;
    let items = detect(ctx, &m, &reg, &only)?;
    let work: Vec<&Item> = items.iter().filter(|i| i.work()).collect();
    let root = tilde(&ctx.klug_home, &ctx.home);
    let mut blocked = Vec::new();

    let names = if only.is_empty() {
        String::new()
    } else {
        format!(" {}", only.join(" "))
    };
    writeln!(
        out,
        "klug plan migrate: what `klug migrate{names}` would do on this machine (nothing is changed)"
    )
    .map_err(w)?;

    writeln!(out, "1. detect (in migrate order):").map_err(w)?;
    show_items(out, ctx, &items)?;
    for it in &items {
        if let State::Conflict(_) = it.state {
            blocked.push(format!("{}: both folders exist", it.name));
        }
    }

    writeln!(out, "2. preflight (nothing changes if one fails):").map_err(w)?;
    if allow_untagged {
        writeln!(out, "  release: not checked (--allow-unreleased)").map_err(w)?;
    } else {
        match check_release(ctx) {
            Ok(at) => writeln!(out, "  release: {at}").map_err(w)?,
            Err(why) => {
                writeln!(
                    out,
                    "  release: FAILS: {why}; --allow-unreleased migrates it anyway"
                )
                .map_err(w)?;
                blocked.push("not a release (main, or a klug-* tag)".to_string());
            }
        }
    }
    if work.is_empty() {
        writeln!(out, "  build: nothing to build").map_err(w)?;
    }
    for it in &work {
        let t = m.get(&it.name)?;
        match &t.build {
            Some(b) => writeln!(
                out,
                "  build: (cd products/{} && {})  # log: logs/<run>/{}.build.log",
                it.name,
                b.join(" "),
                it.name
            )
            .map_err(w)?,
            None => writeln!(
                out,
                "  build: {}: no `build` in klug.toml; its installer builds before it touches anything",
                it.name
            )
            .map_err(w)?,
        }
    }
    let need = backup_bytes(&m, &work);
    match free_bytes(&ctx.klug_home) {
        Ok(free) => {
            let ok = free >= need + need / 10 + DISK_SLACK;
            writeln!(
                out,
                "  disk: the backup needs about {}; {} free where {root} is{}",
                human(need),
                human(free),
                if ok { "" } else { ": FAILS" }
            )
            .map_err(w)?;
            if !ok {
                blocked.push("not enough disk space".to_string());
            }
        }
        Err(e) => writeln!(out, "  disk: could not tell ({e})").map_err(w)?,
    }
    let id = m.identity();
    if layout::scratch(ctx) {
        writeln!(
            out,
            "  identity: skipped (KLUG_SCRATCH=1: installers sign ad hoc)"
        )
        .map_err(w)?;
    } else if ctx.os != "macos" {
        writeln!(out, "  identity: none on {} (no code signing)", ctx.os).map_err(w)?;
    } else {
        match identity::exists(ctx, &id) {
            Ok(true) => writeln!(out, "  identity: {id} is there").map_err(w)?,
            Ok(false) => writeln!(
                out,
                "  identity: {id} would be created in your login keychain (one password prompt)"
            )
            .map_err(w)?,
            Err(e) => writeln!(out, "  identity: could not look ({e})").map_err(w)?,
        }
    }
    if ctx.os == "linux" {
        plan_session(ctx, out)?;
    }
    let (snap, taken) = snapshot_name(ctx, &reg)?;
    if taken {
        writeln!(
            out,
            "  snapshot: reuses {snap}, taken by the first migrate run"
        )
        .map_err(w)?;
    } else {
        writeln!(
            out,
            "  snapshot: would take {snap} ({root}/snapshots/{snap}.json)"
        )
        .map_err(w)?;
    }

    write!(out, "3. recovery.pub: ").map_err(w)?;
    match recovery(ctx) {
        Recovery::Nothing => writeln!(out, "none here; nothing to copy").map_err(w)?,
        Recovery::Done => writeln!(out, "already in {root}").map_err(w)?,
        Recovery::Copy(o, n) => writeln!(
            out,
            "copy {} -> {} (mode 600); the old one stays until cleanup",
            tilde(&o, &ctx.home),
            tilde(&n, &ctx.home)
        )
        .map_err(w)?,
        Recovery::Conflict(o, n) => {
            writeln!(
                out,
                "FAILS: {} differs from {}; klug never overwrites it",
                tilde(&n, &ctx.home),
                tilde(&o, &ctx.home)
            )
            .map_err(w)?;
            blocked.push("a different recovery.pub is in the root".to_string());
        }
    }

    let bdir = free_name(|n| crate::backups::dir(ctx).join(n).exists(), "migrate");
    let to_back: Vec<&&Item> = work
        .iter()
        .filter(|i| !i.layout.present().is_empty())
        .collect();
    if to_back.is_empty() {
        writeln!(out, "4. backup: nothing to back up").map_err(w)?;
    } else {
        writeln!(
            out,
            "4. backup to {root}/backups/{bdir}/ (mode 600; kept until `klug cleanup`, a week later):"
        )
        .map_err(w)?;
        for it in to_back {
            let ex = excludes(&m, it);
            let olds: Vec<String> = it
                .layout
                .present()
                .iter()
                .map(|p| tilde(p, &ctx.home))
                .collect();
            let bytes: u64 = it.layout.present().iter().map(|p| dir_size(p, &ex)).sum();
            let rel = &m.get(&it.name)?.backup_exclude;
            let note = if rel.is_empty() {
                String::new()
            } else {
                format!(
                    "; left out: {} (it moves with the folder)",
                    rel.iter()
                        .map(|r| format!("{r}/"))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            };
            writeln!(
                out,
                "  {}.tar: {} ({}{note})",
                it.name,
                olds.join(" + "),
                human(bytes)
            )
            .map_err(w)?;
        }
    }

    let (app_dir, why) = layout::app_dir(ctx, &m, &reg);
    let linux = ctx.os == "linux";
    if linux {
        // What the installers get is on the session line above.
        writeln!(
            out,
            "5. per product, in order, stopping at the first failure; one whose installer asks to wait (exit {WAITING}) is reported and the rest go on:"
        )
        .map_err(w)?;
    } else {
        writeln!(
            out,
            "5. per product, in order, stopping at the first failure (app folder {} : {why}):",
            tilde(&app_dir, &ctx.home)
        )
        .map_err(w)?;
    }
    let env = if linux {
        Vec::new()
    } else {
        vec![
            ("SIGN_IDENTITY".to_string(), id.clone()),
            ("APP_DIR".to_string(), app_dir.display().to_string()),
        ]
    };
    let mut n = 0;
    for it in &items {
        if it.work() {
            n += 1;
            let t = m.get(&it.name)?;
            writeln!(
                out,
                "  {n}. {:<7} {}\n     (cd products/{} && {})",
                it.name,
                it.what(&ctx.home),
                it.name,
                shown_command(t, &env)
            )
            .map_err(w)?;
            if linux {
                plan_running(ctx, out, &it.name, t)?;
            }
        } else if it.state == State::Migrated {
            writeln!(out, "  -  {:<7} skipped: already migrated", it.name).map_err(w)?;
        }
    }
    if n == 0 {
        writeln!(out, "  nothing to run").map_err(w)?;
    }

    writeln!(
        out,
        "6. verify against {snap}: moved paths, signatures, rebuilt binaries and klug's new versions are expected"
    )
    .map_err(w)?;

    writeln!(
        out,
        "7. cleanup, only once verify passes and every installed product is migrated:"
    )
    .map_err(w)?;
    let mut still: Vec<String> = Vec::new();
    for it in &items {
        let stays = it.installed.is_some() && !it.work() && it.state != State::Migrated;
        if stays {
            still.push(it.name.clone());
        }
    }
    if only.is_empty() {
        // Products migrate doesn't look at (not for this platform) are not
        // installed here by definition.
    } else {
        for name in unmigrated(ctx, &m)? {
            if !only.contains(&name) && !still.contains(&name) {
                still.push(name);
            }
        }
    }
    if !still.is_empty() {
        writeln!(
            out,
            "  it would wait: {} would still be in the old layout",
            still.join(" ")
        )
        .map_err(w)?;
    }
    for it in &items {
        for o in &it.layout.old {
            if layout::is_real_dir(&o.path) {
                writeln!(
                    out,
                    "  remove {} once it is empty",
                    tilde(&o.path, &ctx.home)
                )
                .map_err(w)?;
            }
        }
    }
    for p in leftovers(ctx, &m, &app_dir)? {
        // A work product's own leftover that is a program: most likely what
        // runs today (Yoink 1.x's ~/.cargo/bin/yoink), which its installer
        // removes once the new build runs.
        let owner = work.iter().find(|it| {
            m.tenant.get(&it.name).is_some_and(|t| {
                t.leftovers
                    .iter()
                    .any(|l| layout::path(ctx, l, &app_dir) == p)
            })
        });
        let note = match owner {
            Some(it) if is_program(&p) => format!(
                " if it is still there ({}'s install from before: its --migrate removes it once the new build runs)",
                it.name
            ),
            _ => String::new(),
        };
        writeln!(out, "  remove the leftover {}{note}", tilde(&p, &ctx.home)).map_err(w)?;
    }
    if let (Some(old), _) = layout::recovery_pub(ctx)
        && old.is_file()
    {
        writeln!(
            out,
            "  remove {} (the copy in {root} stays)",
            tilde(&old, &ctx.home)
        )
        .map_err(w)?;
    }
    if items.iter().any(|i| i.name == "ply") {
        writeln!(
            out,
            "  remove the ~/.ply -> {root}/data/ply symlink Ply's --migrate leaves, once `ply daemon shells --before <its migrated-at + 1>` counts none (else it stays and `klug update` asks again)"
        )
        .map_err(w)?;
    }
    writeln!(out, "  backups are kept").map_err(w)?;
    writeln!(
        out,
        "8. record the run in {root}/registry.db; logs in {root}/logs/<run>/"
    )
    .map_err(w)?;
    // Products for this machine with nothing here: migrate leaves them,
    // `klug install` starts them in the new layout.
    let absent: Vec<&str> = items
        .iter()
        .filter(|i| i.installed.is_none() && i.state == State::Skip("not installed".to_string()))
        .map(|i| i.name.as_str())
        .collect();
    if !absent.is_empty() {
        writeln!(
            out,
            "then: {} not installed here; `klug install {}` installs {} (each starts in {root}/data/<t>)",
            absent.join(" "),
            absent.join(" "),
            if absent.len() == 1 { "it" } else { "them" }
        )
        .map_err(w)?;
    }
    if blocked.is_empty() {
        writeln!(out, "klug plan migrate: ready").map_err(w)?;
    } else {
        writeln!(
            out,
            "klug plan migrate: migrate would refuse: {}",
            blocked.join("; ")
        )
        .map_err(w)?;
    }
    Ok(0)
}

// ---------------------------------------------------------------- migrate

pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let (fl, only) = flags(rest, &ALLOW_UNRELEASED)?;
    let allow_untagged = !fl.is_empty();
    ctx.run.borrow_mut().started = true;
    let m = Manifest::load(&ctx.repo)?;
    let reg = Registry::open(&ctx.klug_home)?;
    let mut command = "migrate".to_string();
    for n in &only {
        command.push(' ');
        command.push_str(n);
    }
    let run = reg.start_run(&hostname(), &command)?;
    let logs = ctx.klug_home.join("logs").join(run.to_string());
    private_dir(&logs)?;
    let log = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(logs.join("klug.log"))
            .ok()
    };
    let mut tee = Tee { out, log };
    let out: &mut dyn Write = &mut tee;
    writeln!(
        out,
        "klug migrate: run {run}, logs in {}",
        tilde(&logs, &ctx.home)
    )
    .map_err(w)?;
    let result = migrate(ctx, out, &m, &reg, run, &logs, &only, allow_untagged);
    let (code, how) = match &result {
        Ok((code, how)) => (*code, how.clone()),
        Err(e) => {
            writeln!(out, "klug migrate: {e}").map_err(w)?;
            (1, "failed".to_string())
        }
    };
    reg.finish_run(run, &how)?;
    // Whatever the migrate did, the grants are checked (grant-once.md).
    crate::privacy::after_run(ctx, out);
    Ok(code)
}

/// Removes the build folders of products that were built but not run.
fn clean_all(ctx: &Ctx, out: &mut dyn Write, m: &Manifest, names: &[String]) {
    for n in names {
        if let Ok(t) = m.get(n) {
            clean(ctx, out, n, t, &ctx.repo.join("products").join(n));
        }
    }
}

/// The whole run; (exit code, the run's result for the registry).
#[allow(clippy::too_many_arguments)]
fn migrate(
    ctx: &Ctx,
    out: &mut dyn Write,
    m: &Manifest,
    reg: &Registry,
    run: i64,
    logs: &Path,
    only: &[String],
    allow_untagged: bool,
) -> Result<(i32, String)> {
    let refuse = |out: &mut dyn Write, why: &str| -> Result<(i32, String)> {
        writeln!(out, "klug migrate: preflight: {why}; nothing was changed").map_err(w)?;
        ctx.run
            .borrow_mut()
            .stop(&format!("migrate's preflight: {why}; nothing was changed"));
        Ok((1, "preflight failed".to_string()))
    };

    // 1. detect
    let items = detect(ctx, m, reg, only)?;
    writeln!(out, "detect (in migrate order):").map_err(w)?;
    show_items(out, ctx, &items)?;
    let conflicts: Vec<&Item> = items
        .iter()
        .filter(|i| matches!(i.state, State::Conflict(_)))
        .collect();
    if !conflicts.is_empty() {
        let names: Vec<&str> = conflicts.iter().map(|i| i.name.as_str()).collect();
        return refuse(out, &format!("{}: both folders exist", names.join(" ")));
    }
    let work: Vec<&Item> = items.iter().filter(|i| i.work()).collect();
    let work_names: Vec<String> = work.iter().map(|i| i.name.clone()).collect();
    // Linux: no installer that needs the login keyring runs without it.
    if let Some(why) = crate::keyring::blocked(ctx, &work_names) {
        ctx.run
            .borrow_mut()
            .next(crate::summary::NEXT_KEYRING, "./klug keyring");
        return refuse(
            out,
            &format!(
                "{why}. `./klug keyring` makes or unlocks it (it asks your login password); then run `./klug migrate` again"
            ),
        );
    }
    // Asked first, so the long builds run with nobody waiting on a prompt;
    // used once the identity is known to exist.
    let password = grant::Password::ask(ctx, out, m, &work_names);

    // 2. preflight
    writeln!(out, "preflight:").map_err(w)?;
    if allow_untagged {
        writeln!(out, "  release: not checked (--allow-unreleased)").map_err(w)?;
    } else {
        match check_release(ctx) {
            Ok(at) => writeln!(out, "  release: {at}").map_err(w)?,
            Err(why) => {
                return refuse(
                    out,
                    &format!("{why}; --allow-unreleased migrates it anyway"),
                );
            }
        }
    }
    if let Recovery::Conflict(o, n) = recovery(ctx) {
        return refuse(
            out,
            &format!(
                "{} differs from {}; klug never overwrites it",
                tilde(&n, &ctx.home),
                tilde(&o, &ctx.home)
            ),
        );
    }
    let mut built: Vec<String> = Vec::new();
    for it in &work {
        let t = m.get(&it.name)?;
        let Some(cmd) = &t.build else {
            writeln!(
                out,
                "  build: {}: its installer builds before it touches anything",
                it.name
            )
            .map_err(w)?;
            continue;
        };
        writeln!(out, "  build: {} ({})", it.name, cmd.join(" ")).map_err(w)?;
        out.flush().map_err(w)?;
        let log = logs.join(format!("{}.build.log", it.name));
        let dir = ctx.repo.join("products").join(&it.name);
        built.push(it.name.clone());
        let ok = run_installer(ctx, &dir, cmd, &log, &[]);
        if !matches!(ok, Ok(true)) {
            let why = match ok {
                Err(e) => e,
                _ => "it failed".to_string(),
            };
            clean_all(ctx, out, m, &built);
            return refuse(
                out,
                &format!(
                    "{} does not build: {why}. Its log: {}",
                    it.name,
                    tilde(&log, &ctx.home)
                ),
            );
        }
    }
    let need = backup_bytes(m, &work);
    let free = free_bytes(&ctx.klug_home)?;
    if free < need + need / 10 + DISK_SLACK {
        clean_all(ctx, out, m, &built);
        return refuse(
            out,
            &format!(
                "the backup needs about {} (and {} to spare); {} is free",
                human(need),
                human(DISK_SLACK),
                human(free)
            ),
        );
    }
    writeln!(
        out,
        "  disk: {} to back up, {} free",
        human(need),
        human(free)
    )
    .map_err(w)?;
    if layout::scratch(ctx) {
        writeln!(out, "  identity: skipped (KLUG_SCRATCH=1)").map_err(w)?;
    } else if ctx.os == "macos"
        && !work.is_empty()
        && let Err(e) = identity::ensure(ctx, out, m)
    {
        clean_all(ctx, out, m, &built);
        return refuse(out, &format!("identity: {e}"));
    }
    let (snap, taken) = snapshot_name(ctx, reg)?;
    if taken {
        writeln!(out, "  snapshot: {snap} (from the first migrate run)").map_err(w)?;
    } else {
        write!(out, "  ").map_err(w)?;
        if let Err(e) = snapshot::write(ctx, out, &snap, Some(run)) {
            clean_all(ctx, out, m, &built);
            return refuse(out, &format!("snapshot: {e}"));
        }
        reg.set_machine("migrate_snapshot", &snap)?;
        reg.set_machine("migrate_started", &now_secs().to_string())?;
    }

    // 3. recovery.pub: a copy; the old one stays for the products not yet
    // moved, until cleanup.
    if let Recovery::Copy(o, n) = recovery(ctx) {
        let bytes = std::fs::read(&o).map_err(|e| format!("read {}: {e}", o.display()))?;
        write_private(&n, &bytes)?;
        writeln!(
            out,
            "recovery.pub: copied {} -> {} (mode 600)",
            tilde(&o, &ctx.home),
            tilde(&n, &ctx.home)
        )
        .map_err(w)?;
    }

    // 4. backups
    let mut backups: Vec<(String, PathBuf)> = Vec::new();
    if work.iter().any(|i| !i.layout.present().is_empty()) {
        let parent = crate::backups::dir(ctx);
        private_dir(&parent)?;
        let dir = parent.join(free_name(|n| parent.join(n).exists(), "migrate"));
        private_dir(&dir)?;
        writeln!(out, "backup: {}", tilde(&dir, &ctx.home)).map_err(w)?;
        for it in &work {
            match backup(ctx, &dir, &it.name, &it.layout, &excludes(m, it)) {
                Ok(Some(tar)) => {
                    let size = tar.metadata().map(|m| m.len()).unwrap_or(0);
                    writeln!(out, "  {}.tar ({})", it.name, human(size)).map_err(w)?;
                    backups.push((it.name.clone(), tar));
                }
                Ok(None) => {}
                Err(e) => {
                    clean_all(ctx, out, m, &built);
                    writeln!(out, "klug migrate: backup: {e}; no product was moved").map_err(w)?;
                    ctx.run
                        .borrow_mut()
                        .stop(&format!("migrate's backup: {e}; no product was moved"));
                    return Ok((1, "backup failed".to_string()));
                }
            }
        }
    }

    // 5. per product
    let grants = password.and_then(|p| p.start(ctx, out, m, reg));
    let mut env = installer_env(ctx, m, reg, true)?;
    if let Some(g) = &grants {
        env.extend(g.env());
    }
    let total = work.len();
    let mut moved: Vec<String> = Vec::new();
    let mut waiting: Vec<String> = Vec::new();
    for (i, it) in work.iter().enumerate() {
        let t = m.get(&it.name)?;
        let dir = ctx.repo.join("products").join(&it.name);
        let log = logs.join(format!("{}.log", it.name));
        writeln!(
            out,
            "==> [{}/{total}] {}: {}",
            i + 1,
            it.name,
            it.what(&ctx.home)
        )
        .map_err(w)?;
        // The keyring can go between products (a replaced gnome-keyring
        // that died, megabox 2026-11-27): asked again right before.
        if let Some(why) = crate::keyring::blocked(ctx, std::slice::from_ref(&it.name)) {
            writeln!(
                out,
                "klug migrate: stopped before {}'s installer: {why}",
                it.name
            )
            .map_err(w)?;
            if !moved.is_empty() {
                writeln!(out, "  migrated and working: {}", moved.join(" ")).map_err(w)?;
            }
            let rest: Vec<String> = work_names[i..].to_vec();
            writeln!(out, "  not run: {}", rest.join(" ")).map_err(w)?;
            {
                let mut sum = ctx.run.borrow_mut();
                sum.not_run(&rest, "the login keyring isn't unlocked");
                sum.next(crate::summary::NEXT_KEYRING, "./klug keyring");
            }
            clean_all(ctx, out, m, &rest);
            writeln!(
                out,
                "  `./klug keyring`, then `klug migrate` again carries on from {}",
                it.name
            )
            .map_err(w)?;
            return Ok((1, "failed".to_string()));
        }
        if it.state == State::Fresh {
            private_dir(&it.layout.new)?;
        }
        out.flush().map_err(w)?;
        // KLUG_MIGRATE_FAIL_AT=<t> (tests): the injected failure
        // (KLUG_MIGRATE_FAIL_AFTER) reaches that product's installer only.
        let mut env = env.clone();
        if ctx
            .var("KLUG_MIGRATE_FAIL_AT")
            .is_some_and(|at| at != it.name)
        {
            env.push(("KLUG_MIGRATE_FAIL_AFTER".to_string(), String::new()));
        }
        if let Some(g) = &grants {
            g.enter(ctx, &it.name, t);
        }
        let started = Instant::now();
        let from = plyrestart::mark(&log);
        let mut ran = run_installer_exit(ctx, &dir, &t.migrate_command(), &log, &env);
        if let Some(g) = &grants {
            g.leave(ctx, out);
        }
        // Ply waiting for a daemon that can't switch in place: klug offers
        // the restart, and after one runs --migrate again (once).
        let mut restart_failed = None;
        if let Some(r) = plyrestart::refusal(&it.name, &ran, &log, from) {
            let step = plyrestart::Step {
                m,
                reg,
                t,
                dir: &dir,
                log: &log,
                env: &env,
                grants: grants.as_ref(),
                install: t.command(true).to_vec(),
            };
            match plyrestart::handle(ctx, out, &step, &r)? {
                plyrestart::Outcome::Restarted => {
                    writeln!(
                        out,
                        "  {}: its --migrate again, on the restarted daemon",
                        it.name
                    )
                    .map_err(w)?;
                    out.flush().map_err(w)?;
                    if let Some(g) = &grants {
                        g.enter(ctx, &it.name, t);
                    }
                    ran = run_installer_exit(ctx, &dir, &t.migrate_command(), &log, &env);
                    if let Some(g) = &grants {
                        g.leave(ctx, out);
                    }
                }
                plyrestart::Outcome::Declined => {}
                plyrestart::Outcome::Failed(why) => restart_failed = Some(why),
            }
        }
        let seconds = started.elapsed().as_secs() as i64;
        let after = live::installed_version(ctx, t);
        let now = layout::layout(ctx, &it.name).unwrap_or_else(|| it.layout.clone());
        let waits = matches!(ran, Ok(Exit::Waiting));
        let failure = match (&ran, &after) {
            _ if restart_failed.is_some() => restart_failed.clone(),
            (Err(e), _) => Some(e.clone()),
            // It changed nothing: its folder must be where it was.
            (Ok(Exit::Waiting), _) if now.present() != it.layout.present() => Some(format!(
                "its installer asked to wait (exit {WAITING}) but its folder changed"
            )),
            (Ok(Exit::Waiting), _) => None,
            (Ok(Exit::Failed), _) => {
                Some("its installer failed (it rolls itself back)".to_string())
            }
            (Ok(Exit::Ok), None) => Some(format!("{} printed no version", t.version.join(" "))),
            (Ok(Exit::Ok), Some(_)) if !now.migrated() => Some(format!(
                "its installer exited 0 but {} is not in {}",
                it.name,
                tilde(&now.new, &ctx.home)
            )),
            _ => None,
        };
        let backup_path = backups
            .iter()
            .find(|(n, _)| *n == it.name)
            .map(|(_, p)| p.display().to_string());
        let info = Info::gather(ctx, reg, &it.name, t)?;
        reg.add_step(&Step {
            run_id: run,
            tenant: it.name.clone(),
            from_version: it.installed.clone(),
            to_version: after.clone(),
            from_tree: info.row.as_ref().and_then(|r| r.installed_tree.clone()),
            to_tree: Some(info.tree.clone()),
            result: if failure.is_some() {
                "failed"
            } else if waits {
                "waiting"
            } else {
                "ok"
            }
            .to_string(),
            backup_path,
            log_path: Some(log.display().to_string()),
            seconds,
        })?;
        if failure.is_none() && waits {
            say_waiting(ctx, out, &it.name, &log, "migrate")?;
            let o = waiting_outcome(ctx, &it.name, &log);
            ctx.run.borrow_mut().product(&it.name, o);
            kept(out, &it.name, t, &dir);
            reg.set_state(&it.name, "waiting")?;
            waiting.push(it.name.clone());
            continue;
        }
        if let Some(why) = failure {
            kept(out, &it.name, t, &dir);
            reg.set_state(&it.name, "failed")?;
            writeln!(
                out,
                "klug migrate: {} failed: {why}. Its log: {}",
                it.name,
                tilde(&log, &ctx.home)
            )
            .map_err(w)?;
            let present = now.present();
            if !present.is_empty() {
                let olds: Vec<String> = present.iter().map(|p| tilde(p, &ctx.home)).collect();
                writeln!(out, "  its data is in {} (as before)", olds.join(" + ")).map_err(w)?;
            } else if now.new_exists() {
                writeln!(out, "  its data is in {}", tilde(&now.new, &ctx.home)).map_err(w)?;
            }
            if !moved.is_empty() {
                writeln!(out, "  migrated and working: {}", moved.join(" ")).map_err(w)?;
            }
            if !waiting.is_empty() {
                writeln!(out, "  waiting: {}", waiting.join(" ")).map_err(w)?;
            }
            let rest: Vec<String> = work_names[i + 1..].to_vec();
            if !rest.is_empty() {
                writeln!(out, "  not run: {}", rest.join(" ")).map_err(w)?;
            }
            {
                let mut sum = ctx.run.borrow_mut();
                sum.product(
                    &it.name,
                    Said::Failed(format!("{why} (log: {})", tilde(&log, &ctx.home))),
                );
                sum.not_run(&rest, &format!("{} failed first", it.name));
            }
            clean_all(ctx, out, m, &rest);
            writeln!(
                out,
                "  `klug migrate` again carries on from {} (the moved ones are skipped)",
                it.name
            )
            .map_err(w)?;
            return Ok((1, "failed".to_string()));
        }
        clean(ctx, out, &it.name, t, &dir);
        let version = after.unwrap_or_default();
        record_ok(ctx, reg, &it.name, t, &version)?;
        ctx.run
            .borrow_mut()
            .product(&it.name, Said::Moved(version.clone()));
        if it.name == "ply" {
            reg.set_machine("ply_migrated_at", &now_secs().to_string())?;
        }
        let note = if version == t.pin() {
            String::new()
        } else {
            format!("; klug.toml pins {}", t.tag)
        };
        writeln!(
            out,
            "  ok: {} {version} in {} ({seconds}s{note})",
            it.name,
            tilde(&now.new, &ctx.home)
        )
        .map_err(w)?;
        moved.push(it.name.clone());
    }
    if total == 0 {
        writeln!(out, "every selected product is in the new layout already").map_err(w)?;
    }

    // 6. verify
    writeln!(out, "verify against {snap}:").map_err(w)?;
    let code = snapshot::verify(ctx, out, Some(&snap))?;
    if code != 0 {
        writeln!(
            out,
            "klug migrate: verify found differences (the FAIL lines); cleanup waits. Once they are explained or fixed, `klug migrate` again verifies and cleans up"
        )
        .map_err(w)?;
        ctx.run.borrow_mut().stop(&format!(
            "migrate's verify against {snap} found differences (the FAIL lines above); its cleanup waits"
        ));
        return Ok((1, "verify failed".to_string()));
    }

    // 7. cleanup
    let left = unmigrated(ctx, m)?;
    if !left.is_empty() {
        writeln!(
            out,
            "cleanup waits: {} still in the old layout (they read the old folders and recovery.pub); `klug migrate` moves them",
            left.join(" ")
        )
        .map_err(w)?;
        if !waiting.is_empty() {
            writeln!(
                out,
                "klug migrate: moved {}; waiting: {} (its installer said why above). Once it is ready, `klug migrate` again moves it (the moved ones are skipped)",
                if moved.is_empty() {
                    "nothing".to_string()
                } else {
                    moved.join(" ")
                },
                waiting.join(" ")
            )
            .map_err(w)?;
            return Ok((0, format!("ok, waiting: {}", waiting.join(" "))));
        }
        return Ok((0, "ok, cleanup waiting".to_string()));
    }
    cleanup(ctx, out, m, reg)?;
    reg.set_machine("migrated_at", &now_secs().to_string())?;
    writeln!(
        out,
        "klug migrate: done; the backup, the old certificates and the old-folder links stay for a rollback: run `klug cleanup` on or after {}",
        crate::cleanup::due_date(ctx)
    )
    .map_err(w)?;
    Ok((0, "ok".to_string()))
}

// ---------------------------------------------------------------- cleanup

/// Stale files the installers can leave: `<bin>.prev`, `.<bin>.prev`,
/// `<app>.prev`, `.<app>.prev` and each tenant's `leftovers`, where they
/// exist now.
pub fn leftovers(ctx: &Ctx, m: &Manifest, app_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut v = Vec::new();
    for n in m.names() {
        let t = m.get(&n)?;
        if layout::product(&n).is_none() {
            continue;
        }
        for p in t.binaries.iter().chain(&t.apps) {
            let path = layout::path(ctx, p, app_dir);
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            let name = name.to_string_lossy();
            v.push(dir.join(format!("{name}.prev")));
            v.push(dir.join(format!(".{name}.prev")));
        }
        for p in &t.leftovers {
            v.push(layout::path(ctx, p, app_dir));
        }
    }
    v.retain(|p| p.symlink_metadata().is_ok());
    v.dedup();
    Ok(v)
}

/// A socket nobody answers on.
fn stale_socket(p: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket())
        && matches!(
            std::os::unix::net::UnixStream::connect(p),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused
        )
}

/// Removes `dir` when nothing is left in it but empty folders and stale
/// sockets. Files, symlinks and live sockets stay (and so does the folder).
/// Never follows a symlink. True when it is gone.
fn prune(dir: &Path) -> Result<bool> {
    if !layout::is_real_dir(dir) {
        return Ok(!dir.exists());
    }
    let mut empty = true;
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = e.map_err(|e| e.to_string())?.path();
        if layout::is_real_dir(&p) {
            empty &= prune(&p)?;
        } else if stale_socket(&p) {
            std::fs::remove_file(&p).map_err(|e| format!("remove {}: {e}", p.display()))?;
        } else {
            empty = false;
        }
    }
    if empty {
        std::fs::remove_dir(dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
    }
    Ok(empty)
}

/// Step 7: only called once verify passed and every installed product is
/// in the new layout.
fn cleanup(ctx: &Ctx, out: &mut dyn Write, m: &Manifest, reg: &Registry) -> Result<()> {
    writeln!(out, "cleanup:").map_err(w)?;
    let mut olds: Vec<PathBuf> = Vec::new();
    for name in MIGRATE_ORDER {
        if let Some(l) = layout::layout(ctx, name) {
            // Not moved (not installed here, or deselected) with its data
            // still in the old folder: that folder is the product's, not a
            // leftover. Nothing in it is pruned, and nobody is told to
            // remove it (megabox, 2026-11-27: ~/.kludge, ~/.ermine and
            // ~/.config/tatami kept while their binaries were set aside).
            let present = l.present();
            if !present.is_empty() && !l.new_exists() {
                for p in present {
                    writeln!(
                        out,
                        "  left alone {}: {name}'s data, not moved (`klug migrate {name}` installs {name} and moves it)",
                        tilde(&p, &ctx.home)
                    )
                    .map_err(w)?;
                }
                continue;
            }
            olds.extend(l.old.iter().map(|o| o.path.clone()));
            if l.product == klug_paths::Product::Tatami
                && let Some(parent) = l.old.iter().find(|o| !o.data).and_then(|o| o.path.parent())
            {
                // ~/.tatami, once its run/ is gone.
                olds.push(parent.to_path_buf());
            }
        }
    }
    for o in olds {
        if !layout::is_real_dir(&o) {
            continue;
        }
        if prune(&o)? {
            writeln!(out, "  removed the empty {}", tilde(&o, &ctx.home)).map_err(w)?;
        } else {
            writeln!(
                out,
                "  kept {}: something is still in it (look, then remove it yourself)",
                tilde(&o, &ctx.home)
            )
            .map_err(w)?;
        }
    }
    let (app_dir, _) = layout::app_dir(ctx, m, reg);
    for p in leftovers(ctx, m, &app_dir)? {
        let is_dir = layout::is_real_dir(&p);
        let r = if is_dir {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
        match r {
            Ok(()) => {
                writeln!(out, "  removed the leftover {}", tilde(&p, &ctx.home)).map_err(w)?
            }
            Err(e) => {
                writeln!(out, "  could not remove {}: {e}", tilde(&p, &ctx.home)).map_err(w)?
            }
        }
    }
    match recovery(ctx) {
        Recovery::Done => {
            if let (Some(old), _) = layout::recovery_pub(ctx)
                && old.is_file()
            {
                std::fs::remove_file(&old).map_err(|e| format!("remove {}: {e}", old.display()))?;
                writeln!(out, "  removed {}", tilde(&old, &ctx.home)).map_err(w)?;
                if let Some(parent) = old.parent()
                    && prune(parent)?
                {
                    writeln!(out, "  removed the empty {}", tilde(parent, &ctx.home)).map_err(w)?;
                }
            }
        }
        Recovery::Conflict(o, n) => writeln!(
            out,
            "  kept {}: it differs from {}",
            tilde(&o, &ctx.home),
            tilde(&n, &ctx.home)
        )
        .map_err(w)?,
        Recovery::Copy(o, _) => writeln!(
            out,
            "  kept {}: no copy in the root yet",
            tilde(&o, &ctx.home)
        )
        .map_err(w)?,
        Recovery::Nothing => {}
    }
    ply_link(ctx, out, m, reg)?;
    Ok(())
}

/// Removes Ply's `~/.ply -> data/ply` symlink once plyd says no shell from
/// before Ply's migrate is running; otherwise keeps it and says why. Also
/// run by `klug update`.
pub fn ply_link(ctx: &Ctx, out: &mut dyn Write, m: &Manifest, reg: &Registry) -> Result<()> {
    let Some(l) = layout::layout(ctx, "ply") else {
        return Ok(());
    };
    let Some(link) = l.old_link() else {
        return Ok(());
    };
    let points_at_new = std::fs::canonicalize(&link)
        .ok()
        .zip(std::fs::canonicalize(&l.new).ok())
        .is_some_and(|(a, b)| a == b);
    let shown = tilde(&link, &ctx.home);
    if !points_at_new {
        writeln!(
            out,
            "  kept the {shown} symlink: it does not point at {}",
            tilde(&l.new, &ctx.home)
        )
        .map_err(w)?;
        return Ok(());
    }
    // The move time Ply's --migrate wrote, else when klug saw it finish.
    let moved_at = std::fs::read_to_string(l.new.join("migrated-at"))
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or(reg.machine("ply_migrated_at")?.and_then(|s| s.parse().ok()));
    let ply = m
        .tenant
        .get("ply")
        .and_then(|t| t.binaries.first())
        .map(|b| crate::util::expand(b, &ctx.home));
    let answer = match (moved_at, ply) {
        (Some(t), Some(ply)) if ply.exists() => {
            // Linux: the session plyd runs in (its socket is under
            // XDG_RUNTIME_DIR), as the installers get it.
            let mut env = ctx.env.clone();
            env.extend(session_env(ctx));
            ctx.probe.ply_shells_before(&ply, t + 1, &env)
        }
        _ => None,
    };
    match answer {
        Some(false) => {
            std::fs::remove_file(&link).map_err(|e| format!("remove {shown}: {e}"))?;
            reg.set_machine("ply_link", "removed")?;
            writeln!(
                out,
                "  removed the {shown} symlink: no shell from before the migrate is left"
            )
            .map_err(w)?;
        }
        Some(true) => {
            reg.set_machine("ply_link", "waiting")?;
            writeln!(
                out,
                "  kept the {shown} symlink: shells from before the migrate still run and may use it; `klug update` asks again"
            )
            .map_err(w)?;
        }
        None => {
            reg.set_machine("ply_link", "waiting")?;
            writeln!(
                out,
                "  kept the {shown} symlink: couldn't ask plyd whether shells from before the migrate still run (`ply daemon shells` gave no answer); `klug update` asks again"
            )
            .map_err(w)?;
        }
    }
    Ok(())
}

/// `klug update`'s retry: when migrate kept Ply's symlink, ask again.
pub fn ply_link_retry(ctx: &Ctx, out: &mut dyn Write, m: &Manifest, reg: &Registry) -> Result<()> {
    if reg.machine("ply_link")?.as_deref() == Some("waiting") {
        writeln!(out, "Ply's old-folder symlink (from klug migrate):").map_err(w)?;
        ply_link(ctx, out, m, reg)?;
    }
    Ok(())
}
